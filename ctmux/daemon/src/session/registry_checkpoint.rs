//! Registry metadata for a single quiesced daemon cut.
//!
//! Terminal runtime state, PTY descriptors, and attachment records are restored
//! by their respective owners before this registry is made visible.

use super::{
  LayoutExt, MAX_MANAGED_RUNS, ManagedRun, NewTerminal, Session, SessionLifecycle, SessionManager,
  SessionRegistry, Terminal, TerminalOwner, View, lock, topology::validate_layout,
};
use ctmux_core::{AttachmentLeaseRegistry, validate_session_name};
use ctmux_proto::{LeaseKind, SplitAxis, TerminalSize, ViewLayout};
use serde::{Deserialize, Serialize};
use std::{
  collections::{HashMap, HashSet},
  path::PathBuf,
  sync::Arc,
};
use thiserror::Error;
use uuid::Uuid;

const VERSION: u32 = 1;

#[derive(Debug, Error)]
pub(super) enum RegistryCheckpointError {
  #[error("unsupported session registry checkpoint version {0}")]
  Version(u32),
  #[error("session registry is busy: {0}")]
  Busy(&'static str),
  #[error("invalid session registry checkpoint: {0}")]
  Invalid(&'static str),
}

use RegistryCheckpointError::{Busy, Invalid};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RegistryCheckpoint {
  version: u32,
  instance_id: String,
  journal_capacity_bytes: usize,
  checkpoint_interval_bytes: usize,
  ever_had_session: bool,
  next_automatic_name: Option<u64>,
  terminals: Vec<SavedTerminal>,
  sessions: Vec<SavedSession>,
  managed: Vec<SavedManagedRun>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTerminal {
  id: String,
  session_id: String,
  name: String,
  initial_working_directory: Option<String>,
  created_at_ms: u64,
  managed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSession {
  id: String,
  name: String,
  created_at_ms: u64,
  closing: bool,
  view: SavedView,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedView {
  id: String,
  revision: u64,
  layout: SavedLayout,
  canvas_size: TerminalSize,
  zoomed_terminal_id: Option<String>,
  layout_lease_owner: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SavedLayout {
  Layers {
    tiled: Option<Box<SavedLayout>>,
    floating: Vec<ctmux_proto::FloatingPane>,
    detached: Vec<String>,
  },
  Terminal {
    terminal_id: String,
  },
  Split {
    axis: SplitAxis,
    children: Vec<SavedLayout>,
    weights: Vec<u32>,
  },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedManagedRun {
  task_id: Uuid,
  run_id: Uuid,
  state: SavedManagedState,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SavedManagedState {
  Running {
    terminal_id: String,
  },
  Ended {
    session_id: String,
    exit_code: Option<u32>,
  },
  Retired,
}

impl RegistryCheckpoint {
  /// The caller must close and drain command admission and park the terminal
  /// workers. Refuse a contended registry instead of waiting while the caller
  /// holds publication gates that a resize may still need to release it.
  pub(super) fn capture(manager: &SessionManager) -> Result<Self, RegistryCheckpointError> {
    let run_table = manager
      .inner
      .managed
      .try_lock()
      .map_err(|_| Busy("managed runs are unavailable"))?;
    let registry = manager
      .inner
      .registry
      .try_lock()
      .map_err(|_| Busy("session topology is unavailable"))?;
    if !registry.held.is_empty() {
      return Err(Busy("a pane is pending undo"));
    }
    if !registry.pending_names.is_empty() {
      return Err(Busy("a session name is reserved"));
    }
    let mut terminals = registry
      .terminals
      .values()
      .map(|terminal| SavedTerminal::capture(terminal))
      .collect::<Result<Vec<_>, _>>()?;
    terminals.sort_unstable_by(|left, right| left.id.cmp(&right.id));
    let mut sessions = registry
      .sessions
      .values()
      .map(|session| SavedSession::capture(session, &registry))
      .collect::<Result<Vec<_>, _>>()?;
    sessions.sort_unstable_by(|left, right| left.id.cmp(&right.id));
    let mut runs = run_table
      .iter()
      .map(|(&(task_id, run_id), run)| SavedManagedRun {
        task_id,
        run_id,
        state: SavedManagedState::capture(run),
      })
      .collect::<Vec<_>>();
    runs.sort_unstable_by_key(|run| (run.task_id, run.run_id));
    let checkpoint = Self {
      version: VERSION,
      instance_id: manager.inner.instance_id.clone(),
      journal_capacity_bytes: manager.inner.journal_capacity_bytes,
      checkpoint_interval_bytes: manager.inner.checkpoint_interval_bytes,
      ever_had_session: manager.ever_had_session(),
      next_automatic_name: Some(registry.next_automatic_name),
      terminals,
      sessions,
      managed: runs,
    };
    checkpoint.validate()?;
    Ok(checkpoint)
  }

  pub(super) fn validate(&self) -> Result<(), RegistryCheckpointError> {
    if self.version != VERSION {
      return Err(RegistryCheckpointError::Version(self.version));
    }
    if self.checkpoint_interval_bytes == 0 || self.next_automatic_name == Some(0) {
      return Err(Invalid("invalid manager configuration or name cursor"));
    }
    if !self.ever_had_session
      && (!self.terminals.is_empty()
        || self
          .managed
          .iter()
          .any(|run| !matches!(run.state, SavedManagedState::Retired)))
    {
      return Err(Invalid("missing session startup history"));
    }

    let mut ids = HashSet::new();
    insert_id(&mut ids, &self.instance_id)?;
    let terminals = self.validate_topology(&mut ids)?;
    self.validate_managed(&terminals, &mut ids)
  }

  fn validate_topology<'a>(
    &'a self,
    ids: &mut HashSet<&'a str>,
  ) -> Result<HashMap<&'a str, &'a SavedTerminal>, RegistryCheckpointError> {
    let mut terminals = HashMap::with_capacity(self.terminals.len());
    for terminal in &self.terminals {
      insert_id(ids, &terminal.id)?;
      validate_session_name(&terminal.name).map_err(Invalid)?;
      terminals.insert(terminal.id.as_str(), terminal);
    }
    let mut names = HashSet::new();
    let mut placed = HashSet::new();
    for session in &self.sessions {
      insert_id(ids, &session.id)?;
      insert_id(ids, &session.view.id)?;
      validate_session_name(&session.name).map_err(Invalid)?;
      if !names.insert(&session.name) {
        return Err(Invalid("duplicate session name"));
      }
      let layout = session.view.layout.restore();
      validate_layout(&layout, 0).map_err(|_| Invalid("invalid view layout"))?;
      let leaves = layout.terminal_ids();
      if !matches!(layout, ViewLayout::Terminal { .. }) {
        layout
          .pane_geometry(&session.view.canvas_size)
          .map_err(|_| Invalid("invalid split geometry"))?;
      }
      if session.view.revision == u64::MAX
        || session
          .view
          .zoomed_terminal_id
          .as_ref()
          .is_some_and(|id| !leaves.contains(id) || layout.detached().contains(id))
        || session
          .view
          .layout_lease_owner
          .as_deref()
          .is_some_and(|id| !valid_id(id))
      {
        return Err(Invalid("invalid view revision, zoom, or lease owner"));
      }
      for id in &leaves {
        let terminal = terminals.get(id.as_str()).ok_or(Invalid("unknown pane"))?;
        if terminal.session_id != session.id || !placed.insert(terminal.id.as_str()) {
          return Err(Invalid("duplicate pane or mismatched owner"));
        }
        if terminal.managed && !matches!(layout, ViewLayout::Terminal { .. }) {
          return Err(Invalid("managed terminal has multiple panes"));
        }
      }
    }
    if placed.len() != terminals.len() {
      return Err(Invalid("terminal is missing from its view"));
    }
    Ok(terminals)
  }

  fn validate_managed<'a>(
    &'a self,
    terminals: &HashMap<&str, &SavedTerminal>,
    ids: &mut HashSet<&'a str>,
  ) -> Result<(), RegistryCheckpointError> {
    if self.managed.len() > MAX_MANAGED_RUNS {
      return Err(Invalid("too many managed runs"));
    }
    let mut keys = HashSet::with_capacity(self.managed.len());
    let mut running = HashSet::new();
    for run in &self.managed {
      if !keys.insert((run.task_id, run.run_id)) {
        return Err(Invalid("duplicate managed run"));
      }
      match &run.state {
        SavedManagedState::Running { terminal_id } => {
          if !running.insert(terminal_id.as_str())
            || !terminals
              .get(terminal_id.as_str())
              .is_some_and(|terminal| terminal.managed)
          {
            return Err(Invalid("invalid running managed terminal"));
          }
        }
        SavedManagedState::Ended { session_id, .. } => insert_id(ids, session_id)?,
        SavedManagedState::Retired => {}
      }
    }
    if terminals
      .values()
      .any(|terminal| terminal.managed && !running.contains(terminal.id.as_str()))
    {
      return Err(Invalid("terminal is missing its managed run"));
    }
    Ok(())
  }

  /// Test the saved layout owner against the complete attachment set, including
  /// attachments whose reconnect deadlines may pass before installation.
  pub(super) fn validate_layout_lease_owners<'a>(
    &self,
    terminal_for_attachment: impl Fn(&str) -> Option<&'a str>,
  ) -> Result<(), RegistryCheckpointError> {
    for session in &self.sessions {
      if let Some(owner) = &session.view.layout_lease_owner
        && terminal_for_attachment(owner).and_then(|id| self.terminal_view_id(id))
          != Some(session.view.id.as_str())
      {
        return Err(Invalid("layout lease owner is outside its view"));
      }
    }
    Ok(())
  }

  pub(super) fn terminal_ids(&self) -> impl ExactSizeIterator<Item = &str> {
    self.terminals.iter().map(|terminal| terminal.id.as_str())
  }

  #[cfg(test)]
  pub(super) fn view_ids(&self) -> impl ExactSizeIterator<Item = &str> {
    self.sessions.iter().map(|session| session.view.id.as_str())
  }

  pub(super) fn terminal_view_id(&self, terminal_id: &str) -> Option<&str> {
    let terminal = self
      .terminals
      .iter()
      .find(|entry| entry.id == terminal_id)?;
    self
      .sessions
      .iter()
      .find(|session| session.id == terminal.session_id)
      .map(|session| session.view.id.as_str())
  }

  pub(super) fn terminal_creation(
    &self,
    terminal_id: &str,
    process_observation_enabled: bool,
  ) -> Result<NewTerminal, RegistryCheckpointError> {
    let terminal = self
      .terminals
      .iter()
      .find(|terminal| terminal.id == terminal_id)
      .ok_or(Invalid("unknown terminal"))?;
    let session = self
      .sessions
      .iter()
      .find(|session| session.id == terminal.session_id)
      .ok_or(Invalid("unknown terminal owner"))?;
    Ok(NewTerminal {
      id: terminal.id.clone(),
      name: terminal.name.clone(),
      initial_working_directory: terminal.initial_working_directory.clone(),
      managed: terminal.managed,
      owner: session.owner(),
      created_at_ms: terminal.created_at_ms,
      process_observation_enabled,
    })
  }

  pub(super) fn journal_capacity_bytes(&self) -> usize {
    self.journal_capacity_bytes.max(1)
  }

  pub(super) fn new_manager(
    &self,
    runtime_directory: PathBuf,
  ) -> Result<SessionManager, RegistryCheckpointError> {
    self.validate()?;
    Ok(SessionManager::with_instance(
      runtime_directory,
      self.journal_capacity_bytes,
      self.checkpoint_interval_bytes,
      self.instance_id.clone(),
      self.ever_had_session,
    ))
  }

  /// Install before starting the inherited terminal workers or accepting commands.
  pub(super) fn install(
    self,
    manager: &SessionManager,
    terminals: HashMap<String, Arc<Terminal>>,
    expired_attachment_ids: &HashSet<String>,
  ) -> Result<(), RegistryCheckpointError> {
    self.validate()?;
    if self.instance_id != manager.inner.instance_id
      || self.journal_capacity_bytes != manager.inner.journal_capacity_bytes
      || self.checkpoint_interval_bytes != manager.inner.checkpoint_interval_bytes
      || self.ever_had_session != manager.ever_had_session()
      || terminals.len() != self.terminals.len()
    {
      return Err(Invalid("prepared manager or terminal set does not match"));
    }
    let owners = self
      .sessions
      .iter()
      .map(|session| (session.id.as_str(), session.owner()))
      .collect::<HashMap<_, _>>();
    for saved in &self.terminals {
      let terminal = terminals
        .get(&saved.id)
        .ok_or(Invalid("missing prepared terminal"))?;
      saved.check_prepared(terminal, &owners[saved.session_id.as_str()], manager)?;
    }
    let sessions = self
      .sessions
      .into_iter()
      .map(|session| {
        let id = session.id.clone();
        Ok((id, session.restore(&terminals, expired_attachment_ids)?))
      })
      .collect::<Result<HashMap<_, _>, RegistryCheckpointError>>()?;
    let restored_managed = self
      .managed
      .into_iter()
      .map(|run| ((run.task_id, run.run_id), run.state.restore(&terminals)))
      .collect();

    let mut run_table = lock(&manager.inner.managed);
    let mut registry = lock(&manager.inner.registry);
    if !run_table.is_empty()
      || !registry.sessions.is_empty()
      || !registry.terminals.is_empty()
      || !registry.pending_names.is_empty()
    {
      return Err(Busy("restoration requires an empty manager"));
    }
    *run_table = restored_managed;
    *registry = SessionRegistry::new(sessions, terminals, self.next_automatic_name);
    for id in registry.sessions.keys() {
      registry.publish_view(id);
    }
    Ok(())
  }
}

impl SavedTerminal {
  fn capture(terminal: &Terminal) -> Result<Self, RegistryCheckpointError> {
    if *lock(&terminal.lifecycle) != SessionLifecycle::Running {
      return Err(Busy("a terminal is finishing"));
    }
    Ok(Self {
      id: terminal.id.clone(),
      session_id: lock(&terminal.owner).session_id.clone(),
      name: terminal.name.clone(),
      initial_working_directory: terminal.initial_working_directory.clone(),
      created_at_ms: terminal.created_at_ms,
      managed: terminal.managed,
    })
  }

  fn check_prepared(
    &self,
    terminal: &Terminal,
    owner: &TerminalOwner,
    manager: &SessionManager,
  ) -> Result<(), RegistryCheckpointError> {
    if self.id != terminal.id
      || self.name != terminal.name
      || self.initial_working_directory != terminal.initial_working_directory
      || self.created_at_ms != terminal.created_at_ms
      || self.managed != terminal.managed
      || *lock(&terminal.lifecycle) != SessionLifecycle::Running
      || !owners_match(owner, &lock(&terminal.owner))
      || !terminal.manager.ptr_eq(&Arc::downgrade(&manager.inner))
    {
      return Err(Invalid("prepared terminal metadata does not match"));
    }
    Ok(())
  }
}

impl SavedSession {
  fn capture(
    session: &Session,
    registry: &SessionRegistry,
  ) -> Result<Self, RegistryCheckpointError> {
    let terminal_ids = session.view.layout.terminal_ids();
    let terminal = terminal_ids
      .first()
      .and_then(|id| registry.terminals.get(id))
      .ok_or(Invalid("view has no terminal"))?;
    let saved = Self {
      id: session.id.clone(),
      name: session.name.clone(),
      created_at_ms: lock(&terminal.owner).created_at_ms,
      closing: session.closing,
      view: SavedView {
        id: session.view.id.clone(),
        revision: session.view.revision,
        layout: SavedLayout::capture(&session.view.layout),
        canvas_size: session.view.canvas_size.clone(),
        zoomed_terminal_id: session.view.zoomed_terminal_id.clone(),
        layout_lease_owner: session
          .view
          .leases
          .lease_owner(LeaseKind::Layout)
          .map(str::to_owned),
      },
    };
    let owner = saved.owner();
    for id in &terminal_ids {
      let terminal = registry.terminals.get(id).ok_or(Invalid("unknown pane"))?;
      if !owners_match(&owner, &lock(&terminal.owner)) {
        return Err(Invalid("pane owner differs from its view"));
      }
    }
    validate_layout_owner(
      &terminal_ids,
      &registry.terminals,
      saved.view.layout_lease_owner.as_deref(),
    )?;
    Ok(saved)
  }

  fn owner(&self) -> TerminalOwner {
    TerminalOwner {
      session_id: self.id.clone(),
      name: self.name.clone(),
      created_at_ms: self.created_at_ms,
      view_id: self.view.id.clone(),
    }
  }

  fn restore(
    self,
    terminals: &HashMap<String, Arc<Terminal>>,
    expired_attachment_ids: &HashSet<String>,
  ) -> Result<Session, RegistryCheckpointError> {
    let layout = self.view.layout.restore();
    let mut leases = AttachmentLeaseRegistry::default();
    if let Some(owner) = self
      .view
      .layout_lease_owner
      .filter(|id| !expired_attachment_ids.contains(id))
    {
      validate_layout_owner(&layout.terminal_ids(), terminals, Some(&owner))?;
      let _status = leases.acquire(&owner, LeaseKind::Layout);
    }
    Ok(Session {
      id: self.id,
      name: self.name,
      closing: self.closing,
      view: View {
        id: self.view.id,
        revision: self.view.revision,
        layout,
        canvas_size: self.view.canvas_size,
        zoomed_terminal_id: self.view.zoomed_terminal_id,
        leases,
      },
    })
  }
}

impl SavedLayout {
  fn capture(layout: &ViewLayout) -> Self {
    match layout {
      ViewLayout::Layers {
        tiled,
        floating,
        detached,
      } => Self::Layers {
        tiled: tiled.as_deref().map(|grid| Box::new(Self::capture(grid))),
        floating: floating.clone(),
        detached: detached.clone(),
      },
      ViewLayout::Terminal { terminal_id } => Self::Terminal {
        terminal_id: terminal_id.clone(),
      },
      ViewLayout::Split {
        axis,
        children,
        weights,
      } => Self::Split {
        axis: *axis,
        children: children.iter().map(Self::capture).collect(),
        weights: weights.clone(),
      },
    }
  }

  fn restore(&self) -> ViewLayout {
    match self {
      Self::Layers {
        tiled,
        floating,
        detached,
      } => ViewLayout::Layers {
        tiled: tiled.as_ref().map(|grid| Box::new(grid.restore())),
        floating: floating.clone(),
        detached: detached.clone(),
      },
      Self::Terminal { terminal_id } => ViewLayout::Terminal {
        terminal_id: terminal_id.clone(),
      },
      Self::Split {
        axis,
        children,
        weights,
      } => ViewLayout::Split {
        axis: *axis,
        children: children.iter().map(Self::restore).collect(),
        weights: weights.clone(),
      },
    }
  }
}

impl SavedManagedState {
  fn capture(run: &ManagedRun) -> Self {
    match run {
      ManagedRun::Terminal(terminal) => match *lock(&terminal.lifecycle) {
        SessionLifecycle::Running => Self::Running {
          terminal_id: terminal.id.clone(),
        },
        SessionLifecycle::Ended { exit_code } => Self::Ended {
          session_id: lock(&terminal.owner).session_id.clone(),
          exit_code,
        },
      },
      ManagedRun::Ended {
        session_id,
        exit_code,
      } => Self::Ended {
        session_id: session_id.clone(),
        exit_code: *exit_code,
      },
      ManagedRun::Retired => Self::Retired,
    }
  }

  fn restore(self, terminals: &HashMap<String, Arc<Terminal>>) -> ManagedRun {
    match self {
      Self::Running { terminal_id } => ManagedRun::Terminal(Arc::clone(&terminals[&terminal_id])),
      Self::Ended {
        session_id,
        exit_code,
      } => ManagedRun::Ended {
        session_id,
        exit_code,
      },
      Self::Retired => ManagedRun::Retired,
    }
  }
}

fn insert_id<'a>(ids: &mut HashSet<&'a str>, id: &'a str) -> Result<(), RegistryCheckpointError> {
  if !valid_id(id) || !ids.insert(id) {
    return Err(Invalid("malformed or duplicate identity"));
  }
  Ok(())
}

fn valid_id(id: &str) -> bool {
  Uuid::parse_str(id).is_ok_and(|uuid| {
    let mut buffer = Uuid::encode_buffer();
    uuid.hyphenated().encode_lower(&mut buffer) == id
  })
}

fn owners_match(left: &TerminalOwner, right: &TerminalOwner) -> bool {
  left.session_id == right.session_id
    && left.view_id == right.view_id
    && left.name == right.name
    && left.created_at_ms == right.created_at_ms
}

fn validate_layout_owner(
  terminal_ids: &[String],
  terminals: &HashMap<String, Arc<Terminal>>,
  owner: Option<&str>,
) -> Result<(), RegistryCheckpointError> {
  if let Some(owner) = owner
    && !terminal_ids.iter().any(|id| {
      terminals.get(id).is_some_and(|terminal| {
        lock(&terminal.attachments)
          .values()
          .any(|record| record.attachment_id == owner)
      })
    })
  {
    return Err(Invalid("layout lease owner is outside its view"));
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_ipc::{LocalControlServerMessage, ManagedOperation, ManagedSessionInfo};

  fn id(value: u128) -> String {
    Uuid::from_u128(value).to_string()
  }

  fn split_checkpoint() -> RegistryCheckpoint {
    RegistryCheckpoint {
      version: VERSION,
      instance_id: id(1),
      journal_capacity_bytes: 16 * 1024,
      checkpoint_interval_bytes: 4096,
      ever_had_session: true,
      next_automatic_name: Some(5),
      terminals: vec![
        SavedTerminal {
          id: id(4),
          session_id: id(2),
          name: "original".into(),
          initial_working_directory: None,
          created_at_ms: 2,
          managed: false,
        },
        SavedTerminal {
          id: id(5),
          session_id: id(2),
          name: "session-4".into(),
          initial_working_directory: None,
          created_at_ms: 3,
          managed: false,
        },
      ],
      sessions: vec![SavedSession {
        id: id(2),
        name: "renamed".into(),
        created_at_ms: 2,
        closing: false,
        view: SavedView {
          id: id(3),
          revision: 9,
          layout: SavedLayout::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
              SavedLayout::Terminal { terminal_id: id(5) },
              SavedLayout::Terminal { terminal_id: id(4) },
            ],
            weights: vec![1, 2],
          },
          canvas_size: TerminalSize::default(),
          zoomed_terminal_id: Some(id(5)),
          layout_lease_owner: Some(id(6)),
        },
      }],
      managed: Vec::new(),
    }
  }

  #[test]
  fn split_checkpoint_preserves_pane_and_owner_metadata() {
    let saved = split_checkpoint();
    let layout = saved.sessions[0].view.layout.restore();
    let encoded = serde_json::to_vec(&saved).unwrap();
    let saved: RegistryCheckpoint = serde_json::from_slice(&encoded).unwrap();
    saved.validate().unwrap();
    assert_eq!(saved.view_ids().collect::<Vec<_>>(), vec![id(3)]);
    assert_eq!(saved.sessions[0].view.layout.restore(), layout);
    assert_eq!(saved.sessions[0].view.zoomed_terminal_id, Some(id(5)));
    assert_eq!(saved.sessions[0].view.revision, 9);
    let second_pane = id(5);
    saved
      .validate_layout_lease_owners(|attachment| {
        (attachment == id(6)).then_some(second_pane.as_str())
      })
      .unwrap();
    assert!(saved.validate_layout_lease_owners(|_| None).is_err());

    let pane = saved.terminal_creation(&id(4), true).unwrap();
    assert_eq!(pane.name, "original");
    assert_eq!(pane.owner.name, "renamed");
    assert_eq!(pane.owner.session_id, id(2));
    assert_eq!(pane.owner.view_id, id(3));
  }

  #[test]
  fn validation_rejects_duplicate_panes_and_managed_links() {
    let mut saved = split_checkpoint();
    saved.sessions[0].view.layout = SavedLayout::Split {
      axis: SplitAxis::Vertical,
      children: vec![
        SavedLayout::Terminal { terminal_id: id(5) },
        SavedLayout::Terminal { terminal_id: id(5) },
      ],
      weights: Vec::new(),
    };
    assert!(matches!(
      saved.validate(),
      Err(Invalid("duplicate pane or mismatched owner"))
    ));

    let mut saved = split_checkpoint();
    saved.managed.push(SavedManagedRun {
      task_id: Uuid::from_u128(7),
      run_id: Uuid::from_u128(8),
      state: SavedManagedState::Running { terminal_id: id(4) },
    });
    assert!(matches!(
      saved.validate(),
      Err(Invalid("invalid running managed terminal"))
    ));
  }

  #[test]
  fn automatic_names_resume_after_handoff_without_a_counter() {
    let manager = SessionManager::new(PathBuf::new(), 4096, 1024);
    let mut saved = RegistryCheckpoint::capture(&manager).unwrap();
    saved.next_automatic_name = None;
    let restored = saved.new_manager(PathBuf::new()).unwrap();
    saved
      .install(&restored, HashMap::new(), &HashSet::new())
      .unwrap();

    let _pending = restored.reserve_name(Some("session-1".into())).unwrap();
    assert_eq!(restored.reserve_name(None).unwrap().name(), "session-2");
  }

  #[test]
  fn managed_outcome_counts_until_release_and_retirement_survives() {
    let manager = SessionManager::with_instance(PathBuf::new(), 4096, 1024, id(1), true);
    let task_id = Uuid::from_u128(2);
    let completed = Uuid::from_u128(3);
    let retired = Uuid::from_u128(4);
    lock(&manager.inner.managed).extend([
      ((task_id, retired), ManagedRun::Retired),
      (
        (task_id, completed),
        ManagedRun::Ended {
          session_id: id(5),
          exit_code: Some(37),
        },
      ),
    ]);
    let saved = RegistryCheckpoint::capture(&manager).unwrap();
    let restored = saved.new_manager(PathBuf::new()).unwrap();
    saved
      .install(&restored, HashMap::new(), &HashSet::new())
      .unwrap();
    let manage = |run: Uuid, operation| {
      restored.manage(
        Some(&id(1)),
        &task_id.to_string(),
        &run.to_string(),
        operation,
      )
    };

    assert_eq!(restored.session_count(), 1);
    let LocalControlServerMessage::ManagedSession { session, .. } =
      manage(completed, ManagedOperation::Stop).unwrap()
    else {
      panic!("expected managed session")
    };
    assert_eq!(
      session,
      Some(ManagedSessionInfo {
        session_id: id(5),
        running: false,
        exit_code: Some(37)
      })
    );
    manage(completed, ManagedOperation::Release).unwrap();
    assert_eq!(restored.session_count(), 0);
    for run in [retired, completed] {
      let result = manage(
        run,
        ManagedOperation::Start {
          command: ctmux_proto::CommandSpec {
            program: "unused".into(),
            arguments: Vec::new(),
          },
          working_directory: None,
        },
      );
      assert_eq!(
        result.unwrap_err(),
        "this managed run has already been retired"
      );
    }
  }
}
