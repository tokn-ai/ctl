//! Portable workspace data for a new daemon with new shells and PTYs.

use super::{
  LayoutExt, NewTerminal, Session, SessionLifecycle, SessionManager, SessionRegistry, Terminal,
  TerminalOwner, TerminalState, View,
  durable_history::{self, DurableHistory},
  lock, refresh_checkpoint,
};
use crate::history_store::{HistoryWindow, PaneUpdate};
use ctmux_core::history_archive::{Archive, ArchiveInfo, ArchivePane};
use ctmux_proto::{TerminalHistoryRow, TerminalSize, ViewLayout, validate_history_row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use uuid::Uuid;

const INLINE_HISTORY_VERSION: u32 = 1;
const VERSION: u32 = 2;
const MAX_PANES: usize = 1_024;
const MAX_PANE_CELLS: usize = 1024 * 1024;
const MAX_WORKSPACE_CELLS: usize = 8 * MAX_PANE_CELLS;
const MAX_PANE_HISTORY_BYTES: usize = 2 * 1024 * 1024;
const MAX_HISTORY_BYTES: usize = 24 * 1024 * 1024;
const MAX_CWD_BYTES: usize = 32_768;
const RECOVERED: &str = "[Session recovered. Previous processes ended.]";
const MANAGED_INTERRUPTED: &str =
  "[Managed task interrupted. Use the task interface to run it again.]";
const MISSING_CWD: &str =
  "[Previous working directory unavailable. Started in the default directory.]";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedWorkspace {
  // Protect durable history during the live undo window. Never relaunch a
  // closed process from a cold workspace, or write a ticket to disk.
  #[serde(skip)]
  pub(crate) held: HashSet<String>,
  version: u32,
  next_automatic_name: Option<u64>,
  sessions: Vec<SavedSession>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSession {
  id: String,
  name: String,
  created_at_ms: u64,
  view_id: String,
  revision: u64,
  layout: ViewLayout,
  canvas_size: TerminalSize,
  zoomed_terminal_id: Option<String>,
  panes: Vec<SavedPane>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPane {
  id: String,
  name: String,
  created_at_ms: u64,
  cwd: Option<String>,
  size: TerminalSize,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  history: Vec<TerminalHistoryRow>,
  #[serde(default, skip_serializing_if = "is_false")]
  history_truncated: bool,
  #[serde(default)]
  managed_interrupted: bool,
  #[serde(skip)]
  captured: Option<CapturedHistory>,
}

#[derive(Debug)]
struct CapturedHistory {
  window: HistoryWindow,
  committed: Vec<TerminalHistoryRow>,
  retained_prefix_omitted: bool,
}

struct WorkspaceSource {
  session: SavedSession,
  terminals: Vec<Arc<Terminal>>,
}

impl SessionManager {
  pub(crate) fn capture_workspace(&self) -> io::Result<SavedWorkspace> {
    let (next_automatic_name, mut sources, held) = {
      let registry = lock(&self.inner.registry);
      let sources = registry
        .sessions
        .values()
        .filter(|session| !session.closing)
        .filter_map(|session| WorkspaceSource::capture(session, &registry))
        .collect::<Vec<_>>();
      (
        Some(registry.next_automatic_name),
        sources,
        registry.held.keys().cloned().collect(),
      )
    };
    sources.sort_unstable_by(|a, b| a.session.id.cmp(&b.session.id));
    let pane_count: usize = sources.iter().map(|source| source.terminals.len()).sum();
    if pane_count > MAX_PANES {
      return Err(invalid("workspace has too many panes"));
    }
    let history_budget = (MAX_HISTORY_BYTES / pane_count.max(1)).min(MAX_PANE_HISTORY_BYTES);
    let sessions = sources
      .into_iter()
      .map(|mut source| {
        source.session.panes = source
          .terminals
          .iter()
          .map(|terminal| SavedPane::capture(terminal, history_budget))
          .collect();
        source.session
      })
      .collect();
    let workspace = SavedWorkspace {
      held,
      version: VERSION,
      next_automatic_name,
      sessions,
    };
    workspace.validate()?;
    Ok(workspace)
  }

  /// Install into a fresh, unpublished session manager. Ordinary launch and
  /// worker startup keep the independent PTY children and reporters usable.
  pub(crate) fn restore_workspace(
    &self,
    workspace: SavedWorkspace,
    mut load_history: impl FnMut(&str, &str) -> io::Result<Option<HistoryWindow>>,
  ) -> io::Result<()> {
    workspace.validate()?;
    let mut started = RestoringTerminals::default();
    let mut sessions = HashMap::new();
    for session in workspace.sessions {
      let owner = session.owner();
      for pane in &session.panes {
        let window = load_history(&session.id, &pane.id)?.unwrap_or_else(|| HistoryWindow {
          generation: 0,
          next_row: 0,
          rows: pane.history.clone(),
          truncated: pane.history_truncated,
        });
        let (creation, state) = pane.prepare(
          &owner,
          self.inner.journal_capacity_bytes,
          &window,
          #[cfg(windows)]
          self.inner.wsl,
        )?;
        let launched = self
          .launch_terminal(creation, pane.size.clone(), None, |_| state)
          .map_err(io::Error::other)?;
        let terminal = Arc::clone(&launched.terminal);
        terminal.workspace_recovered.store(true, Ordering::Release);
        launched
          .start_workers(&self.inner)
          .map_err(io::Error::other)?;
        started.0.insert(pane.id.clone(), terminal);
      }
      sessions.insert(session.id.clone(), session.into_session());
    }
    let mut registry = lock(&self.inner.registry);
    if !registry.sessions.is_empty()
      || !registry.terminals.is_empty()
      || !registry.pending_names.is_empty()
    {
      return Err(invalid("workspace restoration requires an empty daemon"));
    }
    let mut restored = SessionRegistry::new(
      sessions,
      std::mem::take(&mut started.0),
      workspace.next_automatic_name,
    );
    // A shell can legitimately exit before it is published (for example, in
    // its startup file). A worker that already finished could not remove the
    // pane from the unpublished registry itself.
    let ended: Vec<_> = restored
      .terminals
      .values()
      .filter(|terminal| *lock(&terminal.lifecycle) != SessionLifecycle::Running)
      .map(|terminal| terminal.id.clone())
      .collect();
    for id in ended {
      restored.remove_terminal(&id);
    }
    let has_sessions = !restored.sessions.is_empty();
    for id in restored.sessions.keys() {
      restored.publish_view(id);
    }
    *registry = restored;
    if has_sessions {
      self.inner.ever_had_session.store(true, Ordering::Release);
      self.inner.changed.notify_one();
    }
    Ok(())
  }

  /// Retire the written prefix while preserving any evictions that arrived during disk I/O.
  pub(crate) fn acknowledge_workspace_history(&self, workspace: &SavedWorkspace) {
    let saved: Vec<_> = {
      let registry = lock(&self.inner.registry);
      workspace
        .history_updates()
        .into_iter()
        .filter_map(|update| {
          let terminal = registry.terminals.get(update.pane_id)?;
          Some((Arc::clone(terminal), update.generation, update.next_row))
        })
        .collect()
    };
    for (terminal, generation, next_row) in saved {
      lock(&terminal.state)
        .durable_history
        .acknowledge(generation, next_row);
    }
  }
}

/// Abort only replacement-shell children which already have an owning waiter.
#[derive(Default)]
struct RestoringTerminals(HashMap<String, Arc<Terminal>>);

impl Drop for RestoringTerminals {
  fn drop(&mut self) {
    for terminal in self.0.values() {
      let _stopped = terminal.kill();
    }
  }
}

impl WorkspaceSource {
  fn capture(session: &Session, registry: &SessionRegistry) -> Option<Self> {
    let mut layout = session.view.layout.clone();
    let mut terminals = Vec::new();
    for id in session.view.layout.terminal_ids() {
      if let Some(terminal) = registry.terminals.get(&id)
        && !terminal.workspace_closed.load(Ordering::Acquire)
        && *lock(&terminal.lifecycle) == SessionLifecycle::Running
      {
        terminals.push(Arc::clone(terminal));
      } else {
        layout = layout.remove_terminal(&id)?;
      }
    }
    let created_at_ms = lock(&terminals.first()?.owner).created_at_ms;
    let zoomed_terminal_id = session
      .view
      .zoomed_terminal_id
      .as_ref()
      .filter(|id| terminals.iter().any(|pane| &pane.id == *id))
      .cloned();
    Some(Self {
      session: SavedSession {
        id: session.id.clone(),
        name: session.name.clone(),
        created_at_ms,
        view_id: session.view.id.clone(),
        revision: session.view.revision,
        layout,
        canvas_size: session.view.canvas_size.clone(),
        zoomed_terminal_id,
        panes: Vec::new(),
      },
      terminals,
    })
  }
}

impl SavedWorkspace {
  /// Move legacy inline history into the transaction that publishes the new metadata.
  pub(crate) fn migrate_inline_history(&mut self) -> io::Result<bool> {
    self.validate()?;
    if self.version != INLINE_HISTORY_VERSION {
      return Ok(false);
    }
    for pane in self
      .sessions
      .iter_mut()
      .flat_map(|session| &mut session.panes)
    {
      pane.captured = Some(CapturedHistory {
        committed: Vec::new(),
        retained_prefix_omitted: false,
        window: HistoryWindow {
          generation: 0,
          next_row: 0,
          rows: std::mem::take(&mut pane.history),
          truncated: std::mem::take(&mut pane.history_truncated),
        },
      });
    }
    self.version = VERSION;
    Ok(true)
  }

  pub(crate) fn history_updates(&self) -> Vec<PaneUpdate<'_>> {
    self
      .sessions
      .iter()
      .flat_map(|session| {
        session.panes.iter().filter_map(|pane| {
          let captured = pane.captured.as_ref()?;
          Some(PaneUpdate {
            session_id: &session.id,
            pane_id: &pane.id,
            generation: captured.window.generation,
            next_row: captured.window.next_row,
            committed_rows: &captured.committed,
            retained_rows: &captured.window.rows,
            truncated: captured.window.truncated,
            retained_prefix_omitted: captured.retained_prefix_omitted,
          })
        })
      })
      .collect()
  }

  pub(crate) fn archive_session(&self, id: &str, archived_at_ms: u64) -> Option<Archive> {
    let session = self.sessions.iter().find(|session| session.id == id)?;
    Some(Archive {
      info: ArchiveInfo {
        session_id: session.id.clone(),
        name: session.name.clone(),
        archived_at_ms,
        layout: Some(session.layout.clone()),
        host_key: None,
        reason: None,
        expires_at_ms: None,
      },
      panes: session
        .panes
        .iter()
        .map(|pane| ArchivePane {
          terminal_id: pane.id.clone(),
          name: pane.name.clone(),
          size: Some(pane.size.clone()),
          cwd: pane.cwd.clone(),
          reason: None,
          rows: Vec::new(),
          history_gap: false,
        })
        .collect(),
    })
  }

  fn validate(&self) -> io::Result<()> {
    if !matches!(self.version, INLINE_HISTORY_VERSION | VERSION)
      || self.next_automatic_name == Some(0)
    {
      return Err(invalid("unsupported workspace format or name cursor"));
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut cells = 0_usize;
    let mut history_bytes = 0_usize;
    let mut pane_count = 0_usize;
    for session in &self.sessions {
      validate_id(&mut ids, &session.id)?;
      validate_id(&mut ids, &session.view_id)?;
      ctmux_core::validate_session_name(&session.name).map_err(invalid)?;
      if !names.insert(&session.name) {
        return Err(invalid("duplicate workspace session name"));
      }
      session.validate_layout()?;
      pane_count = pane_count.saturating_add(session.panes.len());
      for pane in &session.panes {
        validate_id(&mut ids, &pane.id)?;
        cells = cells.saturating_add(pane.validate_size()?);
        if self.version == VERSION && (!pane.history.is_empty() || pane.history_truncated) {
          return Err(invalid("workspace metadata contains inline history"));
        }
        history_bytes = history_bytes.saturating_add(pane.validate_history()?);
      }
      if pane_count > MAX_PANES || cells > MAX_WORKSPACE_CELLS || history_bytes > MAX_HISTORY_BYTES
      {
        return Err(invalid(
          "workspace exceeds its pane, cell, or history budget",
        ));
      }
    }
    Ok(())
  }
}

impl SavedSession {
  fn validate_layout(&self) -> io::Result<()> {
    if self.revision == u64::MAX || self.canvas_size.rows == 0 || self.canvas_size.columns == 0 {
      return Err(invalid("invalid workspace view revision or canvas size"));
    }
    super::topology::validate_layout(&self.layout, 0).map_err(io::Error::other)?;
    if !matches!(&self.layout, ViewLayout::Terminal { .. }) {
      self
        .layout
        .pane_geometry(&self.canvas_size)
        .map_err(invalid)?;
    }
    let mut ids: HashSet<_> = self.panes.iter().map(|pane| pane.id.as_str()).collect();
    if self.panes.is_empty()
      || self.zoomed_terminal_id.as_deref().is_some_and(|id| {
        !ids.contains(id) || self.layout.detached().iter().any(|member| member == id)
      })
      || self
        .layout
        .terminal_ids()
        .iter()
        .any(|id| !ids.remove(id.as_str()))
      || !ids.is_empty()
    {
      return Err(invalid("workspace view does not match its panes"));
    }
    Ok(())
  }

  fn owner(&self) -> TerminalOwner {
    TerminalOwner {
      created_at_ms: self.created_at_ms,
      session_id: self.id.clone(),
      view_id: self.view_id.clone(),
      name: self.name.clone(),
    }
  }

  fn into_session(self) -> Session {
    Session {
      closing: false,
      id: self.id,
      name: self.name,
      view: View {
        id: self.view_id,
        revision: self.revision,
        layout: self.layout,
        canvas_size: self.canvas_size,
        zoomed_terminal_id: self.zoomed_terminal_id,
        leases: ctmux_core::AttachmentLeaseRegistry::default(),
      },
    }
  }
}

impl SavedPane {
  fn capture(terminal: &Terminal, history_budget: usize) -> Self {
    let state = lock(&terminal.state);
    let cwd = state
      .shell_state
      .cwd
      .as_ref()
      .or(terminal.initial_working_directory.as_ref())
      .filter(|cwd| cwd.len() <= MAX_CWD_BYTES)
      .cloned();
    let (history, retained_prefix_omitted) = capture_history(&state, history_budget);
    Self {
      id: terminal.id.clone(),
      name: terminal.name.clone(),
      created_at_ms: terminal.created_at_ms,
      cwd,
      size: state.terminal_size.clone(),
      history: Vec::new(),
      history_truncated: false,
      managed_interrupted: terminal.managed,
      captured: Some(CapturedHistory {
        window: HistoryWindow {
          generation: state.durable_history.generation,
          next_row: state.durable_history.next_row,
          rows: history,
          truncated: state.durable_history.truncated,
        },
        committed: state.durable_history.pending.iter().cloned().collect(),
        retained_prefix_omitted,
      }),
    }
  }

  fn validate_size(&self) -> io::Result<usize> {
    ctmux_core::validate_session_name(&self.name).map_err(invalid)?;
    if self
      .cwd
      .as_ref()
      .is_some_and(|cwd| cwd.len() > MAX_CWD_BYTES)
    {
      return Err(invalid("workspace path exceeds its byte budget"));
    }
    let cells = usize::from(self.size.columns) * usize::from(self.size.rows);
    if cells == 0 || cells > MAX_PANE_CELLS {
      return Err(invalid("workspace pane exceeds its cell budget"));
    }
    Ok(cells)
  }

  fn validate_history(&self) -> io::Result<usize> {
    let mut total_bytes = 0_usize;
    for row in &self.history {
      total_bytes = total_bytes.saturating_add(durable_history::row_bytes(row));
      if total_bytes > MAX_PANE_HISTORY_BYTES {
        return Err(invalid("workspace pane exceeds its history budget"));
      }
      validate_history_row(row)?;
    }
    Ok(total_bytes)
  }

  fn prepare(
    &self,
    owner: &TerminalOwner,
    journal_capacity: usize,
    window: &HistoryWindow,
    #[cfg(windows)] wsl: bool,
  ) -> io::Result<(NewTerminal, TerminalState)> {
    let cwd = self.cwd.as_ref().filter(|cwd| {
      // Linux directories belong to the distribution, outside the Windows filesystem.
      #[cfg(windows)]
      if wsl && (cwd.starts_with('/') || cwd.as_str() == "~") {
        return true;
      }
      usable_directory(cwd)
    });
    let mut state = TerminalState::new(
      self.size.clone(),
      journal_capacity,
      super::TERMINAL_HISTORY_CAPACITY_BYTES,
    );
    state.history.truncated = window.truncated || window.next_row != 0;
    state.durable_history =
      DurableHistory::resume(window.generation, window.next_row, window.truncated);
    seed_history(
      &mut state,
      &window.rows,
      self.managed_interrupted,
      self.cwd.is_some() && cwd.is_none(),
    )?;
    state.shell_state.cwd = cwd.cloned();
    state.native_cwd = cwd.cloned();
    Ok((
      NewTerminal {
        id: self.id.clone(),
        name: self.name.clone(),
        initial_working_directory: cwd.cloned(),
        managed: false,
        owner: owner.clone(),
        created_at_ms: self.created_at_ms,
        process_observation_enabled: false,
      },
      state,
    ))
  }
}

fn capture_history(state: &TerminalState, budget: usize) -> (Vec<TerminalHistoryRow>, bool) {
  let mut recent = Vec::new();
  let mut used = 0_usize;
  let mut omitted_prefix = false;
  if state.history_clear_pending {
    return (recent, false);
  }
  let lines = state.terminal.primary_lines().rev().skip_while(|line| {
    line
      .cells()
      .iter()
      .all(|cell| cell.char() == ' ' && cell.pen().is_default())
  });
  for line in lines {
    let row = durable_history::capture_row(line);
    used = used.saturating_add(durable_history::row_bytes(&row));
    if used > budget || validate_history_row(&row).is_err() {
      omitted_prefix = true;
      break;
    }
    recent.push(row);
  }
  recent.reverse();
  if let Some(last) = recent.last_mut() {
    last.wrapped = false;
  }
  (recent, omitted_prefix)
}

fn seed_history(
  state: &mut TerminalState,
  history: &[TerminalHistoryRow],
  managed_interrupted: bool,
  cwd_missing: bool,
) -> io::Result<()> {
  for (index, row) in history.iter().enumerate() {
    feed_recovery_text(state, &ctmux_core::history::row_ansi(row)?);
    if !row.wrapped || index + 1 == history.len() {
      feed_recovery_text(state, "\r\n");
    }
  }
  if !history.is_empty() {
    // Put the saved rows above the live grid. The new child sees a normal PTY
    // and never receives the saved output or the daemon's recovery notice.
    for _ in 1..state.terminal_size.rows {
      feed_recovery_text(state, "\r\n");
    }
    feed_recovery_text(state, "\x1b[H");
  }
  feed_recovery_text(state, RECOVERED);
  feed_recovery_text(state, "\r\n");
  if managed_interrupted {
    feed_recovery_text(state, MANAGED_INTERRUPTED);
    feed_recovery_text(state, "\r\n");
  }
  if cwd_missing {
    feed_recovery_text(state, MISSING_CWD);
    feed_recovery_text(state, "\r\n");
  }
  refresh_checkpoint(state);
  Ok(())
}

fn feed_recovery_text(state: &mut TerminalState, text: &str) {
  state
    .durable_history
    .record_evictions(state.terminal.feed_str(text).scrollback);
}

#[allow(
  clippy::trivially_copy_pass_by_ref,
  reason = "Serde passes a shared field reference"
)]
fn is_false(value: &bool) -> bool {
  !value
}

fn usable_directory(cwd: &str) -> bool {
  let path = Path::new(cwd);
  if !path.is_absolute() || !path.is_dir() {
    return false;
  }
  #[cfg(unix)]
  if rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_err() {
    return false;
  }
  true
}

fn validate_id<'a>(ids: &mut HashSet<&'a str>, id: &'a str) -> io::Result<()> {
  if !Uuid::parse_str(id).is_ok_and(|uuid| {
    let mut buffer = Uuid::encode_buffer();
    uuid.hyphenated().encode_lower(&mut buffer) == id
  }) || !ids.insert(id)
  {
    return Err(invalid("invalid or duplicate workspace identity"));
  }
  Ok(())
}

fn invalid(message: impl Into<String>) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{TerminalHistoryStyleSpan, TerminalStyle};

  #[test]
  fn automatic_names_resume_after_workspace_restore() -> io::Result<()> {
    for (json, expected) in [
      (r#"{"version":1,"sessions":[]}"#, 1),
      (
        r#"{"version":2,"next_automatic_name":null,"sessions":[]}"#,
        1,
      ),
      (
        r#"{"version":2,"next_automatic_name":42,"sessions":[]}"#,
        42,
      ),
    ] {
      let manager = SessionManager::new(std::path::PathBuf::new(), 1, 1);
      manager.restore_workspace(serde_json::from_str(json)?, |_, _| Ok(None))?;
      let reservation = manager.reserve_name(None).unwrap();
      assert_eq!(reservation.name(), format!("session-{expected}"));
      drop(reservation);
      assert_eq!(
        manager.capture_workspace()?.next_automatic_name,
        Some(expected + 1)
      );
    }
    Ok(())
  }

  #[test]
  fn recovery_reopens_styled_scrollback_under_a_fresh_screen() -> io::Result<()> {
    let mut state = TerminalState::new(
      TerminalSize {
        columns: 80,
        rows: 4,
        ..TerminalSize::default()
      },
      1024,
      1024,
    );
    let old = TerminalHistoryRow {
      text: "prior output".into(),
      wrapped: false,
      styles: vec![TerminalHistoryStyleSpan {
        start: 0,
        length: 5,
        style: TerminalStyle {
          bold: true,
          ..TerminalStyle::default()
        },
      }],
    };
    seed_history(&mut state, std::slice::from_ref(&old), true, true)?;
    let (captured, truncated) = capture_history(&state, 10_000);
    assert!(!truncated);
    assert_eq!(captured.first(), Some(&old));
    assert!(captured.iter().any(|row| row.text == RECOVERED));
    assert!(captured.iter().any(|row| row.text == MANAGED_INTERRUPTED));
    assert!(captured.iter().any(|row| row.text == MISSING_CWD));
    assert_eq!(state.journal.next_sequence(), 0);
    assert_eq!(state.pending_input, [] as [u8; 0]);
    Ok(())
  }

  #[test]
  fn immutable_rows_have_distinct_positions_even_when_text_repeats() {
    let size = TerminalSize {
      columns: 8,
      rows: 2,
      ..TerminalSize::default()
    };
    let mut state = TerminalState::new(size, 1024, 1024);
    state.terminal = avt::Vt::builder().size(8, 2).scrollback_limit(2).build();
    state.append_output(b"same\r\nsame\r\nthird\r\nfourth\r\nfifth", 32);
    assert_eq!(state.durable_history.next_row, 1);
    assert_eq!(state.durable_history.pending[0].text, "same");
    state.append_output(b"\r\nsixth", 32);
    assert_eq!(state.durable_history.next_row, 2);
    assert_eq!(
      state.durable_history.pending[0],
      state.durable_history.pending[1]
    );
    state.durable_history.acknowledge(0, 1);
    assert_eq!(state.durable_history.pending.len(), 1);
    assert_eq!(state.durable_history.pending[0].text, "same");

    state.append_output(b"\x1b[?1049hprivate-ui", 32);
    let (rows, truncated) = capture_history(&state, 10_000);
    assert!(!truncated);
    assert_eq!(
      rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(),
      ["third", "fourth", "fifth", "sixth"]
    );
    let (suffix, omitted_prefix) = capture_history(&state, 80);
    assert!(omitted_prefix);
    assert_eq!(suffix, rows[3..]);
    assert!(!state.durable_history.truncated);
    state.append_output(b"\x1b[3J", 32);
    state.durable_history.acknowledge(0, 2);
    assert_eq!(state.durable_history.generation, 1);
    assert_eq!(state.durable_history.next_row, 0);
    assert!(state.durable_history.pending.is_empty());
    assert_eq!(
      capture_history(&state, 10_000).0,
      [] as [TerminalHistoryRow; 0]
    );
  }

  fn legacy_workspace() -> SavedWorkspace {
    let id = |id| Uuid::from_u128(id).to_string();
    let pane = SavedPane {
      id: id(3),
      name: "pane".into(),
      created_at_ms: 12,
      cwd: None,
      size: TerminalSize::default(),
      history: vec![],
      history_truncated: false,
      managed_interrupted: false,
      captured: None,
    };
    let session = SavedSession {
      id: id(1),
      name: "working".into(),
      created_at_ms: 11,
      view_id: id(2),
      revision: 4,
      layout: ViewLayout::Terminal {
        terminal_id: pane.id.clone(),
      },
      canvas_size: TerminalSize::default(),
      zoomed_terminal_id: None,
      panes: vec![pane],
    };
    SavedWorkspace {
      held: HashSet::new(),
      version: INLINE_HISTORY_VERSION,
      next_automatic_name: Some(1),
      sessions: vec![session],
    }
  }

  #[cfg(windows)]
  #[test]
  fn wsl_recovery_preserves_linux_directories_only_for_the_wsl_pipe() -> io::Result<()> {
    let native = SessionManager::new(ctmux_ipc::socket_path(), 1024, 1024);
    let wsl = SessionManager::new(ctmux_ipc::wsl_socket_path(), 1024, 1024);
    assert!(!native.inner.wsl && wsl.inner.wsl);

    let mut session = legacy_workspace().sessions.remove(0);
    let owner = session.owner();
    let window = HistoryWindow {
      generation: 0,
      next_row: 0,
      rows: vec![],
      truncated: false,
    };
    let pane = &mut session.panes[0];
    for directory in ["/home/user/project with spaces", "~"] {
      pane.cwd = Some(directory.into());
      let (creation, state) = pane.prepare(&owner, 1024, &window, wsl.inner.wsl)?;
      assert_eq!(creation.initial_working_directory, pane.cwd);
      assert_eq!(state.shell_state.cwd, pane.cwd);
      let (creation, _) = pane.prepare(&owner, 1024, &window, native.inner.wsl)?;
      assert_eq!(creation.initial_working_directory, None);
    }
    Ok(())
  }

  #[test]
  fn malformed_workspace_fields_fail_before_shell_launch() {
    let mut workspace = legacy_workspace();
    workspace.validate().unwrap();
    workspace.sessions[0].panes[0]
      .history
      .push(TerminalHistoryRow {
        text: "\x1b[2J".into(),
        wrapped: false,
        styles: vec![],
      });
    assert!(workspace.validate().is_err());
    workspace.sessions[0].panes[0].history.clear();
    workspace.sessions[0].view_id = workspace.sessions[0].id.clone();
    assert!(workspace.validate().is_err());
  }

  #[test]
  fn migration_retains_inline_rows_for_the_transaction_only() -> io::Result<()> {
    let mut old = legacy_workspace();
    let row = TerminalHistoryRow {
      text: "old inline history".into(),
      wrapped: false,
      styles: Vec::new(),
    };
    old.sessions[0].panes[0].history.push(row.clone());
    old.sessions[0].panes[0].history_truncated = true;
    let bytes = serde_json::to_vec(&old)?;
    let mut migrated: SavedWorkspace = serde_json::from_slice(&bytes)?;
    assert!(migrated.migrate_inline_history()?);
    let updates = migrated.history_updates();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].retained_rows, [row]);
    assert!(updates[0].truncated);
    assert!(!updates[0].retained_prefix_omitted);
    let meta_only: SavedWorkspace = serde_json::from_slice(&serde_json::to_vec(&migrated)?)?;
    assert_eq!(meta_only.version, VERSION);
    assert_eq!(
      meta_only.sessions[0].panes[0].history,
      [] as [TerminalHistoryRow; 0]
    );
    assert!(meta_only.history_updates().is_empty());
    meta_only.validate()
  }
}
