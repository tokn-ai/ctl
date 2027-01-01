use super::{App, NoticeKind, Overlay};
use crate::{
  Result, deadline,
  prompt::{Event as PromptEvent, Prompt},
  transport::LocalTransport,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ctmux_client::session::SessionId;
use ctmux_proto::SessionInfo;
use std::{
  fmt::Write as _,
  time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

#[path = "sessions/picker.rs"]
mod picker;
#[path = "sessions/view.rs"]
mod view;
pub(super) use super::picker::Picker;
pub(super) use picker::Action;
pub(crate) use view::SessionDialog;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionEdit {
  Rename(String),
  Terminate,
}

/// Identity and display label captured before editing or confirming a mutation.
/// Name changes or reordered lists must never redirect the requested action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
  pub id: String,
  pub name: String,
}

impl Target {
  pub(crate) fn validate_name(name: &str) -> std::result::Result<(), &'static str> {
    if name.trim().is_empty() {
      return Err("Session name cannot be empty");
    }
    ctmux_core::validate_session_name(name)
      .map_err(|_| "Use 1–64 ASCII letters, digits, dots, hyphens or underscores")
  }

  pub(crate) fn details(&self, host: &str) -> Vec<(&'static str, String)> {
    vec![
      ("Host", host.to_owned()),
      ("Session", self.name.clone()),
      ("ID", self.id.clone()),
    ]
  }
}

impl From<&SessionInfo> for Target {
  fn from(session: &SessionInfo) -> Self {
    Self {
      id: session.session_id.clone(),
      name: session.name.clone(),
    }
  }
}

pub(super) struct NameEntry {
  target: Option<Target>,
  picker: Option<Box<Picker>>,
  pub(super) input: Prompt,
}

impl Overlay {
  fn picker(&mut self) -> Option<&mut Picker> {
    match self {
      Self::Sessions(picker) => Some(picker),
      Self::PaneList(list) => Some(&mut list.picker),
      Self::SessionName(entry) => entry.picker.as_deref_mut(),
      _ => None,
    }
  }

  pub(super) fn invalidate_picker(&mut self) {
    if let Some(picker) = self.picker() {
      picker.invalidate();
    }
  }

  pub(super) fn picker_draw_due(&mut self) -> bool {
    self.picker().is_none_or(Picker::take_dirty)
  }
}

impl App<'_> {
  /// A workspace edit uses the same ID checks and archive policy as the
  /// session manager. No session is selected and no pane is attached.
  pub(crate) async fn edit_workspace_session(
    &mut self,
    target: &Target,
    edit: &SessionEdit,
  ) -> Result<()> {
    self.runtime = true;
    match edit {
      SessionEdit::Rename(name) => self.rename_session(target, name.clone()).await,
      SessionEdit::Terminate => self.terminate_session(target, false).await,
    }
  }

  pub(crate) async fn start_resume(&mut self) -> Result<()> {
    self.list().await?;
    if self.sessions.is_empty() && !self.read_only {
      self.create().await?;
    } else {
      self.open_sessions();
    }
    Ok(())
  }

  pub(super) async fn resolve_session_target(&mut self, selector: Option<&str>) -> Result<Target> {
    self.list().await?;
    let selector = selector
      .or_else(|| self.view.as_ref().map(|view| view.session_id.as_str()))
      .ok_or("No active session; specify -t NAME_OR_ID")?;
    self
      .sessions
      .iter()
      .find(|session| session.session_id == selector)
      .or_else(|| {
        self
          .sessions
          .iter()
          .find(|session| session.name == selector)
      })
      .map(Target::from)
      .ok_or_else(|| format!("Session not found: {selector}").into())
  }

  pub(super) async fn rename_session(&mut self, target: &Target, name: String) -> Result<()> {
    if self.read_only {
      return Err("This attachment is read only".into());
    }
    Target::validate_name(&name)?;
    // SessionInfo has no revision. Drop an older pending list observation
    // before updating its name; view snapshots have their own ordered revision.
    self.maintenance.cancel_refresh();
    // The original session can disappear while the user edits its name.
    self.session_view_by_id(&target.id).await?;
    let client = self.session_client("rename session").await?;
    let local = LocalTransport(self.socket.clone());
    let session = deadline::request(self.transport.unwrap_or(&local), "rename session", async {
      Ok(client.rename(SessionId(target.id.clone()), name).await?)
    })
    .await?;
    if let Some(current) = self
      .sessions
      .iter_mut()
      .find(|current| current.session_id == target.id)
    {
      *current = session.clone();
    }
    if let Some(view) = self
      .view
      .as_mut()
      .filter(|view| view.session_id == target.id)
    {
      view.session_name.clone_from(&session.name);
      // Fetch the committed revision so a delayed older snapshot cannot undo
      // this name. A failed observation does not replay the successful rename.
      match self.session_view_by_id(&target.id).await {
        Ok(view) => {
          if let Err(error) = self.adopt_view(view).await {
            self.notice(format!(
              "Renamed session {}; could not refresh view: {error}",
              session.name
            ));
          }
        }
        Err(error) => self.notice(format!(
          "Renamed session {}; could not refresh view: {error}",
          session.name
        )),
      }
    }
    Ok(())
  }

  async fn terminate_session(&mut self, target: &Target, return_to_picker: bool) -> Result<()> {
    if self.read_only {
      return Err("This attachment is read only".into());
    }
    self.maintenance.cancel_refresh();
    let active = self
      .view
      .as_ref()
      .is_some_and(|view| view.session_id == target.id);
    let archived = self.archive_before_termination(target, active).await?;
    if !archived {
      // Without an archive there was no returned ID to check against the dialog.
      self.session_view_by_id(&target.id).await?;
    }
    let client = self.session_client("terminate session").await?;
    let local = LocalTransport(self.socket.clone());
    deadline::request(
      self.transport.unwrap_or(&local),
      "terminate session",
      async { Ok(client.terminate(SessionId(target.id.clone())).await?) },
    )
    .await?;
    let mut archive_error = None;
    if active {
      if !archived {
        self.ended = Some("Session terminated".into());
        archive_error = self.save_archive().err();
      }
      self.detach().await;
      self.view = None;
      self.selected_id.clear();
      self.focused.clear();
      self.copies.clear();
      self.archived_panes.clear();
      self.ended = None;
    }
    self
      .sessions
      .retain(|session| session.session_id != target.id);
    self.retain_navigation();
    if active || return_to_picker {
      self.open_sessions();
    } else {
      self.overlay = Overlay::None;
    }
    let mut message = format!(
      "Terminated session {} ({})",
      target.name,
      short_id(&target.id)
    );
    if let Some(error) = archive_error {
      write!(message, "; could not save archive: {error}").expect("writing a string cannot fail");
    }
    self.notice(message);
    Ok(())
  }

  async fn archive_before_termination(&self, target: &Target, active: bool) -> Result<bool> {
    let client = self.session_client("archive session").await?;
    let local = LocalTransport(self.socket.clone());
    let archive = deadline::request(self.transport.unwrap_or(&local), "archive session", async {
      Ok(client.archive(SessionId(target.id.clone())).await?)
    })
    .await?;
    let Some(mut archive) = archive else {
      return Ok(false);
    };
    if archive.info.session_id != target.id {
      return Err("Archive session does not match the requested session".into());
    }
    archive.info.host_key = Some(self.archive_key());
    archive.info.reason = Some("Session terminated".into());
    if active {
      for pane in &self.archived_panes {
        if !archive
          .panes
          .iter()
          .any(|current| current.terminal_id == pane.terminal_id)
        {
          archive.panes.push(pane.clone().into());
        }
      }
    }
    let store = self.archive_store()?;
    tokio::task::spawn_blocking(move || store.save_compact(archive)).await??;
    Ok(true)
  }

  pub(super) fn open_sessions(&mut self) {
    self.clear_action_notice();
    let picker = Picker::new(
      self
        .sessions
        .get(self.session_index())
        .map(|session| session.session_id.as_str()),
    );
    self.overlay = Overlay::Sessions(Box::new(picker));
  }

  fn clear_action_notice(&mut self) {
    if self.notice_kind == NoticeKind::Action {
      self.message_until = Instant::now();
    }
  }

  fn take_picker(&mut self) -> Option<Box<Picker>> {
    match std::mem::replace(&mut self.overlay, Overlay::None) {
      Overlay::Sessions(picker) => Some(picker),
      Overlay::None => None,
      _ => unreachable!("session action outside a terminal or session list"),
    }
  }

  fn begin_session_name(&mut self, target: Option<Target>) {
    self.clear_action_notice();
    let mut input = Prompt::default();
    input.open_text(target.as_ref().map_or("", |target| target.name.as_str()));
    self.overlay = Overlay::SessionName(Box::new(NameEntry {
      target,
      picker: self.take_picker(),
      input,
    }));
  }

  pub(super) async fn session_overlay_key(&mut self, key: KeyEvent) -> Result<Option<bool>> {
    if matches!(self.overlay, Overlay::Sessions(_) | Overlay::SessionName(_)) {
      self.clear_action_notice();
    }
    if matches!(self.overlay, Overlay::SessionName(_)) {
      self.session_name_key(key).await;
      return Ok(Some(false));
    }
    if let Overlay::KillSession { target, picker } = &mut self.overlay {
      if key.kind != KeyEventKind::Press {
        return Ok(Some(false));
      }
      let target = target.clone();
      let return_to_picker = picker.is_some();
      self.overlay = picker.take().map_or(Overlay::None, Overlay::Sessions);
      if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
        self.terminate_session(&target, return_to_picker).await?;
      }
      return Ok(Some(false));
    }
    let Overlay::Sessions(picker) = &mut self.overlay else {
      return Ok(None);
    };
    let action = picker.session_key(key, &self.sessions, self.size.1);
    self.session_action(action).await.map(Some)
  }

  pub(super) async fn session_action(&mut self, action: Action) -> Result<bool> {
    match action {
      Action::Stay => {}
      Action::Actions(target) => self.open_picker_actions(target),
      Action::Close => {
        if self.view.is_none() || self.ended.is_some() {
          return Ok(true);
        }
        self.overlay = Overlay::None;
      }
      Action::New | Action::Rename(_) | Action::Terminate(_) if self.read_only => {
        self.notice("This attachment is read only".into());
      }
      Action::New => self.begin_session_name(None),
      Action::Open(target) => {
        let view = self.session_view_by_id(&target.id).await?;
        self.select_view(&target.id, view).await?;
        self.message_until = Instant::now();
      }
      Action::Rename(target) => self.begin_session_name(Some(target)),
      Action::Terminate(target) => {
        self.overlay = Overlay::KillSession {
          target,
          picker: self.take_picker(),
        };
      }
    }
    Ok(false)
  }

  async fn session_name_key(&mut self, key: KeyEvent) {
    let Overlay::SessionName(entry) = &mut self.overlay else {
      unreachable!()
    };
    let event = entry.input.key(key);
    if event == PromptEvent::Stay {
      return;
    }
    let Overlay::SessionName(mut entry) = std::mem::replace(&mut self.overlay, Overlay::None)
    else {
      unreachable!()
    };
    let PromptEvent::Submit(name) = event else {
      self.overlay = entry.picker.map_or(Overlay::None, Overlay::Sessions);
      return;
    };

    self.message_until = Instant::now();
    let result = if let Some(target) = &entry.target {
      self.rename_session(target, name.clone()).await
    } else {
      self.create_named(Some(name.clone())).await
    };
    match result {
      Ok(()) if entry.target.is_some() => {
        if let Some(mut picker) = entry.picker {
          picker.retain_selection(&self.sessions);
          self.overlay = Overlay::Sessions(picker);
        }
      }
      Ok(()) => {}
      Err(error) => {
        entry.input.open_text(&name);
        self.overlay = Overlay::SessionName(entry);
        self.notice(error.to_string());
      }
    }
  }
}

fn short_id(id: &str) -> &str {
  let end = id
    .char_indices()
    .nth(8)
    .map_or(id.len(), |(index, _)| index);
  &id[..end]
}

fn age(created_at_ms: u64) -> String {
  let now = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_millis();
  let seconds = now.saturating_sub(u128::from(created_at_ms)) / 1_000;
  if seconds < 60 {
    format!("{seconds}s")
  } else if seconds < 3_600 {
    format!("{}m", seconds / 60)
  } else if seconds < 86_400 {
    format!("{}h", seconds / 3_600)
  } else {
    format!("{}d", seconds / 86_400)
  }
}

#[cfg(all(test, unix))]
#[path = "sessions_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sessions/picker_tests.rs"]
mod picker_tests;
