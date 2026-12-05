//! Portable workspace data for a new daemon with new shells and PTYs.

use super::{
  LayoutExt, NewTerminal, Session, SessionLifecycle, SessionManager, SessionRegistry, Terminal,
  TerminalOwner, TerminalState, View, lock, refresh_checkpoint,
};
use ctmux_proto::{TerminalHistoryRow, TerminalSize, ViewLayout, validate_history_row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use uuid::Uuid;

const VERSION: u32 = 1;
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
  history: Vec<TerminalHistoryRow>,
  #[serde(default)]
  history_truncated: bool,
  #[serde(default)]
  managed_interrupted: bool,
}

struct WorkspaceSource {
  session: SavedSession,
  terminals: Vec<Arc<Terminal>>,
}

impl SessionManager {
  pub(crate) fn capture_workspace(&self) -> io::Result<SavedWorkspace> {
    let (next_automatic_name, mut sources) = {
      let registry = lock(&self.inner.registry);
      let sources = registry
        .sessions
        .values()
        .filter(|session| !session.closing)
        .filter_map(|session| WorkspaceSource::capture(session, &registry))
        .collect::<Vec<_>>();
      (registry.next_automatic_name, sources)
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
      version: VERSION,
      next_automatic_name,
      sessions,
    };
    workspace.validate()?;
    Ok(workspace)
  }

  /// Install into a fresh, unpublished session manager. Ordinary launch and
  /// worker startup keep the independent PTY children and reporters usable.
  pub(crate) fn restore_workspace(&self, workspace: SavedWorkspace) -> io::Result<()> {
    workspace.validate()?;
    let mut started = RestoringTerminals::default();
    let mut sessions = HashMap::new();
    for session in workspace.sessions {
      let owner = session.owner();
      for pane in &session.panes {
        let (creation, state) = pane.prepare(&owner, self.inner.journal_capacity_bytes)?;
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
    let mut restored = SessionRegistry {
      sessions,
      terminals: std::mem::take(&mut started.0),
      pending_names: HashSet::new(),
      next_automatic_name: workspace.next_automatic_name,
    };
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
  fn validate(&self) -> io::Result<()> {
    if self.version != VERSION || self.next_automatic_name == Some(0) {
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
    if matches!(&self.layout, ViewLayout::Split { .. }) {
      self
        .layout
        .pane_geometry(&self.canvas_size)
        .map_err(invalid)?;
    }
    let mut ids: HashSet<_> = self.panes.iter().map(|pane| pane.id.as_str()).collect();
    if self.panes.is_empty()
      || self
        .zoomed_terminal_id
        .as_deref()
        .is_some_and(|id| !ids.contains(id))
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
    let (history, history_truncated) = capture_history(&state, history_budget);
    Self {
      id: terminal.id.clone(),
      name: terminal.name.clone(),
      created_at_ms: terminal.created_at_ms,
      cwd,
      size: state.terminal_size.clone(),
      history,
      history_truncated,
      managed_interrupted: terminal.managed,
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
      total_bytes = total_bytes.saturating_add(history_row_bytes(row));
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
  ) -> io::Result<(NewTerminal, TerminalState)> {
    let cwd = self.cwd.as_ref().filter(|cwd| usable_directory(cwd));
    let mut state = TerminalState::new(
      self.size.clone(),
      journal_capacity,
      super::TERMINAL_HISTORY_CAPACITY_BYTES,
    );
    state.history.truncated = self.history_truncated;
    seed_history(
      &mut state,
      &self.history,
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
  let mut truncated = state.history.truncated;
  if state.history_alternate_screen {
    for row in state.primary_history_rows.iter().rev() {
      let row = row.clone();
      if !retain_row(&mut recent, &mut used, budget, row) {
        truncated = true;
        break;
      }
    }
  } else {
    let mut lines: Vec<_> = state.terminal.lines().collect();
    while lines.last().is_some_and(|line| {
      line
        .cells()
        .iter()
        .all(|cell| cell.char() == ' ' && cell.pen().is_default())
    }) {
      lines.pop();
    }
    for line in lines.into_iter().rev() {
      let mut unwrapper = avt::util::TextUnwrapper::new();
      let row = ctmux_core::history::capture_row(line, unwrapper.push(line).is_none());
      if !retain_row(&mut recent, &mut used, budget, row) {
        truncated = true;
        break;
      }
    }
  }
  recent.reverse();
  if let Some(last) = recent.last_mut() {
    last.wrapped = false;
  }
  (recent, truncated)
}

fn retain_row(
  recent: &mut Vec<TerminalHistoryRow>,
  used: &mut usize,
  budget: usize,
  mut row: TerminalHistoryRow,
) -> bool {
  if !row.wrapped {
    let styled_end = row.styles.last().map_or(0, |span| span.start + span.length) as usize;
    let trimmed = row.text.trim_end_matches(' ').len();
    if styled_end <= row.text[..trimmed].chars().count() {
      row.text.truncate(trimmed);
    }
  }
  *used = used.saturating_add(history_row_bytes(&row));
  if *used > budget || validate_history_row(&row).is_err() {
    return false;
  }
  recent.push(row);
  true
}

fn history_row_bytes(row: &TerminalHistoryRow) -> usize {
  // A conservative bound for the JSON quoting and typed style representation,
  // without encoding every row just to discard old rows above the budget.
  row.text.len().saturating_mul(2) + row.styles.len().saturating_mul(256) + 64
}

fn seed_history(
  state: &mut TerminalState,
  history: &[TerminalHistoryRow],
  managed_interrupted: bool,
  cwd_missing: bool,
) -> io::Result<()> {
  for (index, row) in history.iter().enumerate() {
    drop(
      state
        .terminal
        .feed_str(&ctmux_core::history::row_ansi(row)?),
    );
    if !row.wrapped || index + 1 == history.len() {
      drop(state.terminal.feed_str("\r\n"));
    }
  }
  if !history.is_empty() {
    // Put the saved rows above the live grid. The new child sees a normal PTY
    // and never receives the saved output or the daemon's recovery notice.
    for _ in 1..state.terminal_size.rows {
      drop(state.terminal.feed_str("\r\n"));
    }
    drop(state.terminal.feed_str("\x1b[H"));
  }
  drop(state.terminal.feed_str(RECOVERED));
  drop(state.terminal.feed_str("\r\n"));
  if managed_interrupted {
    drop(state.terminal.feed_str(MANAGED_INTERRUPTED));
    drop(state.terminal.feed_str("\r\n"));
  }
  if cwd_missing {
    drop(state.terminal.feed_str(MISSING_CWD));
    drop(state.terminal.feed_str("\r\n"));
  }
  refresh_checkpoint(state);
  Ok(())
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
  fn malformed_workspace_fields_fail_before_shell_launch() {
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
    let mut workspace = SavedWorkspace {
      version: VERSION,
      next_automatic_name: Some(1),
      sessions: vec![session],
    };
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
}
