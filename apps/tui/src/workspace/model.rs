//! The overview observes membership and OSC reports without attaching a pane.
use ctmux_proto::{
  ForegroundProcess, ProgramState, ProgramStatus, ProgramStatusRecord, PromptPhase, ShellState,
  SubscriptionEvent as Event,
};
use std::{collections::BTreeMap, sync::Arc};
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Activity {
  #[default]
  Unknown,
  Idle,
  Done,
  Working,
  Error,
  Blocked,
}

impl Activity {
  pub fn attention(self) -> bool {
    matches!(self, Self::Blocked | Self::Error)
  }

  pub fn marker(self) -> char {
    match self {
      Self::Blocked => '◆',
      Self::Error => '!',
      Self::Working => '●',
      Self::Done => '✓',
      Self::Idle => '○',
      Self::Unknown => '·',
    }
  }
}

impl From<ProgramState> for Activity {
  fn from(state: ProgramState) -> Self {
    match state {
      ProgramState::Blocked => Self::Blocked,
      ProgramState::Working => Self::Working,
      ProgramState::Error => Self::Error,
      ProgramState::Done => Self::Done,
      ProgramState::Idle => Self::Idle,
    }
  }
}

/// Keep only display fields. Never retain an editable line, OSC message or
/// command arguments from a process inspection.
#[derive(Default)]
pub(super) struct Details {
  pub cwd: String,
  activity: Activity,
  label: String,
}

impl Details {
  pub fn from_shell(shell: &ShellState) -> Self {
    let (activity, label) = match shell.prompt_phase {
      PromptPhase::AtPrompt => (Activity::Idle, "idle"),
      PromptPhase::Editing => (Activity::Idle, "editing"),
      PromptPhase::Running | PromptPhase::Unknown => {
        let child = shell
          .process
          .as_ref()
          .and_then(|process| match &process.foreground {
            ForegroundProcess::Child { name, .. } => Some(name.as_deref().unwrap_or("running")),
            _ => None,
          });
        if shell.prompt_phase == PromptPhase::Running || child.is_some() {
          (Activity::Working, child.unwrap_or("running"))
        } else {
          (
            Activity::Unknown,
            shell
              .process
              .as_ref()
              .and_then(|process| process.name.as_deref())
              .unwrap_or_default(),
          )
        }
      }
    };
    Self {
      cwd: shell.displayed_cwd().unwrap_or_default().into(),
      activity,
      label: label.into(),
    }
  }
}

fn report_activity(status: &ProgramStatus, record: &ProgramStatusRecord) -> (Activity, String) {
  let label = match status.app_for(record).or(record.id.as_deref()) {
    Some(app) => format!("{app} {}", record.label()),
    None => record.label(),
  };
  (record.state.into(), label)
}

/// Use the same activity labels in an attached pane list as in the workspace.
pub(crate) fn pane_details(shell: &ShellState) -> (String, char, String) {
  if let Some(status) = shell.program_status.as_ref()
    && let Some(record) = status.primary()
  {
    let (activity, label) = report_activity(status, record);
    return (
      shell.displayed_cwd().unwrap_or_default().into(),
      activity.marker(),
      label,
    );
  }
  let details = Details::from_shell(shell);
  (details.cwd, details.activity.marker(), details.label)
}

#[derive(Default)]
pub(super) struct Session {
  pub name: String,
  pub panes: BTreeMap<String, Arc<ProgramStatus>>,
  pub details: Details,
  pub checked: Option<Instant>,
  pub last_focus: Option<String>,
}

impl Session {
  fn report(&self) -> Option<(&str, &ProgramStatus, &ProgramStatusRecord)> {
    self
      .panes
      .iter()
      .filter_map(|(id, status)| {
        let record = status.primary()?;
        Some((id.as_str(), status.as_ref(), record))
      })
      .max_by_key(|(_, _, record)| Activity::from(record.state))
  }

  pub fn preferred_pane(&self) -> Option<&str> {
    self
      .report()
      .filter(|(_, _, record)| Activity::from(record.state).attention())
      .map(|(id, _, _)| id)
      .or(self.last_focus.as_deref())
  }

  pub fn activity(&self) -> (Activity, String) {
    if let Some((_, status, record)) = self.report() {
      report_activity(status, record)
    } else {
      (self.details.activity, self.details.label.clone())
    }
  }
}

#[derive(Default)]
pub(super) struct Inventory {
  pub sessions: BTreeMap<String, Session>,
}

impl Inventory {
  pub fn insert(&mut self, id: &str, name: &str, terminal: &str, status: Arc<ProgramStatus>) {
    let session = self.sessions.entry(id.into()).or_default();
    name.clone_into(&mut session.name);
    session.panes.insert(terminal.into(), status);
  }

  fn remove(&mut self, terminal: &str) -> Option<Arc<ProgramStatus>> {
    let (id, session) = self
      .sessions
      .iter_mut()
      .find(|(_, session)| session.panes.contains_key(terminal))?;
    let status = session.panes.remove(terminal);
    if session.panes.is_empty() {
      let id = id.clone();
      self.sessions.remove(&id);
    } else {
      session.checked = None;
    }
    status
  }

  fn status_mut(&mut self, terminal: &str) -> Option<&mut ProgramStatus> {
    self
      .sessions
      .values_mut()
      .find_map(|session| session.panes.get_mut(terminal))
      .map(Arc::make_mut)
  }

  pub fn apply(&mut self, event: &Event) {
    match event {
      Event::TerminalSnapshot {
        session_id,
        session_name,
        terminal_id,
        program_status,
        ..
      } => {
        self.insert(
          session_id,
          session_name,
          terminal_id,
          program_status.clone().unwrap_or_default(),
        );
      }
      Event::TerminalMoved {
        session_id,
        session_name,
        terminal_id,
      } => {
        let status = self.remove(terminal_id).unwrap_or_default();
        self.insert(session_id, session_name, terminal_id, status);
      }
      Event::SessionRenamed {
        session_id,
        session_name,
      } => {
        if let Some(session) = self.sessions.get_mut(session_id) {
          session.name.clone_from(session_name);
        }
      }
      Event::TerminalRemoved { terminal_id, .. } => {
        self.remove(terminal_id);
      }
      Event::ProgramStatusChanged {
        terminal_id,
        record,
        completion_count,
      } => {
        if let Some(status) = self.status_mut(terminal_id) {
          status.records.retain(|previous| previous.id != record.id);
          if status.records.len() == ProgramStatus::MAX_RECORDS {
            status.records.remove(0);
          }
          status.records.push(record.clone());
          status.completion_count = *completion_count;
        }
      }
      Event::ProgramStatusRemoved {
        terminal_id, ids, ..
      } => {
        if let Some(status) = self.status_mut(terminal_id) {
          status.records.retain(|record| !ids.contains(&record.id));
        }
      }
      Event::SnapshotBegin | Event::Gap => self.sessions.clear(),
      Event::SnapshotEnd
      | Event::ScopeEnded
      | Event::ViewChanged { .. }
      | Event::PresenceChanged { .. } => {}
    }
  }
}
