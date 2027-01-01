use crate::{
  Result,
  deadline::{self, ConnectionMode},
  model::{HistoryCoverage, Model},
  transport::Transport,
};
use ctmux_client::{
  AttachRequest, AttachmentAcknowledgementError, AttachmentControl, AttachmentController,
  AttachmentControllerOptions, AttachmentEvent, AttachmentEvents, ClientIdentity,
  DEFAULT_PRESENTATION_WINDOW_BYTES,
};
use ctmux_proto::{
  BorrowTimeout, DividerResize, ErrorCode, InputDecision, InputOutcome, InputRequest, LeaseKind,
  PaneMoveOutcome, PaneResizeOutcome, PaneTarget, ResizeDirection, TerminalCheckpoint,
  TerminalHistoryRow, TerminalSize, ViewInfo,
};
use std::{
  collections::{BTreeMap, VecDeque},
  time::Duration,
};
use tokio::task::JoinHandle;

mod scrollback;
mod window;
use scrollback::Scrollback;

/// Fresh-attachment preferences and explicit changes made before reconnect.
#[derive(Clone, Copy)]
pub struct ReconnectLeases {
  pub input: bool,
  pub layout: bool,
  input_change: Option<bool>,
  layout_change: Option<bool>,
  history_rows: u64,
}

impl ReconnectLeases {
  #[must_use]
  pub const fn new(input: bool, layout: bool) -> Self {
    Self {
      input,
      layout,
      input_change: None,
      layout_change: None,
      history_rows: 0,
    }
  }

  fn attach_request(self, terminal_id: &str, size: TerminalSize) -> AttachRequest {
    AttachRequest {
      history_rows: Some(
        self
          .history_rows
          .max(ctmux_proto::initial_history_rows(size.rows)),
      ),
      session: terminal_id.into(),
      resume_from: None,
      terminal_size: size,
      request_input_lease: self.input,
      request_layout_lease: self.layout,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    }
  }

  #[must_use]
  pub const fn requested(self, lease: LeaseKind) -> bool {
    match lease {
      LeaseKind::Input => self.input,
      LeaseKind::Layout => self.layout,
    }
  }

  const fn explicit_change(self, lease: LeaseKind) -> Option<bool> {
    match lease {
      LeaseKind::Input => self.input_change,
      LeaseKind::Layout => self.layout_change,
    }
  }

  #[must_use]
  pub fn intended_ownership(self, lease: LeaseKind, observed: bool) -> bool {
    self.explicit_change(lease).unwrap_or(observed)
  }
}

pub struct Pane {
  pub model: Model,
  pub control: AttachmentControl,
  pub connected: bool,
  pub ended: Option<String>,
  /// An unsolicited Detach revokes the token. A sibling view can then
  /// remove this pane without waiting for a final PTY exit.
  pub revoked: bool,
  pub view_update: Option<ViewInfo>,
  /// Results for locally queued requests, including acknowledgement timeouts.
  pub resize_results: VecDeque<(String, PaneResizeOutcome)>,
  pub move_result: Option<PaneMoveOutcome>,
  pending_move: Option<String>,
  pending_resizes: BTreeMap<String, tokio::time::Instant>,
  events: AttachmentEvents,
  buffered: Option<Box<AttachmentEvent>>,
  pub token: String,
  pub reconnect_leases: ReconnectLeases,
  input_deadline: Option<tokio::time::Instant>,
  runner: Option<JoinHandle<()>>,
  checkpoint_ready: bool,
  sequence: u64,
  window: window::Window,
  history_snapshot_id: Option<String>,
  history_base: Option<HistoryBase>,
  replay: VecDeque<ReplayChunk>,
  replay_bytes: usize,
  history_job: Option<JoinHandle<std::io::Result<PreparedHistory>>>,
  scrollback: Option<Scrollback>,
}

const MAX_HISTORY_REPLAY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PENDING_RESIZES: usize = 32;
const RESIZE_QUEUE_TIMEOUT: Duration = Duration::from_millis(100);
const RESIZE_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const RESIZE_TIMEOUT_MESSAGE: &str = "Pane resize acknowledgement timed out";

async fn timeout_move_command(
  command: impl std::future::Future<
    Output = std::result::Result<(), ctmux_client::AttachmentCommandError>,
  >,
) -> Result<()> {
  tokio::time::timeout(RESIZE_QUEUE_TIMEOUT, command)
    .await
    .map_err(|_| "Pane move command queue is busy")??;
  Ok(())
}

fn accept_buffered_ack(
  result: std::result::Result<(), AttachmentAcknowledgementError>,
) -> Result<()> {
  // The controller can queue final presentation events and SessionEnded
  // before the renderer drains them. A closed acknowledgement endpoint must
  // not discard those events or their final screen; ordering errors still fail.
  match result {
    Ok(()) | Err(AttachmentAcknowledgementError::Closed) => Ok(()),
    Err(error) => Err(error.into()),
  }
}

#[derive(Clone)]
struct ReplayChunk {
  start: u64,
  end: u64,
  data: Vec<u8>,
}

struct HistoryBase {
  checkpoint: TerminalCheckpoint,
  prefix: Vec<TerminalHistoryRow>,
  scrollback_limit: u64,
  limited: bool,
}

struct PreparedHistory {
  snapshot_id: String,
  sequence: u64,
  vt: avt::Vt,
  pending: Vec<u8>,
  limited: bool,
}

fn replay_history(
  mut prepared: PreparedHistory,
  chunks: Vec<ReplayChunk>,
) -> std::io::Result<PreparedHistory> {
  for chunk in chunks {
    if chunk.start != prepared.sequence {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "history replay has a gap",
      ));
    }
    prepared.limited |= ctmux_client::history::feed_projection_with_evictions(
      &mut prepared.vt,
      &mut prepared.pending,
      &chunk.data,
    )?;
    prepared.sequence = chunk.end;
  }
  Ok(prepared)
}

#[must_use]
pub fn identity() -> ClientIdentity {
  ClientIdentity {
    name: "ctmux-tui".into(),
    version: env!("CARGO_PKG_VERSION").into(),
  }
}

impl Pane {
  /// Wait for the background controller without consuming its final events.
  ///
  /// # Panics
  /// Panics if the background attachment task panicked.
  pub async fn wait_for_controller_exit(&mut self) {
    if let Some(runner) = self.runner.take() {
      runner.await.expect("attachment controller task panicked");
    }
  }

  /// # Errors
  /// Reports transport, attachment and initial checkpoint failures.
  pub async fn open(
    transport: &dyn Transport,
    terminal_id: &str,
    size: TerminalSize,
    leases: ReconnectLeases,
    token: Option<String>,
    mode: ConnectionMode,
  ) -> Result<Self> {
    let (stream, mut history_cache) =
      deadline::connect_pane(transport, "open terminal", mode).await?;
    let request = leases.attach_request(terminal_id, size);
    let resuming = token.is_some();
    let attached = deadline::request(transport, "attach terminal", async {
      Ok(if let Some(token) = token {
        ctmux_client::resume_attach(stream, &transport.client_identity(), token, request.clone())
          .await?
      } else {
        ctmux_client::session::SessionClient::new(stream, transport.client_identity())
          .attach(request.clone())
          .await?
      })
    })
    .await;
    let (stream, attached) = match attached {
      Ok(attached) => attached,
      Err(error)
        if resuming
          && matches!(
            error.downcast_ref::<ctmux_client::ClientError>(),
            Some(ctmux_client::ClientError::Server {
              code: ErrorCode::AttachmentResumeRejected,
              ..
            })
          ) =>
      {
        let (stream, cache) = deadline::connect_pane(transport, "open terminal", mode).await?;
        history_cache = cache;
        deadline::request(transport, "attach terminal", async {
          Ok(
            ctmux_client::session::SessionClient::new(stream, transport.client_identity())
              .attach(request)
              .await?,
          )
        })
        .await?
      }
      Err(error) => return Err(error),
    };
    let token = attached.attachment_token.clone();
    let mut model = Model::new(&attached.session.terminal_size);
    model.extended_keys =
      ctmux_proto::supports_extended_keys(attached.handshake_info.protocol_version);
    let mut options = AttachmentControllerOptions::default();
    if !transport.is_local() {
      options.history_compression = ctmux_client::HistoryCompression::Zstd;
    }
    let (controller, control, events) = AttachmentController::new(stream, &attached, options)?;
    let (controller, scrollback) = match history_cache {
      Some(cache) => {
        let session_id = attached.session.session_id.clone();
        let terminal_id = attached.session.terminal_id.clone();
        let scrollback = Scrollback::new(cache.clone(), session_id.clone(), terminal_id.clone());
        (
          controller.with_history_cache(cache, session_id, terminal_id),
          Some(scrollback),
        )
      }
      None => (controller, None),
    };
    let runner = tokio::spawn(async move {
      let _ = controller.run().await;
    });
    let mut pane = Self {
      model,
      control,
      connected: true,
      ended: None,
      revoked: false,
      view_update: None,
      resize_results: VecDeque::new(),
      move_result: None,
      pending_move: None,
      pending_resizes: BTreeMap::new(),
      events,
      buffered: None,
      token,
      reconnect_leases: leases,
      input_deadline: input_deadline(&attached.input_lease),
      runner: Some(runner),
      checkpoint_ready: false,
      sequence: attached.replay_from,
      window: window::Window::default(),
      history_snapshot_id: None,
      history_base: None,
      replay: VecDeque::new(),
      replay_bytes: 0,
      history_job: None,
      scrollback,
    };
    deadline::checkpoint(transport, "prepare terminal", pane.prepare_reconnect()).await?;
    Ok(pane)
  }

  async fn prepare_reconnect(&mut self) -> Result<()> {
    // ResumeAttachment preserves server leases; its AttachRequest flags are
    // intentionally ignored. Apply explicit changes queued while disconnected
    // before exposing the replacement controller to foreground input.
    for lease in [LeaseKind::Input, LeaseKind::Layout] {
      let status = self.lease_status(lease);
      if !self.reconnect_leases.requested(lease) && status.owned_by_client {
        self.control.release_lease(lease).await?;
      } else if self.reconnect_leases.explicit_change(lease) == Some(true) && !status.held {
        self.control.request_lease(lease).await?;
      }
    }
    while !self.checkpoint_ready || self.lease_intent_pending() {
      if let Some(error) = self.drain().await? {
        return Err(error.into());
      }
      if !self.connected {
        if self.checkpoint_ready && self.ended.is_some() {
          break;
        }
        return Err("Disconnected before receiving terminal checkpoint".into());
      }
      if !self.checkpoint_ready || self.lease_intent_pending() {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
      }
    }
    self.reconnect_leases.input_change = None;
    self.reconnect_leases.layout_change = None;
    Ok(())
  }

  fn lease_intent_pending(&self) -> bool {
    [LeaseKind::Input, LeaseKind::Layout]
      .into_iter()
      .any(|lease| {
        let status = self.lease_status(lease);
        (!self.reconnect_leases.requested(lease) && status.owned_by_client)
          || (self.reconnect_leases.explicit_change(lease) == Some(true) && !status.held)
      })
  }

  fn lease_status(&self, lease: LeaseKind) -> ctmux_proto::LeaseStatus {
    let leases = self.control.state().leases();
    match lease {
      LeaseKind::Input => leases.input,
      LeaseKind::Layout => leases.layout,
    }
  }

  /// # Errors
  /// Rejects a missing request, a decision outside this viewer’s role or a closed connection.
  pub async fn respond_input(&self, decision: InputDecision) -> Result<()> {
    let status = self.lease_status(LeaseKind::Input);
    let pending = status
      .input_control
      .as_ref()
      .and_then(|state| state.pending.as_ref())
      .ok_or("No input request pending")?;
    if !self.connected
      || !match decision {
        InputDecision::Cancel => pending.by_client,
        InputDecision::Allow | InputDecision::Decline => status.owned_by_client,
      }
    {
      return Err("Cannot answer this input request".into());
    }
    self
      .control
      .respond_input(pending.request_id, decision)
      .await?;
    Ok(())
  }

  #[must_use]
  pub fn input_notice(&self, prefix: &str, background: Option<usize>) -> Option<String> {
    if !self.connected || self.ended.is_some() {
      return None;
    }
    let status = self.lease_status(LeaseKind::Input);
    let state = status.input_control?;
    if let Some(pending) = state.pending {
      let seconds = self.input_deadline.map_or(5, |deadline| {
        deadline
          .saturating_duration_since(tokio::time::Instant::now())
          .as_millis()
          .div_ceil(1000)
      });
      if let Some(number) = background {
        return status
          .owned_by_client
          .then(|| format!("Pane {number}: input request · {seconds}s | Focus pane to decline"));
      }
      if pending.by_client {
        return Some(format!(
          "Requesting input · {seconds}s | {prefix} I to cancel"
        ));
      }
      if status.owned_by_client {
        let action = match pending.request {
          InputRequest::Acquire => "take input".into(),
          InputRequest::Borrow {
            timeout: BorrowTimeout::IdleMs(ms),
          } => format!("borrow input ({}s idle)", f64::from(ms) / 1000.0),
          InputRequest::Borrow {
            timeout: BorrowTimeout::DurationMs(ms),
          } => format!("borrow input ({}s)", f64::from(ms) / 1000.0),
        };
        return Some(format!(
          "{seconds}s | Type or {prefix} I to decline | {} wants to {action} | :allow-input",
          pending.requester
        ));
      }
    }
    if background.is_none() && state.borrowed.is_some_and(|loan| loan.lent_by_client) {
      return Some(format!("Input lent | {prefix} I to reclaim"));
    }
    None
  }

  pub fn request_lease(&mut self, lease: LeaseKind, requested: bool) {
    match lease {
      LeaseKind::Input => {
        self.reconnect_leases.input = requested;
        self.reconnect_leases.input_change = Some(requested);
      }
      LeaseKind::Layout => {
        self.reconnect_leases.layout = requested;
        self.reconnect_leases.layout_change = Some(requested);
      }
    }
  }

  /// Sleep until there is work for an event-driven viewer. Cancellation is
  /// safe, since the first event is kept here for the next call to `drain`.
  pub async fn wait_for_activity(&mut self) {
    if self.buffered.is_some() || !self.connected {
      return;
    }
    let next = self.events.recv();
    let event = if self.history_job.is_some() || !self.pending_resizes.is_empty() {
      // The background hydration job can finish without a new wire event.
      let Ok(event) = tokio::time::timeout(Duration::from_millis(16), next).await else {
        return;
      };
      event
    } else {
      next.await
    };
    self.buffered = event.map(Box::new);
  }

  /// # Errors
  /// Reports an invalid presentation acknowledgement or failed terminal reply.
  pub async fn drain(&mut self) -> Result<Option<String>> {
    let mut message = None;
    // Fairness: a noisy PTY must not starve input or sibling renderers.
    for _ in 0..64 {
      let event = match self
        .buffered
        .take()
        .map_or_else(|| self.events.try_recv(), |event| Ok(*event))
      {
        Ok(event) => event,
        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
          self.connected = false;
          break;
        }
      };
      if let Some(notice) = self.apply_event(event).await? {
        message = Some(notice);
      }
    }
    self.publish_ready_history().await;
    if let Some(scrollback) = &mut self.scrollback {
      if self.checkpoint_ready {
        scrollback
          .show_preview(&mut self.model, self.sequence)
          .await;
      }
      scrollback.save_if_due(&self.model, self.sequence).await;
    }
    if self.connected {
      let expired: Vec<_> = self
        .pending_resizes
        .iter()
        .filter(|(_, queued)| queued.elapsed() >= RESIZE_ACK_TIMEOUT)
        .map(|(request_id, _)| request_id.clone())
        .collect();
      for request_id in expired {
        if let Some(notice) = self.apply_resize_result(
          &request_id,
          PaneResizeOutcome::Rejected {
            code: ErrorCode::Internal,
            message: RESIZE_TIMEOUT_MESSAGE.into(),
          },
        ) {
          message.get_or_insert(notice);
        }
      }
    } else {
      self.pending_resizes.clear();
    }
    Ok(message)
  }

  /// # Errors
  /// Reports a full command queue or a rejected resize command.
  pub async fn resize_pane(
    &mut self,
    terminal_id: String,
    direction: ResizeDirection,
    amount: u16,
    request_id: String,
  ) -> Result<()> {
    let control = self.control.clone();
    self
      .queue_resize(
        request_id.clone(),
        control.resize_pane(terminal_id, direction, amount, request_id),
      )
      .await
  }

  /// # Errors
  /// Reports an overlapping move or a rejected swap command.
  pub async fn swap_pane(
    &mut self,
    target: PaneTarget,
    previous: bool,
    request_id: String,
  ) -> Result<()> {
    let control = self.control.clone();
    self
      .queue_move(
        request_id.clone(),
        control.swap_pane(target, previous, request_id),
      )
      .await
  }

  /// # Errors
  /// Reports an overlapping move or a rejected pane command.
  pub async fn break_pane(
    &mut self,
    target: PaneTarget,
    name: Option<String>,
    request_id: String,
  ) -> Result<()> {
    let control = self.control.clone();
    self
      .queue_move(
        request_id.clone(),
        control.break_pane(target, name, request_id),
      )
      .await
  }

  async fn queue_move(
    &mut self,
    request_id: String,
    command: impl std::future::Future<
      Output = std::result::Result<(), ctmux_client::AttachmentCommandError>,
    >,
  ) -> Result<()> {
    if self.pending_move.is_some() {
      return Err("A pane move is already pending".into());
    }
    timeout_move_command(command).await?;
    self.move_result = None;
    self.pending_move = Some(request_id);
    Ok(())
  }

  pub fn cancel_move(&mut self) {
    self.pending_move = None;
    self.move_result = None;
  }

  /// # Errors
  /// Reports a full command queue or a rejected divider command.
  pub async fn resize_divider(&mut self, divider: DividerResize, request_id: String) -> Result<()> {
    let control = self.control.clone();
    self
      .queue_resize(
        request_id.clone(),
        control.resize_divider(divider, request_id),
      )
      .await
  }

  async fn queue_resize(
    &mut self,
    request_id: String,
    command: impl std::future::Future<
      Output = std::result::Result<(), ctmux_client::AttachmentCommandError>,
    >,
  ) -> Result<()> {
    if self.pending_resizes.len() >= MAX_PENDING_RESIZES {
      return Err("Waiting for earlier pane resize requests".into());
    }
    tokio::time::timeout(RESIZE_QUEUE_TIMEOUT, command)
      .await
      .map_err(|_| "Pane resize command queue is busy")??;
    self
      .pending_resizes
      .insert(request_id, tokio::time::Instant::now());
    Ok(())
  }

  async fn apply_event(&mut self, event: AttachmentEvent) -> Result<Option<String>> {
    match event {
      AttachmentEvent::Replace {
        checkpoint,
        history,
        history_manifest,
        history_gap,
      } => {
        self.cancel_history();
        if let Some(scrollback) = &mut self.scrollback {
          scrollback.checkpoint(
            history.generation,
            history_manifest.as_ref(),
            !history.lines.is_empty(),
          );
        }
        let prefix = self.window.replace(
          &self.model,
          self.sequence,
          &checkpoint,
          history_manifest.as_ref(),
        );
        self.sequence = checkpoint.sequence;
        self.history_snapshot_id = history_manifest
          .as_ref()
          .map(|manifest| manifest.snapshot_id.clone());
        self.model.restore(&checkpoint);
        self.checkpoint_ready = true;
        self.model.coverage = if history_gap {
          HistoryCoverage::Incomplete
        } else {
          HistoryCoverage::verified(history.truncated)
        };
        self.model.set_history(history.lines);
        self.history_base = history_manifest.map(|manifest| HistoryBase {
          checkpoint,
          prefix,
          scrollback_limit: manifest.scrollback_limit,
          limited: manifest.truncated,
        });
        accept_buffered_ack(self.control.acknowledge_checkpoint(self.sequence).await)?;
      }
      AttachmentEvent::Advance {
        data,
        sequence_start,
        sequence_end,
        ..
      } => {
        self
          .apply_output(data, sequence_start, sequence_end)
          .await?;
      }
      AttachmentEvent::PtyGeometryChanged {
        terminal_size,
        observed_sequence,
      } => {
        self.cancel_history();
        self.window = window::Window::default();
        self.model.resize(&terminal_size);
        if let Some(scrollback) = &mut self.scrollback {
          scrollback.changed(&self.model, self.window.deferred_rows);
        }
        accept_buffered_ack(self.control.acknowledge_geometry(observed_sequence).await)?;
      }
      AttachmentEvent::HistoryReady { snapshot_id, rows } => {
        self.start_history_transfer(snapshot_id, rows);
      }
      AttachmentEvent::ViewChanged { view } => self.queue_view_update(view),
      AttachmentEvent::PaneMoveResult {
        request_id,
        outcome,
      } => self.apply_move_result(&request_id, outcome),
      AttachmentEvent::PaneResizeResult {
        request_id,
        outcome,
      } => {
        return Ok(self.apply_resize_result(&request_id, outcome));
      }
      AttachmentEvent::LeaseStatus { lease, status, .. } => {
        return Ok(self.apply_lease_status(lease, &status));
      }
      AttachmentEvent::ServerError { message: error, .. } => return Ok(Some(error)),
      AttachmentEvent::SessionEnded { exit_code, .. } => {
        self.connected = false;
        self.ended = Some(exit_code.map_or_else(
          || "Terminal ended".into(),
          |code| format!("Exited (code {code})"),
        ));
      }
      AttachmentEvent::Exited { exit } => {
        self.connected = false;
        self.revoked = exit.reason == ctmux_client::AttachExitReason::Detached;
      }
      _ => {}
    }
    Ok(None)
  }

  fn apply_lease_status(
    &mut self,
    lease: LeaseKind,
    status: &ctmux_proto::LeaseStatus,
  ) -> Option<String> {
    if lease != LeaseKind::Input {
      return None;
    }
    self.input_deadline = input_deadline(status);
    status
      .input_control
      .as_ref()?
      .outcome
      .map(|outcome| input_outcome(outcome).into())
  }

  async fn apply_output(
    &mut self,
    data: Vec<u8>,
    sequence_start: u64,
    sequence_end: u64,
  ) -> Result<()> {
    let before = self.model.scrollback_stamp();
    let reply = self.model.feed(&data);
    self.sequence = sequence_end;
    let after = self.model.scrollback_stamp();
    self.window.advance(before, after);
    if let Some(scrollback) = &mut self.scrollback
      && before != after
    {
      scrollback.changed(&self.model, self.window.deferred_rows);
    }
    if self.history_snapshot_id.is_some() {
      self.replay_bytes += data.len();
      self.replay.push_back(ReplayChunk {
        start: sequence_start,
        end: sequence_end,
        data,
      });
      if self.replay_bytes > MAX_HISTORY_REPLAY_BYTES {
        self.model.coverage = HistoryCoverage::Incomplete;
        self.cancel_history();
        let _ignored = self.control.request_checkpoint().await;
      }
    }
    accept_buffered_ack(self.control.acknowledge_output(sequence_end).await)?;
    self.reply_to_terminal(reply).await
  }

  fn start_history_transfer(
    &mut self,
    snapshot_id: String,
    rows: std::sync::Arc<[TerminalHistoryRow]>,
  ) {
    if self.history_snapshot_id.as_deref() != Some(snapshot_id.as_str()) {
      return;
    }
    let Some(HistoryBase {
      checkpoint,
      mut prefix,
      scrollback_limit,
      limited,
    }) = self.history_base.take()
    else {
      return;
    };
    let chunks = self.replay.iter().cloned().collect();
    if let Some(job) = self.history_job.take() {
      job.abort();
    }
    self.history_job = Some(tokio::task::spawn_blocking(move || {
      let projection = if prefix.is_empty() {
        rows.as_ref()
      } else {
        prefix.extend_from_slice(&rows);
        &prefix
      };
      let vt =
        ctmux_client::history::restore_projection(&checkpoint, projection, scrollback_limit)?;
      replay_history(
        PreparedHistory {
          snapshot_id,
          sequence: checkpoint.sequence,
          vt,
          pending: checkpoint.input_prefix,
          limited,
        },
        chunks,
      )
    }));
  }

  fn apply_move_result(&mut self, request_id: &str, outcome: PaneMoveOutcome) {
    if self.pending_move.as_deref() == Some(request_id) {
      self.pending_move = None;
      self.move_result = Some(outcome);
    }
  }

  fn apply_resize_result(
    &mut self,
    request_id: &str,
    outcome: PaneResizeOutcome,
  ) -> Option<String> {
    self.pending_resizes.remove(request_id)?;
    self
      .resize_results
      .push_back((request_id.into(), outcome.clone()));
    match outcome {
      PaneResizeOutcome::Applied { view } => {
        self.queue_view_update(*view);
        None
      }
      PaneResizeOutcome::Rejected { message, .. } => Some(message),
    }
  }

  async fn reply_to_terminal(&self, reply: Vec<u8>) -> Result<()> {
    if !reply.is_empty() && self.control.state().leases().input.owned_by_client {
      // Final output may request a terminal reply after the reader has
      // already queued SessionEnded and closed its command endpoint.
      if let Err(error) = self.control.terminal_reply(reply).await
        && !matches!(
          error,
          ctmux_client::AttachmentCommandError::Closed
            | ctmux_client::AttachmentCommandError::InputLeaseRequired
        )
      {
        return Err(error.into());
      }
    }
    Ok(())
  }

  fn queue_view_update(&mut self, view: ViewInfo) {
    if self.view_update.as_ref().is_none_or(|pending| {
      pending.session_id != view.session_id
        || pending.view_id != view.view_id
        || view.revision >= pending.revision
    }) {
      self.view_update = Some(view);
    }
  }

  async fn publish_ready_history(&mut self) {
    if self
      .history_job
      .as_ref()
      .is_some_and(tokio::task::JoinHandle::is_finished)
    {
      let job = self
        .history_job
        .take()
        .expect("completed history job exists");
      self.publish_history_result(job.await).await;
    }
  }

  async fn publish_history_result(
    &mut self,
    result: std::result::Result<std::io::Result<PreparedHistory>, tokio::task::JoinError>,
  ) {
    match result {
      Ok(Ok(prepared))
        if self.history_snapshot_id.as_deref() == Some(prepared.snapshot_id.as_str()) =>
      {
        if prepared.sequence == self.sequence {
          if self.model.adopt_history_projection(
            prepared.vt,
            prepared.pending,
            HistoryCoverage::verified(prepared.limited),
          ) {
            self.window.verified = true;
            if let Some(scrollback) = &mut self.scrollback {
              scrollback.history_synced(self.window.deferred_rows);
            }
          } else {
            self.model.coverage = HistoryCoverage::Incomplete;
            let _ignored = self.control.request_checkpoint().await;
          }
          self.cancel_history();
        } else {
          let chunks = self
            .replay
            .iter()
            .filter(|chunk| chunk.start >= prepared.sequence)
            .cloned()
            .collect();
          self.history_job = Some(tokio::task::spawn_blocking(move || {
            replay_history(prepared, chunks)
          }));
        }
      }
      Ok(Ok(_)) => {}
      _ => {
        self.model.coverage = HistoryCoverage::Incomplete;
        self.cancel_history();
        let _ignored = self.control.request_checkpoint().await;
      }
    }
  }

  fn cancel_history(&mut self) {
    self.history_snapshot_id = None;
    self.history_base = None;
    self.replay.clear();
    self.replay_bytes = 0;
    if let Some(job) = self.history_job.take() {
      job.abort();
    }
  }

  #[must_use]
  pub fn freeze_history(&self, width: usize) -> crate::copy::CopyMode {
    self
      .window
      .freeze(&self.model, width, self.history_snapshot_id.is_some())
  }

  pub fn update_copy(&mut self, copy: &mut crate::copy::CopyMode) {
    if self.history_snapshot_id.is_none()
      && let Some(depth) = self.window.review(&self.model, copy)
      && self.connected
      && self.control.try_request_history_rows(depth)
    {
      self.window.requested = Some(depth);
      self.reconnect_leases.history_rows = depth;
    }
  }

  /// A local archive cannot promise rows that were never requested.
  #[must_use]
  pub fn archive_history_gap(&self) -> bool {
    self.model.coverage != HistoryCoverage::Complete
      || self.history_snapshot_id.is_some()
      || self.window.deferred_rows != 0
  }

  #[must_use]
  pub fn history_state(&self) -> Option<&'static str> {
    if self.history_snapshot_id.is_some() {
      return Some("syncing");
    }
    match self.model.coverage {
      HistoryCoverage::Syncing => Some("syncing"),
      HistoryCoverage::Complete => None,
      HistoryCoverage::Limited => Some("limited"),
      HistoryCoverage::Incomplete => Some("incomplete"),
    }
  }

  #[must_use]
  pub fn history_status(&self) -> String {
    let count = crate::copy::format_line_count(self.model.history_rows());
    let status = format!("history {count} lines");
    match self.history_state() {
      Some(state) => format!("{status} ({state})"),
      None => status,
    }
  }

  pub async fn finish_ended_history(&mut self) {
    if self.ended.is_none() {
      return;
    }
    while let Some(job) = self.history_job.take() {
      self.publish_history_result(job.await).await;
    }
  }

  pub async fn close(&mut self) {
    if self.scrollback.is_some() {
      self.publish_ready_history().await;
    }
    self.cancel_history();
    if self.connected {
      let _ = self.control.detach().await;
    }
    if let Some(mut runner) = self.runner.take()
      && tokio::time::timeout(std::time::Duration::from_secs(1), &mut runner)
        .await
        .is_err()
    {
      runner.abort();
    }
    if let Some(scrollback) = &mut self.scrollback {
      scrollback.flush(&self.model, self.sequence).await;
    }
  }
}

fn input_deadline(status: &ctmux_proto::LeaseStatus) -> Option<tokio::time::Instant> {
  let pending = status.input_control.as_ref()?.pending.as_ref()?;
  Some(tokio::time::Instant::now() + Duration::from_millis(u64::from(pending.remaining_ms)))
}

fn input_outcome(reason: InputOutcome) -> &'static str {
  match reason {
    InputOutcome::Busy => "Input handoff already in progress",
    InputOutcome::Unavailable => "Input owner unavailable for handoff",
    InputOutcome::Stale => "Input ownership has changed",
    InputOutcome::Declined => "Input request declined",
    InputOutcome::OwnerActive => "Input request declined: owner is active",
    InputOutcome::Cancelled => "Input request cancelled",
    InputOutcome::Reclaimed => "Input reclaimed",
    InputOutcome::TimedOut => "Input borrow expired",
  }
}

impl Drop for Pane {
  fn drop(&mut self) {
    if let Some(job) = &self.history_job {
      job.abort();
    }
    if let Some(runner) = &self.runner {
      runner.abort();
    }
  }
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use crate::test_daemon;

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn move_results_require_pending_ids_and_view_revisions_follow_identity() -> Result<()> {
    let mut daemon = test_daemon::TestDaemon::start().await?;
    let session = daemon
      .create_echo_session("move-correlation", "first", TerminalSize::default())
      .await?;
    let transport = crate::transport::LocalTransport(daemon.socket.clone());
    let mut pane = Pane::open(
      &transport,
      &session,
      TerminalSize::default(),
      ReconnectLeases::new(true, true),
      None,
      ConnectionMode::Startup,
    )
    .await?;
    let rejected = PaneMoveOutcome::Rejected {
      code: ErrorCode::InvalidRequest,
      message: "stale view".into(),
    };
    pane
      .apply_event(AttachmentEvent::PaneMoveResult {
        request_id: "unknown".into(),
        outcome: rejected.clone(),
      })
      .await?;
    assert!(pane.move_result.is_none());
    pane.pending_move = Some("expected".into());
    pane
      .apply_event(AttachmentEvent::PaneMoveResult {
        request_id: "expected".into(),
        outcome: rejected.clone(),
      })
      .await?;
    assert_eq!(pane.move_result.take(), Some(rejected));
    assert!(pane.pending_move.is_none());
    let ctmux_proto::ServerMessage::ViewSnapshot { mut view } = daemon
      .request(ctmux_proto::ClientMessage::GetView { session })
      .await?
    else {
      return Err("expected initial view".into());
    };
    view.revision = 10;
    pane.queue_view_update(view.clone());
    view.session_id = "promoted-session".into();
    view.view_id = "promoted-view".into();
    view.revision = 0;
    pane.queue_view_update(view.clone());
    assert_eq!(pane.view_update, Some(view.clone()));
    view.revision = 1;
    pane.queue_view_update(view.clone());
    let mut stale = view.clone();
    stale.revision = 0;
    pane.queue_view_update(stale);
    assert_eq!(pane.view_update, Some(view));
    pane.close().await;
    drop(pane);
    daemon.shutdown().await?;
    Ok(())
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn resize_results_require_a_pending_id_and_expire_without_disconnect() -> Result<()> {
    let mut daemon = test_daemon::TestDaemon::start().await?;
    let session = daemon
      .create_echo_session("resize-correlation", "first", TerminalSize::default())
      .await?;
    let transport = crate::transport::LocalTransport(daemon.socket.clone());
    let mut pane = Pane::open(
      &transport,
      &session,
      TerminalSize::default(),
      ReconnectLeases::new(true, true),
      None,
      ConnectionMode::Startup,
    )
    .await?;
    let rejected = ctmux_proto::PaneResizeOutcome::Rejected {
      code: ErrorCode::InvalidRequest,
      message: "no matching divider".into(),
    };
    assert!(
      pane
        .apply_event(AttachmentEvent::PaneResizeResult {
          request_id: "unknown".into(),
          outcome: rejected.clone()
        })
        .await?
        .is_none()
    );
    assert!(pane.resize_results.is_empty());
    pane
      .pending_resizes
      .insert("expected".into(), tokio::time::Instant::now());
    assert_eq!(
      pane
        .apply_event(AttachmentEvent::PaneResizeResult {
          request_id: "expected".into(),
          outcome: rejected.clone()
        })
        .await?,
      Some("no matching divider".into())
    );
    assert!(pane.connected);
    assert!(pane.pending_resizes.is_empty());
    assert_eq!(
      pane.resize_results.pop_front(),
      Some(("expected".into(), rejected))
    );
    pane.pending_resizes.insert(
      "expired".into(),
      tokio::time::Instant::now() - Duration::from_secs(6),
    );
    assert_eq!(
      pane.drain().await?,
      Some("Pane resize acknowledgement timed out".into())
    );
    assert!(pane.pending_resizes.is_empty());
    assert!(pane.connected);
    assert_eq!(
      pane.resize_results.pop_front(),
      Some((
        "expired".into(),
        PaneResizeOutcome::Rejected {
          code: ErrorCode::Internal,
          message: RESIZE_TIMEOUT_MESSAGE.into(),
        }
      ))
    );
    assert!(
      pane
        .apply_resize_result(
          "expired",
          PaneResizeOutcome::Rejected {
            code: ErrorCode::InvalidRequest,
            message: "late acknowledgement".into(),
          },
        )
        .is_none()
    );
    assert!(pane.resize_results.is_empty());
    pane.close().await;
    drop(pane);
    daemon.shutdown().await?;
    Ok(())
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn divider_resize_updates_view_and_rejects_unsupported_or_busy_commands() -> Result<()> {
    let mut daemon = test_daemon::TestDaemon::start().await?;
    let session = daemon
      .create_echo_session("divider-correlation", "first", TerminalSize::default())
      .await?;
    let ctmux_proto::ServerMessage::ViewSnapshot { view } = daemon
      .request(ctmux_proto::ClientMessage::GetView {
        session: session.clone(),
      })
      .await?
    else {
      return Err("expected initial view".into());
    };
    let terminal_id = view.terminals[0].terminal_id.clone();
    daemon
      .split_echo(
        &terminal_id,
        ctmux_proto::SplitAxis::Horizontal,
        "second",
        TerminalSize::default(),
      )
      .await?;
    let transport = crate::transport::LocalTransport(daemon.socket.clone());
    let mut pane = Pane::open(
      &transport,
      &terminal_id,
      TerminalSize::default(),
      ReconnectLeases::new(true, true),
      None,
      ConnectionMode::Startup,
    )
    .await?;
    let ctmux_proto::ServerMessage::ViewSnapshot { view } = daemon
      .request(ctmux_proto::ClientMessage::GetView {
        session: session.clone(),
      })
      .await?
    else {
      return Err("expected split view".into());
    };
    let divider = DividerResize {
      view_id: view.view_id,
      expected_revision: view.revision,
      split_path: Vec::new(),
      boundary: 0,
      position: view.panes[0].columns + 3,
    };
    pane
      .resize_divider(divider.clone(), "divider-1".into())
      .await?;
    tokio::time::timeout(Duration::from_secs(3), async {
      while pane.resize_results.is_empty() {
        if let Some(notice) = pane.drain().await? {
          return Err(notice.into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
      Result::Ok(())
    })
    .await??;
    let Some((request_id, PaneResizeOutcome::Applied { view })) = pane.resize_results.pop_front()
    else {
      return Err("expected applied divider result".into());
    };
    assert_eq!(request_id, "divider-1");
    assert_eq!(view.panes[0].columns, divider.position);
    let mut queued_view = pane
      .view_update
      .clone()
      .ok_or("expected queued view update")?;
    // The acknowledgement and broadcast can snapshot terminal output at
    // different times while describing the same layout revision.
    for (queued, acknowledged) in queued_view.terminals.iter_mut().zip(&view.terminals) {
      queued.next_sequence = acknowledged.next_sequence;
    }
    assert_eq!(queued_view, *view);
    assert!(pane.pending_resizes.is_empty());

    assert_resize_command_limits(&mut pane, &transport, terminal_id, divider).await?;
    pane.close().await;
    drop(pane);
    daemon.shutdown().await?;
    Ok(())
  }

  async fn assert_resize_command_limits(
    pane: &mut Pane,
    transport: &dyn Transport,
    terminal_id: String,
    divider: DividerResize,
  ) -> Result<()> {
    // Negotiate a separate attachment, then use its contract and paused command
    // queue to exercise the TUI adapter without depending on daemon timing.
    let (stream, mut attached) = ctmux_client::begin_attach(
      transport.connect().await?,
      &identity(),
      AttachRequest {
        history_rows: None,
        session: terminal_id,
        resume_from: None,
        terminal_size: TerminalSize::default(),
        request_input_lease: false,
        request_layout_lease: false,
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await?;
    attached.handshake_info.protocol_version = ctmux_proto::CONTRACT_V1_1_16;
    let (legacy_controller, legacy_control, _events) =
      AttachmentController::new(stream, &attached, AttachmentControllerOptions::default())?;
    let active_control = std::mem::replace(&mut pane.control, legacy_control);
    let error = pane
      .resize_divider(divider.clone(), "legacy-divider".into())
      .await
      .expect_err("contract 16 cannot resize an exact divider");
    assert_eq!(
      error.downcast_ref::<ctmux_client::AttachmentCommandError>(),
      Some(&ctmux_client::AttachmentCommandError::DividerResizeUnavailable)
    );
    assert!(pane.pending_resizes.is_empty());
    drop(legacy_controller);

    attached.handshake_info.protocol_version = ctmux_proto::PROTOCOL_VERSION;
    attached.layout_lease = ctmux_proto::LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (stream, _peer) = tokio::io::duplex(4096);
    let (paused_controller, paused_control, _events) = AttachmentController::new(
      stream,
      &attached,
      AttachmentControllerOptions {
        command_queue_capacity: 1,
        ..Default::default()
      },
    )?;
    pane.control = paused_control;
    pane
      .resize_divider(divider.clone(), "queued-divider".into())
      .await?;
    assert!(pane.pending_resizes.contains_key("queued-divider"));
    let error = pane
      .resize_divider(divider.clone(), "blocked-divider".into())
      .await
      .expect_err("a full command queue must not stall the TUI");
    assert_eq!(error.to_string(), "Pane resize command queue is busy");
    assert!(!pane.pending_resizes.contains_key("blocked-divider"));
    for index in 1..MAX_PENDING_RESIZES {
      pane
        .pending_resizes
        .insert(format!("pending-{index}"), tokio::time::Instant::now());
    }
    let error = pane
      .resize_divider(divider, "excess-divider".into())
      .await
      .expect_err("pending resize acknowledgements must stay bounded");
    assert_eq!(
      error.to_string(),
      "Waiting for earlier pane resize requests"
    );
    assert_eq!(pane.pending_resizes.len(), MAX_PENDING_RESIZES);
    pane.pending_resizes.clear();
    pane.control = active_control;
    drop(paused_controller);
    Ok(())
  }
}
