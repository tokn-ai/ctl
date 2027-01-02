//! Own a single pane on a Tokio task. Only the latest graphical frame is
//! retained, while canonical PTY bytes are always applied in order by Pane.
#![allow(
  clippy::cast_precision_loss,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "pixel coordinates are clamped to the viewport before indexing cells"
)]

use crate::{
  api::{Action, InputMode, Key, Terminal, Touch, ViewerState},
  ssh::Ssh,
  surface::{Output, Picture},
};
use ctmux_proto::{BorrowTimeout, InputDecision, InputRequest, LeaseKind, TerminalSize};
use ctmux_renderer::{Grid, Viewport};
use ctmux_terminal::{
  Result,
  copy::{Action as CopyAction, BottomBehavior, CopyMode},
  deadline::ConnectionMode,
  pane::{Pane, ReconnectLeases},
  transport::Transport,
};
use std::{sync::Arc, time::Duration};
use tokio::{
  sync::{mpsc, oneshot, watch},
  time::{Instant, sleep_until},
};

pub enum Command {
  Action(Action, u32, Option<u64>),
  Input {
    epoch: u32,
    revision: u64,
    text: String,
    key: Option<Key>,
    paste: bool,
  },
  Resize(u32, u32),
  Gesture {
    dx: f32,
    dy: f32,
    scale: f32,
  },
  Select(Touch, f32, f32),
  Find(String, bool),
  Copy(oneshot::Sender<String>),
}

pub struct Handle {
  pub id: u32,
  pub state: watch::Receiver<ViewerState>,
  tx: mpsc::Sender<Command>,
  shutdown: watch::Sender<bool>,
}

impl Handle {
  pub fn send(&self, command: Command) -> std::result::Result<(), String> {
    self.tx.try_send(command).map_err(|e| e.to_string())
  }
  pub fn close(&self) {
    self.shutdown.send_replace(true);
  }
}

impl Drop for Handle {
  fn drop(&mut self) {
    self.close();
  }
}

pub async fn open(transport: Arc<Ssh>, terminal: Terminal) -> Result<Handle> {
  let size = TerminalSize {
    columns: terminal.columns,
    rows: terminal.rows,
    ..Default::default()
  };
  let pane = Pane::open(
    transport.as_ref(),
    &terminal.id,
    size,
    ReconnectLeases::new(false, false),
    None,
    ConnectionMode::Startup,
  )
  .await?;
  Ok(start(transport, terminal.id, pane))
}

fn start(transport: Arc<Ssh>, terminal: String, pane: Pane) -> Handle {
  let (tx, commands) = mpsc::channel(128);
  let (shutdown, stop) = watch::channel(false);
  let (errors, surface_error) = watch::channel(None);
  let output = Output::register(errors);
  let id = output.id;
  let actor = Viewer {
    transport,
    terminal,
    pane,
    output,
    camera: Camera::default(),
    epoch: 1,
    copy: None,
    message: None,
    surface_error,
  };
  let (states, state) = watch::channel(actor.state());
  tokio::spawn(actor.run(commands, stop, states));
  Handle {
    id,
    state,
    tx,
    shutdown,
  }
}

struct Camera {
  width: u32,
  height: u32,
  zoom: f32,
  x: f32,
  y: f32,
  drag: f32,
  follow: bool,
}

impl Default for Camera {
  fn default() -> Self {
    Self {
      width: 0,
      height: 0,
      zoom: 1.,
      x: 0.,
      y: 0.,
      drag: 0.,
      follow: true,
    }
  }
}

impl Camera {
  fn view(&self, columns: usize) -> Viewport {
    let mut view = Viewport::fit(self.width, self.height, columns, self.zoom);
    // A landscape IME can leave only a narrow strip. Preserve the line above
    // the cursor so a command's result is still visible after pressing Enter.
    let max_height = (self.height / 2).max(6) as f32;
    if view.cell_height > max_height {
      view.cell_height = max_height;
      view.cell_width = max_height * 0.5;
    }
    view
  }

  fn fit_history(&self, copy: &mut CopyMode, columns: usize) {
    // Growing the viewport (for example when a long press closes the IME)
    // must not move the selected token out from under the user's finger.
    copy.viewport_rows = self
      .view(columns)
      .visible_rows()
      .min(copy.lines.len().saturating_sub(copy.top).max(1));
  }

  fn reveal_match(&mut self, copy: &CopyMode, columns: usize) {
    self.x = (copy.cursor_column() as f32 * self.view(columns).cell_width
      - self.width as f32 * 0.25)
      .max(0.);
  }

  fn picture(&mut self, grid: Grid) -> Picture {
    let mut view = self.view(grid.columns).pan(&grid, self.x, self.y);
    if self.follow {
      view = view.follow(&grid);
    }
    self.x = view.left;
    self.y = view.top;
    Picture { view, grid }
  }
}

struct Viewer {
  transport: Arc<Ssh>,
  terminal: String,
  pane: Pane,
  output: Arc<Output>,
  camera: Camera,
  epoch: u32,
  copy: Option<CopyMode>,
  message: Option<String>,
  surface_error: watch::Receiver<Option<String>>,
}

impl Viewer {
  fn state(&self) -> ViewerState {
    let lease = self.pane.control.state().leases().input;
    let control = lease.input_control.as_ref();
    let pending = control.and_then(|c| c.pending.as_ref());
    let input = if !self.pane.connected {
      InputMode::Watch
    } else if pending.is_some_and(|p| p.by_client) {
      InputMode::Requesting
    } else if lease.owned_by_client {
      if pending.is_some() {
        InputMode::Incoming
      } else {
        InputMode::Owner
      }
    } else if control
      .and_then(|c| c.borrowed.as_ref())
      .is_some_and(|loan| loan.lent_by_client)
    {
      InputMode::Lent
    } else {
      InputMode::Watch
    };
    ViewerState {
      connected: self.pane.connected,
      ended: self.pane.ended.is_some() || self.pane.revoked,
      input,
      requester: pending.map(|p| p.requester.clone()),
      request: pending.map(|p| match p.request {
        InputRequest::Acquire => "take input".into(),
        InputRequest::Borrow {
          timeout: BorrowTimeout::DurationMs(ms),
        } => format!("borrow input for {}s", ms.div_ceil(1000)),
        InputRequest::Borrow {
          timeout: BorrowTimeout::IdleMs(ms),
        } => format!("borrow input until idle for {}s", ms.div_ceil(1000)),
      }),
      request_id: pending.map(|p| p.request_id),
      remaining_ms: pending.map_or(0, |p| p.remaining_ms),
      revision: lease.input_revision(),
      epoch: self.epoch,
      reviewing: self.copy.is_some(),
      has_selection: self.copy.as_ref().is_some_and(CopyMode::has_selection),
      history: self
        .copy
        .as_ref()
        .map(|copy| copy.history_status(0, copy.viewport_rows)),
      message: self.pane.ended.clone().or_else(|| self.message.clone()),
      surface_error: self.surface_error.borrow().clone(),
    }
  }

  fn draw(&mut self) {
    if self.camera.width == 0 || self.camera.height == 0 {
      return;
    }
    let grid = if let Some(copy) = &self.copy {
      Grid::frozen(copy, self.pane.model.vt.size().0)
    } else {
      Grid::live(&self.pane.model)
    };
    self.output.publish(self.camera.picture(grid));
  }

  async fn run(
    mut self,
    mut commands: mpsc::Receiver<Command>,
    mut stop: watch::Receiver<bool>,
    states: watch::Sender<ViewerState>,
  ) {
    let mut next_frame = Instant::now();
    let mut dirty = true;
    let mut attempts = 0;
    loop {
      let retry = !self.pane.connected && self.pane.ended.is_none() && !self.pane.revoked;
      if retry && attempts < 4 {
        let delay = Duration::from_millis(400 << attempts);
        attempts += 1;
        self.message = Some(format!("Reconnecting… ({attempts}/4)"));
        states.send_replace(self.state());
        let reconnect = async {
          tokio::time::sleep(delay).await;
          self.transport.reset().await;
          Pane::open(
            self.transport.as_ref(),
            &self.terminal,
            self.pane.control.state().terminal_size(),
            ReconnectLeases::new(false, false),
            Some(self.pane.token.clone()),
            ConnectionMode::Startup,
          )
          .await
        };
        let result = tokio::select! {
          _ = stop.changed() => break,
          result = reconnect => result,
        };
        match result {
          Ok(pane) => {
            self.pane = pane;
            self.epoch = self.epoch.wrapping_add(1);
            self.live();
            attempts = 0;
            self.message = None;
            dirty = true;
          }
          Err(error) => {
            if !self.transport.is_retryable(&error) {
              attempts = 4;
            }
            self.message = Some(error.to_string());
          }
        }
        states.send_replace(self.state());
        continue;
      }
      tokio::select! {
        _ = stop.changed() => break,
        _ = self.surface_error.changed() => {}
        command = commands.recv() => {
          let Some(command) = command else { break; };
          if matches!(command, Command::Action(Action::Reconnect, ..)) && retry {
            attempts = 0;
            continue;
          }
          if let Err(error) = self.command(command).await {
            self.message = Some(error.to_string());
          }
          dirty = true;
        }
        () = self.pane.wait_for_activity(), if self.pane.connected => {
          match self.pane.drain().await {
            Ok(Some(notice)) => self.message = Some(notice),
            Ok(None) => {}
            Err(error) => {
              self.message = Some(error.to_string());
              self.pane.connected = false;
            }
          }
          dirty = true;
        }
        () = sleep_until(next_frame), if dirty => {
          self.draw();
          dirty = false;
          next_frame = Instant::now() + Duration::from_millis(16);
        }
      }
      if let Some(copy) = self.copy.as_mut() {
        let selected = copy.has_selection();
        self.pane.update_copy(copy);
        if !selected && copy.has_selection() {
          self.camera.reveal_match(copy, self.pane.model.vt.size().0);
          self.message = None;
          dirty = true;
        }
      }
      let state = self.state();
      states.send_if_modified(|old| {
        if *old == state {
          false
        } else {
          *old = state;
          true
        }
      });
    }
    drop(self.output);
    self.pane.close().await;
  }

  async fn action(&mut self, action: Action, epoch: u32, request_id: Option<u64>) -> Result<()> {
    self.message = None;
    if epoch != self.epoch {
      return Ok(());
    }
    if matches!(action, Action::Live) {
      self.live();
      return Ok(());
    }
    if !self.pane.connected {
      return Ok(());
    }
    let control = &self.pane.control;
    match action {
      Action::Acquire => control.acquire_input().await?,
      Action::Release => control.release_lease(LeaseKind::Input).await?,
      Action::Allow | Action::Decline | Action::Cancel => {
        // Never answer a different request that arrived after the tap.
        let id = request_id.ok_or("No pending request")?;
        let decision = match action {
          Action::Allow => InputDecision::Allow,
          Action::Decline => InputDecision::Decline,
          _ => InputDecision::Cancel,
        };
        control.respond_input(id, decision).await?;
      }
      Action::Reconnect | Action::Live => {}
    }
    Ok(())
  }

  async fn command(&mut self, command: Command) -> Result<()> {
    match command {
      Command::Action(action, epoch, request_id) => {
        return self.action(action, epoch, request_id).await;
      }
      Command::Input {
        epoch,
        revision,
        text,
        key,
        paste,
      } => {
        if !self.pane.connected || self.epoch != epoch {
          return Err("Input dropped after reconnect".into());
        }
        let model = &self.pane.model;
        let bytes = encode(
          text,
          key,
          paste,
          model.bracketed_paste,
          model.vt.cursor_key_app_mode(),
        );
        if !bytes.is_empty() {
          self
            .pane
            .control
            .input_for_lease(bytes, revision, false)
            .await?;
          self.message = None;
          self.live();
        }
      }
      Command::Resize(width, height) => {
        self.camera.width = width.clamp(1, 8192);
        self.camera.height = height.clamp(1, 8192);
        self.fit_copy();
      }
      Command::Gesture { dx, dy, scale } => self.gesture(dx, dy, scale),
      Command::Select(phase, x, y) => {
        if matches!(phase, Touch::Start) {
          self.freeze();
        }
        if let Some(copy) = self.copy.as_mut() {
          let mut view = self.camera.view(self.pane.model.vt.size().0);
          view.left = self.camera.x;
          let (column, row) = view.cell_at(x, y);
          match phase {
            Touch::Start => copy.begin_touch(column, row),
            Touch::Extend => copy.drag(column, row),
            Touch::Finish => {
              copy.finish_drag();
            }
          }
        }
      }
      Command::Find(text, previous) => {
        self.freeze();
        if let Some(copy) = &mut self.copy {
          self.message = (!copy.find(&text, previous)).then(|| "No match in loaded history".into());
          if self.message.is_none() {
            self.camera.reveal_match(copy, self.pane.model.vt.size().0);
          }
        }
      }
      Command::Copy(tx) => {
        let _ = tx.send(
          self
            .copy
            .as_ref()
            .and_then(CopyMode::selected_text)
            .unwrap_or_default(),
        );
      }
    }
    Ok(())
  }

  fn live(&mut self) {
    self.copy = None;
    self.camera.follow = true;
    self.camera.drag = 0.;
  }

  fn fit_copy(&mut self) {
    if let Some(copy) = self.copy.as_mut() {
      self.camera.fit_history(copy, self.pane.model.vt.size().0);
    }
  }

  fn freeze(&mut self) {
    if self.copy.is_some() {
      return;
    }
    let (columns, rows) = self.pane.model.vt.size();
    let mut copy = self.pane.freeze_history(columns);
    let view = self.camera.view(columns);
    copy.viewport_rows = view.visible_rows().min(rows);
    let start = (self.camera.y / view.cell_height).round() as usize;
    copy.top = (copy.lines.len().saturating_sub(rows) + start)
      .min(copy.lines.len().saturating_sub(copy.viewport_rows));
    copy.bottom_behavior = BottomBehavior::ReturnToLive;
    self.copy = Some(copy);
    self.camera.follow = false;
    self.camera.y = 0.;
  }

  fn gesture(&mut self, dx: f32, dy: f32, scale: f32) {
    if ![dx, dy, scale].into_iter().all(f32::is_finite) {
      return;
    }
    let columns = self.pane.model.vt.size().0;
    let previous = self.camera.zoom;
    self.camera.zoom = (previous * scale).clamp(1., 5.);
    let ratio = self.camera.zoom / previous;
    self.camera.follow = false;
    self.camera.x = ((self.camera.x + self.camera.width as f32 * 0.5) * ratio
      - self.camera.width as f32 * 0.5
      - dx)
      .max(0.);
    if (scale - 1.).abs() > f32::EPSILON {
      self.camera.y = ((self.camera.y + self.camera.height as f32 * 0.5) * ratio
        - self.camera.height as f32 * 0.5
        - dy)
        .max(0.);
      self.fit_copy();
      return;
    }
    if self.copy.is_none() {
      let remaining = self.camera.y - dy;
      self.camera.y = remaining.max(0.);
      if remaining >= 0. || !self.pane.model.primary_active() {
        return;
      }
      self.camera.drag -= remaining;
    } else {
      self.camera.drag += dy;
    }
    let view = self.camera.view(columns);
    let delta = (self.camera.drag / view.cell_height).trunc() as i32;
    if delta == 0 {
      return;
    }
    self.camera.drag -= delta as f32 * view.cell_height;
    self.freeze();
    if let Some(copy) = &mut self.copy
      && matches!(
        copy.scroll(delta > 0, delta.unsigned_abs() as usize, copy.viewport_rows),
        CopyAction::Close
      )
    {
      self.live();
    } else {
      self.fit_copy();
    }
  }
}

fn encode(
  text: String,
  key: Option<Key>,
  paste: bool,
  bracketed: bool,
  application: bool,
) -> Vec<u8> {
  if let Some(key) = key {
    let suffix = match key {
      Key::Esc => return vec![0x1b],
      Key::Tab => return vec![b'\t'],
      Key::Enter => return vec![b'\r'],
      Key::Backspace => return vec![0x7f],
      Key::Up => "A",
      Key::Down => "B",
      Key::Right => "C",
      Key::Left => "D",
      Key::Home => "H",
      Key::End => "F",
      Key::Delete => "3~",
      Key::PageUp => "5~",
      Key::PageDown => "6~",
    };
    let mode = if application && !suffix.ends_with('~') {
      "O"
    } else {
      "["
    };
    return format!("\x1b{mode}{suffix}").into_bytes();
  }
  if paste && bracketed {
    // A pasted escape must not terminate bracketed paste before the last byte.
    return format!(
      "\x1b[200~{}\x1b[201~",
      text.replace(['\u{1b}', '\u{9b}'], "")
    )
    .into_bytes();
  }
  text.into_bytes()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn compact_keyboard_keeps_output_and_selection_in_view() {
    let mut camera = Camera {
      width: 1280,
      height: 99,
      zoom: 2.,
      ..Default::default()
    };
    assert!(camera.view(80).visible_rows() >= 2);
    let mut copy = CopyMode::new((0..30).map(|n| format!("row-{n}")).collect());
    copy.top = 24;
    camera.fit_history(&mut copy, 80);
    copy.begin_touch(2, 1);
    camera.height = 900;
    camera.fit_history(&mut copy, 80);
    assert_eq!(copy.top, 24);
    assert_eq!(copy.viewport_rows, 6);
    assert_eq!(copy.selected_text().as_deref(), Some("row-25"));
    copy.drag(4, 1);
    copy.finish_drag();
    assert_eq!(copy.selected_text().as_deref(), Some("w-2"));
  }

  #[test]
  fn keyboard_modes_and_paste() {
    assert_eq!(
      encode(String::new(), Some(Key::Left), false, false, true),
      b"\x1bOD"
    );
    assert_eq!(
      encode(String::new(), Some(Key::PageUp), false, false, true),
      b"\x1b[5~"
    );
    assert_eq!(
      encode("中文".into(), None, false, true, false),
      "中文".as_bytes()
    );
    assert_eq!(
      encode("a\x1b[201~b".into(), None, true, true, false),
      b"\x1b[200~a[201~b\x1b[201~"
    );
  }
}
