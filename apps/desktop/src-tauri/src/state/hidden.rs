//! Presentation for background panes. Rust consumes the ordered stream and
//! xterm catches up at its own last boundary. The two acknowledgements have
//! different owners, so replay must never advance the daemon a second time.

use super::{AttachmentActor, forward_event, projection::Projection, statistics};
use crate::dto::{
  ActivityLine, ActivityRegion, AttachmentEventDto, OutputDto, PresentationAcknowledgement,
};
use crate::error::{CommandErrorDto, CommandResult};
use ctmux_client::{AttachmentAcknowledgementError, AttachmentCommandError, AttachmentEvent};
use ctmux_proto::DeliveryMode;
use std::time::Duration;
use tauri::ipc::Channel;
use tokio::time::{Instant, Interval};

// Flush after this many delivered bytes, plus at most the last bounded
// output frame. A dormant pane never retains its entire output history.
const REPLAY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Display {
  #[default]
  Live,
  Hidden(Option<ActivityRegion>),
}

impl AttachmentActor {
  pub async fn set_delivery_mode(
    &self,
    mode: DeliveryMode,
    region: Option<ActivityRegion>,
  ) -> Result<(), AttachmentCommandError> {
    let display = match mode {
      DeliveryMode::Stream => Display::Live,
      DeliveryMode::State => Display::Hidden(region),
    };
    let previous = *self.display.borrow();
    if previous == display {
      return Ok(());
    }
    // A foreground process change affects only the local extension reader.
    if display == Display::Live || previous == Display::Live {
      self.control.set_delivery_mode(mode).await?;
    }
    self.display.send_replace(display);
    Ok(())
  }
}

struct Replay {
  start: u64,
  end: u64,
  data: Vec<u8>,
  last_lines: Vec<String>,
}

#[derive(Default)]
pub(super) struct Renderer {
  display: Display,
  projection: Projection,
  replay: Option<Replay>,
  next_sample: Option<Instant>,
  dirty: bool,
}

impl Renderer {
  pub(super) async fn switch(
    &mut self,
    actor: &AttachmentActor,
    channel: &Channel<AttachmentEventDto>,
    display: Display,
  ) -> CommandResult<()> {
    self.display = display;
    self.next_sample = None;
    if display == Display::Live {
      self.flush(actor, channel).await?;
    } else if let Some(replay) = &mut self.replay {
      // A new extension may need a different region of an idle screen.
      replay.last_lines.clear();
      self.sample(actor, channel)?;
    }
    Ok(())
  }

  /// Always deliver a trailing sample, even if the program stops writing.
  pub(super) async fn sample_due(&self) {
    match self.next_sample {
      Some(deadline) if self.dirty => tokio::time::sleep_until(deadline).await,
      _ => std::future::pending().await,
    }
  }

  pub(super) fn sample(
    &mut self,
    actor: &AttachmentActor,
    channel: &Channel<AttachmentEventDto>,
  ) -> CommandResult<()> {
    let (Display::Hidden(region), Some(replay)) = (self.display, &mut self.replay) else {
      return Ok(());
    };
    let lines = region
      .map(|region| self.projection.lines(region))
      .unwrap_or_default();
    // Log rows move as the terminal scrolls. Reuse any of the preceding
    // sample's rows, including those now at a different position.
    let previous = std::mem::replace(&mut replay.last_lines, lines);
    let lines = replay
      .last_lines
      .iter()
      .map(|line| match previous.iter().position(|old| old == line) {
        Some(index) => ActivityLine::Previous(index),
        None => ActivityLine::Text(line.clone()),
      })
      .collect();
    channel
      .send(AttachmentEventDto::HiddenActivity {
        attachment_id: actor.attachment_id.clone(),
        sequence_end: replay.end.to_string(),
        region,
        lines,
      })
      .map_err(|error| CommandErrorDto::new("attachment_channel_closed", error.to_string()))?;
    self.dirty = false;
    self.next_sample = Some(
      Instant::now()
        + match region {
          Some(ActivityRegion::Footer | ActivityRegion::Cursor) => Duration::from_millis(150),
          Some(ActivityRegion::Header) | None => Duration::from_secs(1),
        },
    );
    Ok(())
  }

  pub(super) async fn forward(
    &mut self,
    actor: &AttachmentActor,
    channel: &Channel<AttachmentEventDto>,
    event: AttachmentEvent,
    interval: &mut Interval,
  ) -> CommandResult<()> {
    let passive = self.projection.apply(&event);
    if passive
      && matches!(self.display, Display::Hidden(_))
      && let AttachmentEvent::Output {
        sequence_start,
        sequence_end,
        data,
      }
      | AttachmentEvent::ScreenDelta {
        sequence_start,
        sequence_end,
        data,
      } = &event
    {
      let replay = self.replay.get_or_insert_with(|| Replay {
        start: *sequence_start,
        end: *sequence_start,
        data: Vec::new(),
        last_lines: Vec::new(),
      });
      debug_assert_eq!(replay.end, *sequence_start);
      replay.data.extend_from_slice(data);
      replay.end = *sequence_end;
      let full = replay.data.len() >= REPLAY_BYTES;
      self.dirty = true;
      if self.next_sample.is_none_or(|next| Instant::now() >= next) {
        self.sample(actor, channel)?;
      }
      match actor.control.acknowledge_output(*sequence_end).await {
        Ok(()) | Err(AttachmentAcknowledgementError::Closed) => {}
        Err(error) => return Err(super::acknowledgement_error(&error)),
      }
      if full {
        self.flush(actor, channel).await?;
      }
      return Ok(());
    }

    // Control replies unrelated to the screen need no renderer work.
    if matches!(
      event,
      AttachmentEvent::Output { .. }
        | AttachmentEvent::ScreenDelta { .. }
        | AttachmentEvent::Checkpoint { .. }
        | AttachmentEvent::HistorySynced { .. }
        | AttachmentEvent::PtyGeometryChanged { .. }
        | AttachmentEvent::ShellStateChanged { .. }
        | AttachmentEvent::SessionEnded { .. }
    ) && self.flush(actor, channel).await?
    {
      // In particular, OSC/title changes, bells and terminal queries must
      // run in xterm *after* the writes that set up their cursor and modes.
      let mut retired = actor.renderer_retired.subscribe();
      tokio::select! {
        _ = retired.wait_for(|retired| *retired) => return Ok(()),
        result = statistics::wait_for_presentation(actor, channel, interval, false) => result?,
      }
    }
    forward_event(actor, channel, event).await
  }

  pub(super) async fn flush(
    &mut self,
    actor: &AttachmentActor,
    channel: &Channel<AttachmentEventDto>,
  ) -> CommandResult<bool> {
    let Some(replay) = self.replay.take() else {
      return Ok(false);
    };
    self.next_sample = None;
    self.dirty = false;
    let event_id = actor
      .set_pending(PresentationAcknowledgement::RendererCatchUp)
      .await?;
    let dto = OutputDto::new(
      &actor.attachment_id,
      event_id,
      replay.start,
      replay.end,
      &replay.data,
    );
    channel
      .send(AttachmentEventDto::RendererCatchUp(dto))
      .map_err(|error| CommandErrorDto::new("attachment_channel_closed", error.to_string()))?;
    Ok(true)
  }
}
