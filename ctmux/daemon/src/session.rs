#[cfg(unix)]
mod attachment_checkpoint;
mod capture;
#[cfg(any(unix, test))]
mod checkpoint;
mod diagnostics;
mod durable_history;
mod events;
#[cfg(unix)]
pub(crate) mod handoff;
#[cfg(all(test, unix))]
mod handoff_tests;
mod input;
pub(crate) use input::InputAction;
mod panes;
mod path;
pub(crate) mod presence;
mod program_status;
mod screen;
pub(crate) use screen::Screen;
#[cfg(unix)]
mod registry_checkpoint;
mod topology;
#[cfg(unix)]
mod unix_pty;
#[cfg(unix)]
pub(crate) mod unix_workers;
pub(crate) mod workspace;
#[cfg(any(windows, test))]
pub(crate) mod wsl;

use crate::history_snapshot::PhysicalHistory;
use crate::process_monitor::ProcessMonitor;
#[cfg(unix)]
use crate::shell_reporter::{ShellReport, ShellReporter, ShellReporterError};
use ctmux_core::{
  AttachmentLeaseRegistry, AttachmentLeases, JournalBounds, JournalError, OutputChunk,
  OutputJournal, alternate_screen::AlternateScreenTracker, mouse::TerminalInputModes,
  validate_session_name,
};
use ctmux_proto::{
  CommandSpec, CwdSource, ForegroundProcess, LeaseKind, LeaseStatus, PromptPhase,
  SessionHistoryStatistics, SessionInfo, SessionStatus, ShellProcessState, ShellState,
  TERMINAL_CHECKPOINT_FORMAT, TERMINAL_CHECKPOINT_FORMAT_VERSION, TERMINAL_HISTORY_FORMAT,
  TERMINAL_HISTORY_FORMAT_VERSION, TerminalCheckpoint, TerminalHistorySnapshot, TerminalSize,
  TuiHint,
};
use durable_history::DurableHistory;
#[cfg(windows)]
use portable_pty::MasterPty;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
#[cfg(windows)]
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::sync::{Notify, broadcast, watch};
use tokio::time::Instant;
use topology::{LayoutExt, Session, View};
#[cfg(unix)]
use unix_pty::{UnixChild, UnixPty};
#[cfg(unix)]
use unix_workers::{UnixReader, UnixWorkers};
use uuid::Uuid;

const TERMINAL_SCROLLBACK_MAX_ROWS: usize = 10_000;
const TERMINAL_SCROLLBACK_MAX_CELLS: usize = 1_000_000;
const TERMINAL_FEED_CELL_BUDGET: usize = 16 * 1024;
// Leave headroom in the 8 MiB protocol frame for line-length prefixes, the
// live checkpoint, and attachment metadata.
const TERMINAL_HISTORY_CAPACITY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum SessionEvent {
  Output,
  /// An authoritative PTY-layout transition placed between raw output ranges.
  PtyGeometryChanged {
    terminal_size: TerminalSize,
    /// The raw-output next offset at the transition.
    observed_sequence: u64,
    /// Internal monotonic ordering for transitions at the same raw boundary.
    geometry_revision: u64,
  },
  Ended {
    exit_code: Option<u32>,
  },
}

#[derive(Clone)]
struct TerminalOwner {
  created_at_ms: u64,
  session_id: String,
  view_id: String,
  name: String,
}

struct NewTerminal {
  id: String,
  name: String,
  initial_working_directory: Option<String>,
  managed: bool,
  owner: TerminalOwner,
  created_at_ms: u64,
  process_observation_enabled: bool,
}

struct TerminalPty {
  #[cfg(unix)]
  master: UnixPty,
  #[cfg(windows)]
  master: Box<dyn MasterPty + Send>,
  writer: Box<dyn Write + Send>,
  #[cfg(unix)]
  child: UnixChild,
  #[cfg(unix)]
  workers: Arc<UnixWorkers>,
  #[cfg(unix)]
  shell_reporter: Option<ShellReporter>,
}

struct LaunchedPty {
  pty: TerminalPty,
  #[cfg(unix)]
  process_inspector: Option<ctmux_process_info::Inspector>,
  #[cfg(unix)]
  reader: UnixReader,
  #[cfg(windows)]
  reader: Box<dyn Read + Send>,
  #[cfg(windows)]
  child: Box<dyn portable_pty::Child + Send + Sync>,
  #[cfg(windows)]
  initial_output: Vec<u8>,
}

struct StartedTerminal {
  terminal: Arc<Terminal>,
  #[cfg(unix)]
  reader: UnixReader,
  #[cfg(windows)]
  reader: Box<dyn Read + Send>,
  #[cfg(windows)]
  child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl StartedTerminal {
  fn start_workers(self, manager: &Arc<SessionManagerInner>) -> Result<(), SessionManagerError> {
    start_session_workers(
      #[cfg(windows)]
      self.child,
      self.reader,
      &self.terminal,
      manager,
    )
  }
}

pub struct Terminal {
  manager: Weak<SessionManagerInner>,
  initial_working_directory: Option<String>,
  #[cfg(windows)]
  wsl_profile: bool,
  managed: bool,
  workspace_recovered: AtomicBool,
  workspace_closed: AtomicBool,
  owner: Mutex<TerminalOwner>,
  id: String,
  name: String,
  created_at_ms: u64,
  state: Mutex<TerminalState>,
  checkpoint_interval_bytes: u64,
  leases: Mutex<input::InputLeases>,
  attachments: Mutex<HashMap<String, AttachmentRecord>>,
  #[cfg(windows)]
  master: Mutex<Option<Box<dyn MasterPty + Send>>>,
  #[cfg(unix)]
  master: Mutex<Option<UnixPty>>,
  writer: Mutex<Box<dyn Write + Send>>,
  #[cfg(windows)]
  program_status_reply: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>>,
  #[cfg(unix)]
  child: UnixChild,
  #[cfg(unix)]
  workers: Arc<UnixWorkers>,
  events: broadcast::Sender<SessionEvent>,
  lifecycle: Mutex<SessionLifecycle>,
  shell_state_publisher: ShellStatePublisher,
  view_updates: watch::Sender<Option<ctmux_proto::ViewInfo>>,
  layout_lease_updates: watch::Sender<()>,
  input_lease_updates: watch::Sender<()>,
  #[cfg(unix)]
  shell_reporter: Mutex<Option<ShellReporter>>,
  process_observation_enabled: AtomicBool,
}

struct AttachmentRecord {
  attachment_id: String,
  /// The current transport has been sent its initial `attached` frame.
  attached_sent: bool,
  peer: presence::AttachmentPeer,
  generation: u64,
  reconnect_deadline: Option<Instant>,
  superseded: watch::Sender<u64>,
}

pub struct AttachmentRegistration {
  pub attachment_id: String,
  pub attachment_token: String,
  pub generation: u64,
  pub leases: AttachmentLeases,
  pub superseded: watch::Receiver<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionLifecycle {
  Running,
  Ended { exit_code: Option<u32> },
}

struct TerminalState {
  terminal: avt::Vt,
  input_modes: TerminalInputModes,
  history_control_parser: avt::parser::Parser,
  program_status: program_status::Observer,
  history_clear_pending: bool,
  history_alternate_screen: bool,
  primary_reflow_pending: bool,
  primary_history_rows: Arc<PhysicalHistory>,
  history_statistics: Option<HistoryStatisticsCache>,
  history: TerminalHistory,
  durable_history: DurableHistory,
  /// History captured at exactly the same raw-output boundary as `checkpoint`.
  checkpoint_history: TerminalHistorySnapshot,
  checkpoint_history_rows: Arc<PhysicalHistory>,
  pending_input: Vec<u8>,
  journal: OutputJournal,
  checkpoint: TerminalCheckpoint,
  /// Captured keyboard-mode preamble, projected out for older contracts.
  checkpoint_keyboard_prefix_bytes: usize,
  /// The newest geometry event represented by `checkpoint`.
  checkpoint_geometry_revision: u64,
  terminal_size: TerminalSize,
  /// Monotonically increases for every successful geometry transition. This
  /// is internal ordering state: the raw stream sequence remains the public
  /// protocol boundary.
  geometry_revision: u64,
  /// The most recent emitted geometry boundary, if this session has ever
  /// changed PTY geometry after creation.
  last_geometry_change_sequence: Option<u64>,
  /// A checkpoint captured immediately after `last_geometry_change_sequence`.
  ///
  /// It lets a reconnect at the exact geometry boundary restore the correct
  /// grid without discarding raw output that follows the boundary.
  last_geometry_checkpoint: Option<GeometryCheckpoint>,
  shell_state: ShellState,
  native_cwd: Option<String>,
  reported_cwd: Option<String>,
  alternate_screen: AlternateScreenTracker,
}

#[derive(Clone, Copy)]
struct HistoryStatisticsCache {
  sequence: u64,
  geometry_revision: u64,
  history_generation: u64,
  retained_bytes: u64,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TerminalHistory {
  generation: u64,
  revision: u64,
  capacity_bytes: usize,
  retained_bytes: usize,
  truncated: bool,
  lines: VecDeque<String>,
}

impl TerminalState {
  fn resize(&mut self, size: TerminalSize) -> bool {
    if self.terminal_size == size {
      return false;
    }
    // AVT reflows only its active buffer. The hidden primary buffer will
    // adopt this geometry when the application returns from alternate mode.
    self.primary_reflow_pending |= self.history_alternate_screen;
    self.durable_history.record_evictions(
      self
        .terminal
        .resize(usize::from(size.columns), usize::from(size.rows))
        .scrollback,
    );
    self.terminal_size = size;
    self.geometry_revision = self
      .geometry_revision
      .checked_add(1)
      .expect("PTY geometry revision exhausted");
    refresh_checkpoint(self);
    self.record_replacement_boundary();
    true
  }

  fn collect_history_evictions(&mut self) {
    self
      .durable_history
      .record_evictions(self.terminal.feed_str("").scrollback);
  }

  fn overwrite_grid(&self, sequence: u64) -> Option<(u16, u16)> {
    let size = &self.terminal_size;
    if sequence != self.journal.next_sequence()
      || !self.pending_input.is_empty()
      || !self.terminal.allows_row_overwrites()
      || self.terminal.cursor().col >= usize::from(size.columns)
    {
      return None;
    }
    // EL on the top row can sever the wrap from the final history line.
    // Neither a visible-cell patch nor a reused history count covers that.
    if self.terminal.active_buffer_type() == avt::terminal::BufferType::Primary
      && self
        .terminal
        .primary_lines()
        .nth_back(usize::from(size.rows))
        .is_some_and(avt::Line::is_wrapped)
    {
      return None;
    }
    Some((size.columns, size.rows))
  }

  fn append_output(
    &mut self,
    data: &[u8],
    checkpoint_interval_bytes: u64,
  ) -> (bool, Option<ShellState>) {
    let history_generation = self.history.generation;
    // A proven row overwrite cannot change scrollback. Reuse an existing
    // heartbeat sample across such redraws instead of walking all old lines.
    let reusable = self.history_statistics.filter(|cached| {
      self
        .overwrite_grid(cached.sequence)
        .is_some_and(|(columns, rows)| ctmux_proto::screen_paint(data, columns, rows).is_some())
    });
    let alternate_screen = feed_terminal_output(self, data);
    let appended = self.journal.append(data).is_some();
    if let Some(cached) = reusable {
      self.history_statistics = Some(HistoryStatisticsCache {
        sequence: self.journal.next_sequence(),
        ..cached
      });
    }
    // Publish one snapshot at the committed boundary of this PTY read.
    let mut changed = std::mem::take(&mut self.program_status.changed);
    if let Some(tui_hint) = alternate_screen {
      changed |= self.shell_state.tui_hint != tui_hint;
      self.shell_state.tui_hint = tui_hint;
    }
    let shell_state = changed.then(|| revise_shell_state(self));
    refresh_checkpoint_after_output(self, history_generation, checkpoint_interval_bytes);
    (appended, shell_state)
  }

  fn delivery_checkpoint(&self) -> GeometryCheckpoint {
    GeometryCheckpoint {
      checkpoint: self.checkpoint.clone(),
      checkpoint_keyboard_prefix_bytes: self.checkpoint_keyboard_prefix_bytes,
      history: self.checkpoint_history.clone(),
      history_rows: self.checkpoint_history_rows.clone(),
      geometry_revision: self.checkpoint_geometry_revision,
    }
  }

  fn record_replacement_boundary(&mut self) {
    self.last_geometry_change_sequence = Some(self.journal.next_sequence());
    self.last_geometry_checkpoint = Some(self.delivery_checkpoint());
  }

  fn needs_geometry_checkpoint(&self, sequence: u64, revision: Option<u64>) -> bool {
    revision.is_none_or(|revision| revision < self.geometry_revision)
      && self
        .last_geometry_change_sequence
        .is_some_and(|boundary| sequence <= boundary)
  }

  fn new(
    terminal_size: TerminalSize,
    journal_capacity_bytes: usize,
    history_capacity_bytes: usize,
  ) -> Self {
    let history = TerminalHistory::new(history_capacity_bytes);
    let mut state = Self {
      terminal: terminal_emulator(&terminal_size),
      input_modes: TerminalInputModes::default(),
      history_control_parser: avt::parser::Parser::new(),
      program_status: program_status::Observer::default(),
      history_clear_pending: false,
      history_alternate_screen: false,
      primary_reflow_pending: false,
      primary_history_rows: Arc::default(),
      history_statistics: None,
      checkpoint_history: history.snapshot(0),
      checkpoint_history_rows: Arc::default(),
      history,
      durable_history: DurableHistory::default(),
      pending_input: Vec::new(),
      journal: OutputJournal::new(journal_capacity_bytes),
      checkpoint: TerminalCheckpoint {
        format: TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 0,
        terminal_size: terminal_size.clone(),
        payload: Vec::new(),
        input_prefix: Vec::new(),
      },
      checkpoint_geometry_revision: 0,
      checkpoint_keyboard_prefix_bytes: 0,
      terminal_size,
      geometry_revision: 0,
      last_geometry_change_sequence: None,
      last_geometry_checkpoint: None,
      shell_state: ShellState::default(),
      native_cwd: None,
      reported_cwd: None,
      alternate_screen: AlternateScreenTracker::default(),
    };
    refresh_checkpoint(&mut state);
    state
  }
}

impl TerminalHistory {
  fn new(capacity_bytes: usize) -> Self {
    Self {
      generation: 0,
      revision: 0,
      capacity_bytes: capacity_bytes.max(1),
      retained_bytes: 0,
      truncated: false,
      lines: VecDeque::new(),
    }
  }

  fn replace(&mut self, lines: &[String], source_truncated: bool) {
    let (retained, retained_bytes) = retained_history_suffix(lines, self.capacity_bytes);
    let truncated = self.truncated || source_truncated || retained.len() < lines.len();

    let lines_changed = self.lines.iter().ne(retained);
    if !lines_changed && self.truncated == truncated {
      return;
    }
    if lines_changed {
      self.lines = retained.iter().cloned().collect();
    }
    self.retained_bytes = retained_bytes;
    self.truncated = truncated;
    self.revision = self
      .revision
      .checked_add(1)
      .expect("terminal-history revision exhausted");
  }

  fn clear(&mut self) {
    self.generation = self
      .generation
      .checked_add(1)
      .expect("terminal-history generation exhausted");
    self.revision = self
      .revision
      .checked_add(1)
      .expect("terminal-history revision exhausted");
    self.retained_bytes = 0;
    self.truncated = false;
    self.lines.clear();
  }

  fn snapshot(&self, sequence: u64) -> TerminalHistorySnapshot {
    TerminalHistorySnapshot {
      format: TERMINAL_HISTORY_FORMAT.into(),
      format_version: TERMINAL_HISTORY_FORMAT_VERSION,
      sequence,
      generation: self.generation,
      revision: self.revision,
      retained_bytes: u64::try_from(self.retained_bytes)
        .expect("bounded terminal history byte count fits in u64"),
      truncated: self.truncated,
      lines: self.lines.iter().cloned().collect(),
    }
  }
}

fn retained_history_suffix(lines: &[String], capacity_bytes: usize) -> (&[String], usize) {
  let mut retained_bytes = lines.iter().map(|line| line.len() + 1).sum::<usize>();
  let mut retained = lines;
  while retained_bytes > capacity_bytes {
    retained_bytes -= retained[0].len() + 1;
    retained = &retained[1..];
  }
  (retained, retained_bytes)
}

#[derive(Debug, Clone)]
struct GeometryCheckpoint {
  checkpoint: TerminalCheckpoint,
  checkpoint_keyboard_prefix_bytes: usize,
  history: TerminalHistorySnapshot,
  history_rows: Arc<PhysicalHistory>,
  geometry_revision: u64,
}

#[derive(Debug, Clone)]
pub struct AttachSnapshot {
  /// Terminal metadata captured under the same terminal-state lock as the
  /// journal, checkpoint, and shell snapshot. Later PTY changes are delivered
  /// only as ordered stream events.
  pub session: SessionInfo,
  pub checkpoint: Option<TerminalCheckpoint>,
  /// Byte length of the keyboard preamble in this exact checkpoint payload.
  /// Older contracts omit it; raw output and the rest of the payload are kept.
  pub checkpoint_keyboard_prefix_bytes: usize,
  /// Internal event ordering state for the checkpoint sent with this snapshot.
  pub checkpoint_geometry_revision: Option<u64>,
  pub journal: JournalBounds,
  pub history_gap: bool,
  /// Normalized logical lines that are completely outside the live grid.
  /// Present whenever the attachment also receives a replacing checkpoint.
  pub history: Option<TerminalHistorySnapshot>,
  pub(crate) history_rows: Option<Arc<PhysicalHistory>>,
  pub scrollback_limit: u64,
  /// The internal, unredacted state observed atomically with the journal.
  /// Callers must apply their own attachment visibility policy before sending
  /// it to a client.
  pub shell_state: ShellState,
}

pub(crate) enum LiveDelivery {
  Output(OutputChunk),
  Checkpoint(Box<AttachSnapshot>),
}

/// Couples shell-state revision assignment with terminal-event publication.
///
/// Every caller holds a [`ShellStatePublication`] from before it mutates the
/// terminal state until after it has published the resulting stream event or
/// snapshot. This prevents a delayed older send from overwriting a newer
/// revision in the coalescing watch channel, and serializes raw-output and PTY
/// geometry broadcasts at their shared sequence boundary.
struct ShellStatePublisher {
  gate: Mutex<()>,
  sender: watch::Sender<ShellState>,
}

struct ShellStatePublication<'a> {
  sender: &'a watch::Sender<ShellState>,
  _gate: MutexGuard<'a, ()>,
}

impl ShellStatePublisher {
  fn new(initial_state: ShellState) -> Self {
    let (sender, _) = watch::channel(initial_state);
    Self {
      gate: Mutex::new(()),
      sender,
    }
  }

  fn subscribe(&self) -> watch::Receiver<ShellState> {
    self.sender.subscribe()
  }

  fn begin(&self) -> ShellStatePublication<'_> {
    ShellStatePublication {
      sender: &self.sender,
      _gate: lock(&self.gate),
    }
  }
}

impl ShellStatePublication<'_> {
  fn publish(&self, state: ShellState) {
    self.sender.send_replace(state);
  }
}

impl Terminal {
  fn new(
    manager: &Arc<SessionManagerInner>,
    creation: NewTerminal,
    state: TerminalState,
    pty: TerminalPty,
    #[cfg(windows)] wsl_profile: bool,
  ) -> Self {
    let (events, _) = broadcast::channel(256);
    let shell_state = state.shell_state.clone();
    Self {
      manager: Arc::downgrade(manager),
      initial_working_directory: creation.initial_working_directory,
      #[cfg(windows)]
      wsl_profile,
      managed: creation.managed,
      workspace_recovered: AtomicBool::new(false),
      workspace_closed: AtomicBool::new(false),
      owner: Mutex::new(creation.owner),
      id: creation.id,
      name: creation.name,
      created_at_ms: creation.created_at_ms,
      state: Mutex::new(state),
      checkpoint_interval_bytes: manager.checkpoint_interval_bytes as u64,
      leases: Mutex::new(input::InputLeases::default()),
      attachments: Mutex::new(HashMap::new()),
      master: Mutex::new(Some(pty.master)),
      writer: Mutex::new(pty.writer),
      #[cfg(windows)]
      program_status_reply: std::sync::OnceLock::new(),
      #[cfg(unix)]
      child: pty.child,
      #[cfg(unix)]
      workers: pty.workers,
      events,
      lifecycle: Mutex::new(SessionLifecycle::Running),
      shell_state_publisher: ShellStatePublisher::new(shell_state),
      view_updates: watch::channel(None).0,
      layout_lease_updates: watch::channel(()).0,
      input_lease_updates: watch::channel(()).0,
      #[cfg(unix)]
      shell_reporter: Mutex::new(pty.shell_reporter),
      process_observation_enabled: AtomicBool::new(creation.process_observation_enabled),
    }
  }

  fn with_view_leases<T: Default>(&self, action: impl FnOnce(&AttachmentLeaseRegistry) -> T) -> T {
    let Some(manager) = self.manager.upgrade() else {
      return T::default();
    };
    let registry = lock(&manager.registry);
    let owner = lock(&self.owner).session_id.clone();
    registry
      .sessions
      .get(&owner)
      .map(|root| action(&root.view.leases))
      .unwrap_or_default()
  }

  fn change_view_leases<T: Default>(
    &self,
    action: impl FnOnce(&mut AttachmentLeaseRegistry) -> T,
  ) -> T {
    let Some(manager) = self.manager.upgrade() else {
      return T::default();
    };
    let mut registry = lock(&manager.registry);
    self.change_view_leases_locked(&mut registry, action)
  }

  fn change_view_leases_locked<T: Default>(
    &self,
    registry: &mut SessionRegistry,
    action: impl FnOnce(&mut AttachmentLeaseRegistry) -> T,
  ) -> T {
    let owner = lock(&self.owner).session_id.clone();
    let result = registry
      .sessions
      .get_mut(&owner)
      .map(|root| action(&mut root.view.leases))
      .unwrap_or_default();
    registry.publish_layout_leases(&owner);
    result
  }

  /// Current retained history for this terminal's entire owning session.
  /// Registry membership stays pinned while reading cached per-pane sizes, so
  /// hidden panes count once and concurrent pane moves cannot mix sessions.
  pub fn session_history_statistics(&self) -> Option<SessionHistoryStatistics> {
    let manager = self.manager.upgrade()?;
    let registry = lock(&manager.registry);
    let session_id = lock(&self.owner).session_id.clone();
    let root = registry.sessions.get(&session_id)?;
    let retained_bytes = root
      .view
      .layout
      .terminal_ids()
      .iter()
      .filter_map(|id| registry.terminals.get(id))
      .map(|terminal| retained_history_statistics(&mut lock(&terminal.state)))
      .fold(0_u64, u64::saturating_add);
    Some(SessionHistoryStatistics {
      session_id,
      retained_bytes,
    })
  }

  pub fn info(&self) -> SessionInfo {
    let terminal = lock(&self.state);
    let owner = lock(&self.owner).clone();
    SessionInfo {
      session_id: owner.session_id,
      view_id: owner.view_id,
      terminal_id: self.id.clone(),
      name: owner.name,
      status: SessionStatus::Running,
      created_at_ms: owner.created_at_ms,
      next_sequence: terminal.journal.next_sequence(),
      terminal_size: terminal.terminal_size.clone(),
    }
  }

  pub(crate) fn is_running(&self) -> bool {
    matches!(*lock(&self.lifecycle), SessionLifecycle::Running)
  }

  /// Subscribes to terminal events unless the session has already ended.
  ///
  /// The lifecycle check and broadcast subscription share one lock with
  /// [`Self::publish_ended`]. An attachment therefore either subscribes before
  /// the terminal event is broadcast or observes the completed lifecycle; it
  /// can never wait forever after missing `SessionEvent::Ended`.
  pub(crate) fn subscribe_events(&self) -> Result<broadcast::Receiver<SessionEvent>, Option<u32>> {
    let lifecycle = lock(&self.lifecycle);
    let events = self.events.subscribe();
    match *lifecycle {
      SessionLifecycle::Running => Ok(events),
      SessionLifecycle::Ended { exit_code } => Err(exit_code),
    }
  }

  /// Subscribes to the latest complete shell-awareness snapshot.
  ///
  /// A watch channel intentionally coalesces rapid editable-line updates so
  /// they cannot evict raw PTY output from the bounded attachment broadcast.
  pub fn subscribe_shell_state(&self) -> watch::Receiver<ShellState> {
    self.shell_state_publisher.subscribe()
  }

  pub fn subscribe_view(&self) -> watch::Receiver<Option<ctmux_proto::ViewInfo>> {
    self.view_updates.subscribe()
  }

  /// A fresh attachment to this pane needs the restored checkpoint even if a
  /// client still has a cursor from the previous shell.
  pub(crate) fn requires_fresh_workspace_attach(&self) -> bool {
    self.workspace_recovered.load(Ordering::Acquire)
  }

  /// Omit a pane after an explicit close even while its child is still exiting.
  pub(crate) fn exclude_from_workspace(&self) {
    if let Some(manager) = self.manager.upgrade()
      && manager.workspace_tracking.load(Ordering::Acquire)
      && !self.workspace_closed.swap(true, Ordering::AcqRel)
    {
      manager.mark_workspace_dirty();
    }
  }

  fn notify_workspace_change(&self) {
    if let Some(manager) = self.manager.upgrade() {
      manager.mark_workspace_dirty();
    }
  }

  pub fn subscribe_layout_leases(&self) -> watch::Receiver<()> {
    self.layout_lease_updates.subscribe()
  }

  pub fn layout_lease_status(&self, attachment_id: &str) -> LeaseStatus {
    self.with_view_leases(|leases| leases.status(attachment_id, LeaseKind::Layout))
  }

  /// Returns the latest state without live command metadata.
  ///
  /// This is used for non-attachment inspection. A one-shot query has no
  /// input-lease identity to prove that it may observe sensitive command text.
  pub fn shell_state_for_inspection(&self) -> ShellState {
    self.shell_state_for_visibility(false, false)
  }

  /// Returns the latest state filtered for one attachment.
  ///
  /// Editable and running command text are independently opt-in, but each is
  /// visible only when the attachment owns the input lease at the time this
  /// snapshot is produced. A client that has already received text cannot be
  /// made to forget it when it later releases the lease; this policy governs
  /// future snapshots only.
  pub fn shell_state_for_attachment(
    &self,
    attachment_id: &str,
    request_command_line: bool,
    request_running_command: bool,
  ) -> ShellState {
    let owns_input_lease = self.owns_input_lease(attachment_id);
    self.shell_state_for_visibility(
      request_command_line && owns_input_lease,
      request_running_command && owns_input_lease,
    )
  }

  pub fn owns_input_lease(&self, attachment_id: &str) -> bool {
    self.change_input(|leases, _| leases.owner() == Some(attachment_id))
  }

  /// Registers a logical attachment and grants any unheld requested leases.
  ///
  /// The returned opaque token can rebind a replacement transport to this
  /// attachment during its bounded reconnect grace period.
  fn create_attachment_inner(
    &self,
    request_input_lease: bool,
    request_layout_lease: bool,
    peer: presence::AttachmentPeer,
  ) -> Option<AttachmentRegistration> {
    // Input writes can block. Acquire their lock before the registry, then
    // admit the attachment and both leases in one topology transaction.
    self.change_input(|input, now| {
      let manager = self.manager.upgrade()?;
      let mut registry = lock(&manager.registry);
      if !registry.terminals.contains_key(&self.id) {
        return None;
      }
      let attachment_id = Uuid::new_v4().to_string();
      let (superseded, receiver) = watch::channel(0_u64);
      let attachment_token = {
        let mut attachments = lock(&self.attachments);
        let mut candidate = Uuid::new_v4().simple().to_string();
        while attachments.contains_key(&candidate) {
          candidate = Uuid::new_v4().simple().to_string();
        }
        attachments.insert(
          candidate.clone(),
          AttachmentRecord {
            attachment_id: attachment_id.clone(),
            attached_sent: false,
            peer,
            generation: 0,
            reconnect_deadline: None,
            superseded,
          },
        );
        self.publish_presence(&attachments);
        candidate
      };
      if request_input_lease {
        input.acquire(&attachment_id);
      }
      let leases = AttachmentLeases {
        input: input.status(&attachment_id, now),
        layout: self.change_view_leases_locked(&mut registry, |leases| {
          leases
            .request_initial(&attachment_id, false, request_layout_lease)
            .layout
        }),
      };
      Some(AttachmentRegistration {
        attachment_id,
        attachment_token,
        generation: 0,
        leases,
        superseded: receiver,
      })
    })
  }

  /// Rebinds a replacement transport and invalidates the previous generation.
  fn resume_attachment_inner(
    &self,
    attachment_token: &str,
    peer: Option<presence::AttachmentPeer>,
  ) -> Option<AttachmentRegistration> {
    let (attachment_id, generation, superseded) = {
      let mut attachments = lock(&self.attachments);
      let record = attachments.get_mut(attachment_token)?;
      if record
        .reconnect_deadline
        .is_some_and(|deadline| deadline <= Instant::now())
      {
        return None;
      }
      record.generation = record.generation.checked_add(1)?;
      record.attached_sent = false;
      if let Some(peer) = peer {
        record.peer = peer;
      }
      record.reconnect_deadline = None;
      record.superseded.send_replace(record.generation);
      let registration = (
        record.attachment_id.clone(),
        record.generation,
        record.superseded.subscribe(),
      );
      self.publish_presence(&attachments);
      registration
    };
    let input = self.change_input(|leases, now| {
      leases.cancel_pending(&attachment_id);
      leases.status(&attachment_id, now)
    });
    let leases = AttachmentLeases {
      input,
      layout: self.with_view_leases(|leases| leases.status(&attachment_id, LeaseKind::Layout)),
    };
    Some(AttachmentRegistration {
      attachment_id,
      attachment_token: attachment_token.into(),
      generation,
      leases,
      superseded,
    })
  }

  /// Marks the current transport generation as temporarily disconnected.
  ///
  /// Returns `true` only when a grace timer should be scheduled.
  fn suspend_attachment_inner(
    &self,
    attachment_token: &str,
    generation: u64,
    deadline: Instant,
  ) -> bool {
    let mut attachments = lock(&self.attachments);
    let Some(record) = attachments.get_mut(attachment_token) else {
      return false;
    };
    if record.generation != generation || record.reconnect_deadline.is_some() {
      return false;
    }
    record.reconnect_deadline = Some(deadline);
    let id = record.attachment_id.clone();
    self.publish_presence(&attachments);
    drop(attachments);
    self.change_input(|leases, _| leases.cancel_pending(&id));
    true
  }

  /// Releases a disconnected attachment when its reconnect grace expires.
  fn expire_attachment_inner(&self, attachment_token: &str, generation: u64) -> bool {
    self.remove_attachment_inner(attachment_token, generation, |record| {
      record
        .reconnect_deadline
        .is_some_and(|deadline| deadline <= Instant::now())
    })
  }

  /// Explicitly detaches the current generation without reconnect grace.
  fn close_attachment_inner(&self, attachment_token: &str, generation: u64) -> bool {
    self.remove_attachment_inner(attachment_token, generation, |_| true)
  }

  fn remove_attachment_inner(
    &self,
    attachment_token: &str,
    generation: u64,
    may_remove: impl FnOnce(&AttachmentRecord) -> bool,
  ) -> bool {
    let manager = self.manager.upgrade();
    // Pane moves take the registry before attachments and use attachment IDs
    // to release their old view's leases. Keep removal and layout release in
    // that same critical section so a move cannot strand the old owner.
    let mut registry = manager.as_ref().map(|manager| lock(&manager.registry));
    let attachment_id = {
      let mut attachments = lock(&self.attachments);
      let Some(record) = attachments.get(attachment_token) else {
        return false;
      };
      if record.generation != generation || !may_remove(record) {
        return false;
      }
      let removed = attachments.remove(attachment_token);
      self.publish_presence(&attachments);
      removed.map(|record| record.attachment_id)
    };
    let Some(attachment_id) = attachment_id else {
      return false;
    };
    if let Some(registry) = registry.as_deref_mut() {
      self.change_view_leases_locked(registry, |leases| {
        leases.release_attachment(&attachment_id);
      });
    }
    // A PTY write can hold the input lease lock. Do not block other views
    // while waiting to release this terminal's input lease.
    drop(registry);
    self.change_input(|leases, _| leases.detach(&attachment_id));
    true
  }

  fn arm_attachment_expiry(self: &Arc<Self>, token: String, generation: u64, deadline: Instant) {
    let terminal = Arc::downgrade(self);
    tokio::spawn(async move {
      tokio::time::sleep_until(deadline).await;
      if let Some(terminal) = terminal.upgrade() {
        terminal.expire_attachment(&token, generation);
      }
    });
  }

  fn acquire_lease_inner(&self, attachment_id: &str, lease: LeaseKind) -> LeaseStatus {
    // A queued command from an attachment revoked by an undoable close
    // must not reclaim either lease after the pane returns.
    let attached = || {
      lock(&self.attachments)
        .values()
        .any(|record| record.attachment_id == attachment_id)
    };
    match lease {
      LeaseKind::Layout => self.change_view_leases(|leases| {
        if attached() {
          leases.acquire(attachment_id, lease)
        } else {
          leases.status(attachment_id, lease)
        }
      }),
      LeaseKind::Input => self.change_input(|input, now| {
        if attached() {
          input.acquire(attachment_id);
        }
        input.status(attachment_id, now)
      }),
    }
  }

  fn release_lease_inner(&self, attachment_id: &str, lease: LeaseKind) -> LeaseStatus {
    if lease == LeaseKind::Layout {
      return self.change_view_leases(|leases| leases.release(attachment_id, lease));
    }
    self.release_input(attachment_id)
  }

  pub fn snapshot_for_attach(
    &self,
    requested: Option<u64>,
  ) -> Result<AttachSnapshot, JournalError> {
    if requested.is_none() {
      return self.fresh_snapshot();
    }
    self.snapshot_for_delivery(&lock(&self.state), requested, None)
  }

  /// Only the live head has a known parser state. A backlog, split UTF-8
  /// character or escape sequence requires ordinary lossless delivery.
  pub(crate) fn delivery_screen(&self, sequence: u64, revision: Option<u64>) -> Option<Screen> {
    let state = lock(&self.state);
    if state.needs_geometry_checkpoint(sequence, revision) {
      return None;
    }
    state.overwrite_grid(sequence)?;
    Screen::capture(&state.terminal)
  }

  /// Size of the pending raw output, or None when a delivery snapshot must
  /// check the cursor or select a replacement checkpoint.
  pub(crate) fn pending_output_bytes(
    &self,
    sequence: u64,
    geometry_revision: Option<u64>,
  ) -> Option<u64> {
    let terminal = lock(&self.state);
    if sequence < terminal.journal.earliest_sequence()
      || terminal.needs_geometry_checkpoint(sequence, geometry_revision)
    {
      return None;
    }
    terminal.journal.next_sequence().checked_sub(sequence)
  }

  /// Selects a replacement checkpoint or copies a single raw-output frame.
  /// Both decisions share the terminal lock so a geometry or history reset
  /// cannot move the checkpoint boundary between selection and the read.
  pub(crate) fn read_delivery(
    &self,
    sequence: u64,
    checkpoint_geometry_revision: Option<u64>,
    max_bytes: usize,
    allow_checkpoint: bool,
  ) -> Result<Option<LiveDelivery>, JournalError> {
    let terminal = lock(&self.state);
    let journal = terminal.journal.bounds_from(Some(sequence))?;
    if journal.history_gap
      || terminal.needs_geometry_checkpoint(sequence, checkpoint_geometry_revision)
    {
      if !allow_checkpoint {
        return Ok(None);
      }
      let snapshot =
        self.snapshot_for_delivery(&terminal, Some(sequence), checkpoint_geometry_revision)?;
      return Ok(Some(LiveDelivery::Checkpoint(Box::new(snapshot))));
    }

    Ok(
      terminal
        .journal
        .read_frame(sequence, max_bytes)
        .map(LiveDelivery::Output),
    )
  }

  fn snapshot_for_delivery(
    &self,
    terminal: &TerminalState,
    requested: Option<u64>,
    checkpoint_geometry_revision: Option<u64>,
  ) -> Result<AttachSnapshot, JournalError> {
    let mut journal = terminal.journal.bounds_from(requested)?;
    let geometry_checkpoint_required = requested.is_some_and(|sequence| {
      terminal.needs_geometry_checkpoint(sequence, checkpoint_geometry_revision)
    });
    let journal_checkpoint_required = requested.is_none() || journal.history_gap;
    let (
      checkpoint,
      checkpoint_keyboard_prefix_bytes,
      checkpoint_history,
      history_rows,
      checkpoint_geometry_revision,
    ) = if journal_checkpoint_required {
      (
        Some(terminal.checkpoint.clone()),
        terminal.checkpoint_keyboard_prefix_bytes,
        Some(terminal.checkpoint_history.clone()),
        Some(terminal.checkpoint_history_rows.clone()),
        Some(terminal.checkpoint_geometry_revision),
      )
    } else if geometry_checkpoint_required {
      // Prefer the checkpoint made at the resize boundary. It is valid only
      // while the journal can still replay immediately after it; otherwise
      // use the newer checkpoint that covers the compacted output as well.
      let geometry_checkpoint = terminal
        .last_geometry_checkpoint
        .as_ref()
        .filter(|checkpoint| checkpoint.checkpoint.sequence >= journal.earliest_sequence)
        .cloned()
        .unwrap_or_else(|| terminal.delivery_checkpoint());
      (
        Some(geometry_checkpoint.checkpoint),
        geometry_checkpoint.checkpoint_keyboard_prefix_bytes,
        Some(geometry_checkpoint.history),
        Some(geometry_checkpoint.history_rows),
        Some(geometry_checkpoint.geometry_revision),
      )
    } else {
      (None, 0, None, None, None)
    };
    if let Some(checkpoint) = &checkpoint {
      journal = terminal.journal.bounds_from(Some(checkpoint.sequence))?;
    }
    let history_gap = requested.is_some_and(|sequence| sequence < journal.replay_from)
      || checkpoint_history
        .as_ref()
        .is_some_and(|history| history.truncated);
    let snapshot_size = checkpoint
      .as_ref()
      .map_or(&terminal.terminal_size, |checkpoint| {
        &checkpoint.terminal_size
      });
    let scrollback_limit = terminal_scrollback_rows(snapshot_size) as u64;
    let owner = lock(&self.owner).clone();
    Ok(AttachSnapshot {
      session: SessionInfo {
        session_id: owner.session_id,
        view_id: owner.view_id,
        terminal_id: self.id.clone(),
        name: owner.name,
        status: SessionStatus::Running,
        created_at_ms: owner.created_at_ms,
        next_sequence: terminal.journal.next_sequence(),
        terminal_size: terminal.terminal_size.clone(),
      },
      checkpoint,
      checkpoint_keyboard_prefix_bytes,
      checkpoint_geometry_revision,
      journal,
      // A geometry checkpoint may intentionally advance replay past retained
      // raw bytes, and bounded logical history may have dropped its oldest
      // lines. Report either gap so the client never presents partial history
      // as complete.
      history_gap,
      history: checkpoint_history,
      history_rows,
      scrollback_limit,
      shell_state: terminal.shell_state.clone(),
    })
  }

  /// Capture the latest screen and history at one raw-output boundary.
  pub fn fresh_snapshot(&self) -> Result<AttachSnapshot, JournalError> {
    {
      let mut terminal = lock(&self.state);
      refresh_checkpoint(&mut terminal);
    }
    self.snapshot_for_delivery(&lock(&self.state), None, None)
  }

  #[cfg(all(test, unix))]
  pub fn write_input(&self, attachment_id: &str, data: &[u8]) -> Result<(), SessionControlError> {
    self.write_input_for_lease(attachment_id, None, data, false)
  }

  fn resize_inner(
    &self,
    attachment_id: &str,
    mut terminal_size: TerminalSize,
  ) -> Result<(), SessionControlError> {
    let manager = self
      .manager
      .upgrade()
      .ok_or_else(|| SessionControlError::Pty("view has closed".into()))?;
    let mut registry = lock(&manager.registry);
    let owner = lock(&self.owner).session_id.clone();
    let root = registry
      .sessions
      .get(&owner)
      .ok_or_else(|| SessionControlError::Pty("view has closed".into()))?;
    if !root
      .view
      .leases
      .status(attachment_id, LeaseKind::Layout)
      .owned_by_client
    {
      return Err(SessionControlError::LayoutLeaseRequired);
    }
    let minimum = root.view.layout.minimum_size();
    terminal_size.columns = terminal_size.columns.max(
      u16::try_from(minimum.0).map_err(|_| SessionControlError::Pty("view is too wide".into()))?,
    );
    terminal_size.rows = terminal_size.rows.max(
      u16::try_from(minimum.1).map_err(|_| SessionControlError::Pty("view is too tall".into()))?,
    );
    registry.resize_view(&owner, terminal_size)
  }

  /// Moves a split divider under view layout ownership, restoring saved splits first.
  fn resize_pane_inner(
    &self,
    attachment_id: &str,
    terminal_id: &str,
    direction: ctmux_proto::ResizeDirection,
    amount: u16,
  ) -> Result<ctmux_proto::ViewInfo, SessionControlError> {
    self.resize_layout(attachment_id, |view, registry| {
      if !view
        .layout
        .terminal_ids()
        .iter()
        .any(|id| id == terminal_id)
      {
        return Err(SessionControlError::InvalidView(
          "resize terminal must belong to the attached view".into(),
        ));
      }
      if !registry.terminals[terminal_id].is_running() {
        return Err(SessionControlError::InvalidView(
          "resize terminal has ended".into(),
        ));
      }
      let mut layout = view.layout.clone();
      let changed = layout
        .resize_pane(terminal_id, direction, amount, &view.canvas_size)
        .map_err(SessionControlError::InvalidView)?;
      Ok((layout, changed))
    })
  }

  /// Moves an exact divider only while the observed view identity/revision still holds.
  fn resize_divider_inner(
    &self,
    attachment_id: &str,
    divider: &ctmux_proto::DividerResize,
  ) -> Result<ctmux_proto::ViewInfo, SessionControlError> {
    self.resize_layout(attachment_id, |view, _registry| {
      if view.id != divider.view_id || view.revision != divider.expected_revision {
        return Err(SessionControlError::InvalidView(
          "view changed; reload before dragging a divider".into(),
        ));
      }
      let mut layout = view.layout.clone();
      let changed = layout
        .resize_divider(
          &divider.split_path,
          divider.boundary,
          divider.position,
          &view.canvas_size,
        )
        .map_err(SessionControlError::InvalidView)?;
      Ok((layout, changed))
    })
  }

  fn resize_layout(
    &self,
    attachment_id: &str,
    change: impl FnOnce(
      &View,
      &SessionRegistry,
    ) -> Result<(ctmux_proto::ViewLayout, bool), SessionControlError>,
  ) -> Result<ctmux_proto::ViewInfo, SessionControlError> {
    let manager = self
      .manager
      .upgrade()
      .ok_or_else(|| SessionControlError::InvalidView("view has closed".into()))?;
    let mut registry = lock(&manager.registry);
    let owner = lock(&self.owner).session_id.clone();
    let root = registry
      .sessions
      .get(&owner)
      .ok_or_else(|| SessionControlError::InvalidView("view has closed".into()))?;
    if !root
      .view
      .leases
      .status(attachment_id, LeaseKind::Layout)
      .owned_by_client
    {
      return Err(SessionControlError::LayoutLeaseRequired);
    }
    if root.closing {
      return Err(SessionControlError::InvalidView(
        "session is terminating".into(),
      ));
    }
    let (layout, changed) = change(&root.view, &registry)?;
    if !changed {
      return registry
        .view_info(&owner)
        .map_err(|error| SessionControlError::InvalidView(error.to_string()));
    }
    let old_layout = root.view.layout.clone();
    let old_zoom = root.view.zoomed_terminal_id.clone();
    let old_revision = root.view.revision;
    let previous_geometry = registry.capture_view_geometry(&owner);
    let view = &mut registry
      .sessions
      .get_mut(&owner)
      .expect("validated view")
      .view;
    view.layout = layout;
    view.zoomed_terminal_id = None;
    view.revision += 1;
    if let Err(error) = registry.reflow_view(&owner) {
      let view = &mut registry
        .sessions
        .get_mut(&owner)
        .expect("validated view")
        .view;
      view.layout = old_layout;
      view.zoomed_terminal_id = old_zoom;
      view.revision = old_revision;
      registry.restore_view_geometry(&owner, &previous_geometry);
      return Err(error);
    }
    registry
      .view_info(&owner)
      .map_err(|error| SessionControlError::InvalidView(error.to_string()))
  }

  /// Changes view zoom under the same attachment lease that owns PTY resize.
  fn set_view_zoom_inner(
    &self,
    attachment_id: &str,
    terminal_id: Option<String>,
  ) -> Result<ctmux_proto::ViewInfo, SessionControlError> {
    let manager = self
      .manager
      .upgrade()
      .ok_or_else(|| SessionControlError::InvalidView("view has closed".into()))?;
    let mut registry = lock(&manager.registry);
    let owner = lock(&self.owner).session_id.clone();
    let root = registry
      .sessions
      .get(&owner)
      .ok_or_else(|| SessionControlError::InvalidView("view has closed".into()))?;
    if !root
      .view
      .leases
      .status(attachment_id, LeaseKind::Layout)
      .owned_by_client
    {
      return Err(SessionControlError::LayoutLeaseRequired);
    }
    if root.closing {
      return Err(SessionControlError::InvalidView(
        "session is terminating".into(),
      ));
    }
    if let Some(id) = &terminal_id {
      if !root.view.layout.contains_terminal(id) || root.view.layout.detached().contains(id) {
        return Err(SessionControlError::InvalidView(
          "zoom terminal must belong to the attached view".into(),
        ));
      }
      if !registry.terminals[id].is_running() {
        return Err(SessionControlError::InvalidView(
          "zoom terminal has ended".into(),
        ));
      }
    }
    if root.view.zoomed_terminal_id == terminal_id {
      return registry
        .view_info(&owner)
        .map_err(|error| SessionControlError::InvalidView(error.to_string()));
    }
    let old_zoom = root.view.zoomed_terminal_id.clone();
    let old_revision = root.view.revision;
    let previous_geometry = registry.capture_view_geometry(&owner);
    if let Some(previous) = &old_zoom
      && terminal_id.is_some()
    {
      let pane = root
        .view
        .layout
        .pane_geometry(&root.view.canvas_size)
        .map_err(SessionControlError::InvalidView)?
        .into_iter()
        .find(|pane| &pane.terminal_id == previous)
        .expect("zoom target belongs to its saved layout");
      registry.terminals[previous]
        .resize_pty(topology::pane_size(&root.view.canvas_size, &pane))?;
    }
    registry
      .sessions
      .get_mut(&owner)
      .expect("validated view")
      .view
      .zoomed_terminal_id = terminal_id;
    registry
      .sessions
      .get_mut(&owner)
      .expect("validated view")
      .view
      .revision += 1;
    if let Err(error) = registry.reflow_view(&owner) {
      let view = &mut registry
        .sessions
        .get_mut(&owner)
        .expect("validated view")
        .view;
      view.zoomed_terminal_id = old_zoom;
      view.revision = old_revision;
      registry.restore_view_geometry(&owner, &previous_geometry);
      return Err(error);
    }
    registry
      .view_info(&owner)
      .map_err(|error| SessionControlError::InvalidView(error.to_string()))
  }

  fn resize_pty(&self, terminal_size: TerminalSize) -> Result<(), SessionControlError> {
    // This gate also covers raw output publication. Holding it while the PTY
    // and terminal parser change makes the geometry event an exact boundary:
    // every earlier raw byte is already broadcast, and later bytes cannot be
    // appended or broadcast until this event has been sent.
    let _publication = self.shell_state_publisher.begin();
    let mut terminal = lock(&self.state);
    lock(&self.master)
      .as_ref()
      .ok_or_else(|| SessionControlError::Pty("terminal has closed".into()))?
      .resize(to_pty_size(&terminal_size))
      .map_err(|error| SessionControlError::Pty(error.to_string()))?;

    if terminal.resize(terminal_size.clone()) {
      let _ignored = self.events.send(SessionEvent::PtyGeometryChanged {
        terminal_size,
        observed_sequence: terminal.journal.next_sequence(),
        geometry_revision: terminal.geometry_revision,
      });
      self.notify_workspace_change();
    }

    Ok(())
  }

  fn kill_inner(&self) -> Result<(), SessionControlError> {
    #[cfg(unix)]
    self.child.hangup()?;
    #[cfg(windows)]
    if let Some(master) = lock(&self.master).take() {
      // Closing ConPTY terminates attached console processes, and can block on
      // older Windows versions. The independent PTY reader keeps draining.
      std::thread::Builder::new()
        .name("ctmux-conpty-close".into())
        .spawn(move || drop(master))?;
    }
    Ok(())
  }

  fn append_output(self: &Arc<Self>, data: &[u8]) {
    let publication = self.shell_state_publisher.begin();
    let mut state = lock(&self.state);
    let (appended, shell_state) = state.append_output(data, self.checkpoint_interval_bytes);
    self.publish_status(&mut state);
    let query = std::mem::take(&mut state.program_status.query);
    drop(state);
    if appended {
      let _ignored = self.events.send(SessionEvent::Output);
      self.notify_workspace_change();
    }
    if let Some(shell_state) = shell_state {
      publication.publish(shell_state);
    }
    drop(publication);
    if query {
      self.reply_program_status();
    }
  }

  // Coalesce probes within a read. Never wait for input capacity while
  // draining PTY output and never interleave a reply with an input write.
  #[cfg(unix)]
  fn reply_program_status(&self) {
    if let Ok(_writer) = self.writer.try_lock()
      && let Ok(master) = self.master.try_lock()
      && let Some(pty) = master.as_ref()
    {
      pty.try_reply(program_status::REPLY);
    }
  }

  #[cfg(windows)]
  fn reply_program_status(self: &Arc<Self>) {
    // ConPTY writes are blocking. Use a single lazy worker and bounded queue.
    let tx = self.program_status_reply.get_or_init(|| {
      let (tx, rx) = std::sync::mpsc::sync_channel(1);
      let terminal = Arc::downgrade(self);
      let _worker = std::thread::Builder::new()
        .name("ctmux-conpty-reply".into())
        .spawn(move || {
          while rx.recv().is_ok() {
            let Some(terminal) = terminal.upgrade() else {
              break;
            };
            let mut writer = lock(&terminal.writer);
            if writer
              .write_all(program_status::REPLY)
              .and_then(|()| writer.flush())
              .is_err()
            {
              break;
            }
          }
        });
      tx
    });
    let _ = tx.try_send(());
  }

  fn publish_ended(&self, exit_code: Option<u32>) {
    self
      .process_observation_enabled
      .store(false, Ordering::Release);
    #[cfg(unix)]
    self.shutdown_shell_reporter();
    let publication = self.shell_state_publisher.begin();
    let shell_state = {
      let mut terminal = lock(&self.state);
      let state = &mut *terminal;
      let expired = state
        .program_status
        .expire_active(&mut state.shell_state.program_status);
      self.publish_status(state);
      if !expired
        && terminal.shell_state.current_command_line.is_none()
        && terminal.shell_state.running_command.is_none()
        && terminal.shell_state.process.is_none()
        && terminal.shell_state.prompt_phase == PromptPhase::Unknown
      {
        None
      } else {
        terminal.shell_state.current_command_line = None;
        terminal.shell_state.command_line_redacted = false;
        terminal.shell_state.running_command = None;
        terminal.shell_state.running_command_redacted = false;
        terminal.shell_state.prompt_phase = PromptPhase::Unknown;
        terminal.shell_state.process = None;
        Some(revise_shell_state(&mut terminal))
      }
    };
    if let Some(shell_state) = shell_state {
      publication.publish(shell_state);
    }
    let mut lifecycle = lock(&self.lifecycle);
    if matches!(*lifecycle, SessionLifecycle::Ended { .. }) {
      return;
    }
    *lifecycle = SessionLifecycle::Ended { exit_code };
    let _ignored = self.events.send(SessionEvent::Ended { exit_code });
    drop(lifecycle);
    self.log_exit(exit_code);
  }

  #[cfg(unix)]
  fn apply_shell_report(&self, report: ShellReport) {
    let publication = self.shell_state_publisher.begin();
    let shell_state = {
      let mut terminal = lock(&self.state);
      let cwd = terminal.shell_state.cwd.clone();
      let shell_state = apply_shell_report_to_terminal(&mut terminal, report);
      self.publish_status(&mut terminal);
      if cwd != terminal.shell_state.cwd {
        self.notify_workspace_change();
      }
      shell_state
    };
    if let Some(shell_state) = shell_state {
      publication.publish(shell_state);
    }
  }

  pub(crate) fn process_observation_enabled(&self) -> bool {
    self.process_observation_enabled.load(Ordering::Acquire)
  }

  #[cfg(unix)]
  pub(crate) fn foreground_process_group(&self) -> Option<u32> {
    lock(&self.master)
      .as_ref()
      .and_then(UnixPty::foreground_pgid)
  }

  #[cfg(unix)]
  pub(crate) fn apply_process_observation(
    &self,
    observation: Option<ctmux_process_info::Snapshot>,
  ) {
    self
      .publish_observation(|terminal| apply_process_observation_to_terminal(terminal, observation));
  }

  fn publish_observation(&self, update: impl FnOnce(&mut TerminalState) -> Option<ShellState>) {
    let publication = self.shell_state_publisher.begin();
    if !self.process_observation_enabled() {
      return;
    }
    let shell_state = {
      let mut terminal = lock(&self.state);
      let cwd = terminal.shell_state.cwd.clone();
      let shell_state = update(&mut terminal);
      self.publish_status(&mut terminal);
      if cwd != terminal.shell_state.cwd {
        self.notify_workspace_change();
      }
      shell_state
    };
    if let Some(state) = shell_state {
      publication.publish(state);
    }
  }

  /// Emits a newer complete state snapshot after a connection transitions into
  /// command visibility. The underlying shell report is unchanged, but the
  /// revision keeps every attachment's state stream strictly monotonic.
  pub fn refresh_shell_state_for_visibility(&self) {
    let publication = self.shell_state_publisher.begin();
    let shell_state = {
      let mut terminal = lock(&self.state);
      if terminal.shell_state.current_command_line.is_none()
        && terminal.shell_state.running_command.is_none()
      {
        None
      } else {
        Some(revise_shell_state(&mut terminal))
      }
    };
    if let Some(shell_state) = shell_state {
      publication.publish(shell_state);
    }
  }

  #[cfg(unix)]
  fn shutdown_shell_reporter(&self) {
    let reporter = lock(&self.shell_reporter).take();
    if let Some(mut reporter) = reporter {
      let _ignored = reporter.shutdown();
    }
  }

  fn shell_state_for_visibility(
    &self,
    may_view_command_line: bool,
    may_view_running_command: bool,
  ) -> ShellState {
    lock(&self.state)
      .shell_state
      .clone()
      .filtered_for_visibility(may_view_command_line, may_view_running_command)
  }
}

#[derive(Clone)]
pub struct SessionManager {
  inner: Arc<SessionManagerInner>,
}

const MAX_MANAGED_RUNS: usize = 4096;

type ManagedSessions = HashMap<(Uuid, Uuid), ManagedRun>;

enum ManagedRun {
  Terminal(Arc<Terminal>),
  #[cfg(unix)]
  Ended {
    session_id: String,
    exit_code: Option<u32>,
  },
  Retired,
}

impl ManagedRun {
  fn info(&self) -> Option<ctmux_ipc::ManagedSessionInfo> {
    use ctmux_ipc::ManagedSessionInfo;

    match self {
      Self::Terminal(terminal) => {
        let lifecycle = lock(&terminal.lifecycle);
        let (running, exit_code) = match *lifecycle {
          SessionLifecycle::Running => (true, None),
          SessionLifecycle::Ended { exit_code } => (false, exit_code),
        };
        Some(ManagedSessionInfo {
          session_id: lock(&terminal.owner).session_id.clone(),
          running,
          exit_code,
        })
      }
      #[cfg(unix)]
      Self::Ended {
        session_id,
        exit_code,
      } => Some(ManagedSessionInfo {
        session_id: session_id.clone(),
        running: false,
        exit_code: *exit_code,
      }),
      Self::Retired => None,
    }
  }
}

struct SessionManagerInner {
  #[cfg(windows)]
  wsl: bool,
  instance_id: String,
  managed: Mutex<ManagedSessions>,
  registry: Mutex<SessionRegistry>,
  events: Mutex<Weak<events::Hub>>,
  #[cfg(unix)]
  runtime_directory: std::path::PathBuf,
  journal_capacity_bytes: usize,
  checkpoint_interval_bytes: usize,
  ever_had_session: AtomicBool,
  changed: Notify,
  workspace_tracking: AtomicBool,
  workspace_revision: AtomicU64,
  workspace_pending: AtomicBool,
  workspace_changed: Notify,
  process_monitor: Option<ProcessMonitor>,
}

impl SessionManagerInner {
  fn mark_workspace_dirty(&self) {
    if self.workspace_tracking.load(Ordering::Relaxed) {
      self.workspace_revision.fetch_add(1, Ordering::Release);
      if !self.workspace_pending.swap(true, Ordering::AcqRel) {
        self.workspace_changed.notify_one();
      }
    }
  }
}

/// A reporter starts before its child process, while the [`Terminal`] is only
/// complete after the PTY child and master endpoints have been created. Keep
/// the latest early report until the newly created session can own it.
#[derive(Default)]
#[cfg(unix)]
struct ShellReportTarget {
  session: Option<std::sync::Weak<Terminal>>,
  pending_report: Option<ShellReport>,
}

#[cfg(unix)]
fn start_shell_reporter(
  directory: &Path,
) -> Result<(Arc<Mutex<ShellReportTarget>>, ShellReporter), ShellReporterError> {
  let target = Arc::new(Mutex::new(ShellReportTarget::default()));
  let reporter_target = Arc::clone(&target);
  let reporter = ShellReporter::new(directory, move |report| {
    deliver_shell_report(&reporter_target, report);
  })?;
  Ok((target, reporter))
}

#[cfg(unix)]
fn deliver_shell_report(target: &Arc<Mutex<ShellReportTarget>>, report: ShellReport) {
  // Keep installation of the session target and delivery of the latest early
  // report in one serialized critical section. Otherwise a newer live report
  // could be applied before a pending startup report, then be overwritten by
  // that stale pending record.
  let mut target = lock(target);
  if let Some(session) = target.session.as_ref().and_then(std::sync::Weak::upgrade) {
    session.apply_shell_report(report);
  } else {
    target.pending_report = Some(report);
  }
}

#[cfg(unix)]
fn attach_shell_report_target(target: &Arc<Mutex<ShellReportTarget>>, session: &Arc<Terminal>) {
  let mut target = lock(target);
  target.session = Some(Arc::downgrade(session));
  let pending_report = target.pending_report.take();
  if let Some(report) = pending_report {
    session.apply_shell_report(report);
  }
}

struct SessionRegistry {
  held: HashMap<String, panes::HeldPane>,
  terminals: HashMap<String, Arc<Terminal>>,
  sessions: HashMap<String, Session>,
  pending_names: HashSet<String>,
  next_automatic_name: u64,
}

impl Default for SessionRegistry {
  fn default() -> Self {
    Self::new(HashMap::new(), HashMap::new(), None)
  }
}

impl SessionRegistry {
  fn new(
    sessions: HashMap<String, Session>,
    terminals: HashMap<String, Arc<Terminal>>,
    next_automatic_name: Option<u64>,
  ) -> Self {
    Self {
      sessions,
      terminals,
      held: HashMap::new(),
      pending_names: HashSet::new(),
      // Saved workspaces and handoffs can omit the counter or store null.
      // It only hints where to start looking. Live and pending names decide availability.
      next_automatic_name: next_automatic_name.unwrap_or(1),
    }
  }

  fn name_in_use(&self, name: &str) -> bool {
    self.pending_names.contains(name) || self.sessions.values().any(|session| session.name == name)
  }

  fn next_available_name(&mut self) -> String {
    loop {
      let sequence = self.next_automatic_name;
      self.next_automatic_name = sequence.checked_add(1).unwrap_or(1);
      let candidate = format!("session-{sequence}");
      if !self.name_in_use(&candidate) {
        return candidate;
      }
    }
  }
}

impl SessionManager {
  pub(crate) fn instance_id(&self) -> &str {
    &self.inner.instance_id
  }

  /// Unix uses the runtime directory for shell reports. Windows passes the
  /// account's named pipe so every pane starts in the same host environment.
  pub fn new(
    runtime_path: std::path::PathBuf,
    journal_capacity_bytes: usize,
    checkpoint_interval_bytes: usize,
  ) -> Self {
    Self::with_instance(
      runtime_path,
      journal_capacity_bytes,
      checkpoint_interval_bytes,
      Uuid::new_v4().to_string(),
      false,
    )
  }

  fn with_instance(
    runtime_path: std::path::PathBuf,
    journal_capacity_bytes: usize,
    checkpoint_interval_bytes: usize,
    instance_id: String,
    ever_had_session: bool,
  ) -> Self {
    Self {
      inner: Arc::new(SessionManagerInner {
        #[cfg(windows)]
        wsl: runtime_path.into_os_string() == ctmux_ipc::wsl_socket_path().as_os_str(),
        instance_id,
        managed: Mutex::new(HashMap::new()),
        registry: Mutex::new(SessionRegistry::default()),
        events: Mutex::default(),
        #[cfg(unix)]
        runtime_directory: runtime_path,
        journal_capacity_bytes,
        checkpoint_interval_bytes: checkpoint_interval_bytes.max(1),
        ever_had_session: AtomicBool::new(ever_had_session),
        changed: Notify::new(),
        workspace_tracking: AtomicBool::new(false),
        workspace_revision: AtomicU64::new(0),
        workspace_pending: AtomicBool::new(false),
        workspace_changed: Notify::new(),
        process_monitor: ProcessMonitor::new(),
      }),
    }
  }

  fn reserve_name(
    &self,
    requested_name: Option<String>,
  ) -> Result<NameReservation, SessionManagerError> {
    let mut registry = lock(&self.inner.registry);
    let name = match requested_name {
      Some(name) => {
        validate_session_name(&name).map_err(|message| SessionManagerError::InvalidName {
          message: message.into(),
        })?;
        if registry.name_in_use(&name) {
          return Err(SessionManagerError::AlreadyExists { name });
        }
        name
      }
      None => registry.next_available_name(),
    };
    registry.pending_names.insert(name.clone());
    Ok(NameReservation {
      manager: Arc::clone(&self.inner),
      name,
      active: true,
    })
  }

  pub fn create(
    &self,
    requested_name: Option<String>,
    command: Option<CommandSpec>,
    working_directory: Option<String>,
    terminal_size: TerminalSize,
  ) -> Result<Arc<Terminal>, SessionManagerError> {
    self.create_terminal(
      requested_name,
      command,
      working_directory,
      terminal_size,
      None,
      false,
    )
  }

  fn split_terminal_inner(
    &self,
    terminal_id: String,
    axis: ctmux_proto::SplitAxis,
    command: Option<CommandSpec>,
    working_directory: Option<String>,
    terminal_size: TerminalSize,
  ) -> Result<Arc<Terminal>, SessionManagerError> {
    let source = self.resolve(&terminal_id)?;
    let working_directory = working_directory.or_else(|| {
      // An explicit program on Local runs on Windows and can't inherit a
      // Linux path. The WSL profile carries its own --cd in its arguments.
      #[cfg(windows)]
      if source.wsl_profile && command.is_some() {
        return None;
      }
      source
        .shell_state_for_inspection()
        .cwd
        .or_else(|| source.initial_working_directory.clone())
    });
    #[cfg(windows)]
    let (command, working_directory) = if source.wsl_profile && command.is_none() {
      (Some(wsl_command(None, working_directory)), None)
    } else {
      (command, working_directory)
    };
    self.create_terminal(
      None,
      command,
      working_directory,
      terminal_size,
      Some((terminal_id, axis)),
      false,
    )
  }

  fn create_terminal_inner(
    &self,
    requested_name: Option<String>,
    command: Option<CommandSpec>,
    working_directory: Option<String>,
    terminal_size: TerminalSize,
    placement: Option<(String, ctmux_proto::SplitAxis)>,
    managed: bool,
  ) -> Result<Arc<Terminal>, SessionManagerError> {
    let session_id = Uuid::new_v4().to_string();
    if let Some((target_id, axis)) = &placement {
      lock(&self.inner.registry).plan_split(target_id, &session_id, *axis)?;
    }
    let reservation = self.reserve_name(requested_name)?;
    let name = reservation.name().to_owned();
    let creation = NewTerminal {
      initial_working_directory: working_directory,
      managed,
      owner: TerminalOwner {
        created_at_ms: unix_time_ms(),
        session_id: Uuid::new_v4().to_string(),
        view_id: Uuid::new_v4().to_string(),
        name: name.clone(),
      },
      id: session_id.clone(),
      name,
      created_at_ms: unix_time_ms(),
      process_observation_enabled: false,
    };
    let started = self.launch_terminal(creation, terminal_size, command, |size| {
      TerminalState::new(
        size,
        self.inner.journal_capacity_bytes,
        TERMINAL_HISTORY_CAPACITY_BYTES,
      )
    })?;
    let session = Arc::clone(&started.terminal);
    let committed = reservation.commit(session_id, Arc::clone(&session), placement);
    if committed.is_ok() {
      self.inner.ever_had_session.store(true, Ordering::Release);
      self.inner.changed.notify_one();
      session.notify_workspace_change();
    } else {
      let _ignored = session.kill();
    }
    started.start_workers(&self.inner)?;
    committed?;
    Ok(session)
  }

  fn launch_terminal(
    &self,
    mut creation: NewTerminal,
    terminal_size: TerminalSize,
    command: Option<CommandSpec>,
    initial_state: impl FnOnce(TerminalSize) -> TerminalState,
  ) -> Result<StartedTerminal, SessionManagerError> {
    #[cfg(unix)]
    let (shell_report_target, shell_reporter) =
      start_shell_reporter(&self.inner.runtime_directory)?;
    let directory = creation.initial_working_directory.clone();
    #[cfg(windows)]
    let (mut command, directory, wsl_profile) = if self.inner.wsl {
      (Some(wsl_command(command, directory)), None, false)
    } else if let Some(cwd) = command.as_ref().and_then(wsl::profile_directory) {
      creation.initial_working_directory = Some(cwd.to_owned());
      (command, None, true)
    } else {
      (command, directory, false)
    };
    #[cfg(windows)]
    let process_inspector =
      if (self.inner.wsl || wsl_profile) && self.inner.process_monitor.is_some() {
        command.as_mut().and_then(wsl::Inspector::attach)
      } else {
        None
      };
    let LaunchedPty {
      pty,
      #[cfg(unix)]
      process_inspector,
      reader,
      #[cfg(windows)]
      child,
      #[cfg(windows)]
      initial_output,
    } = launch_pty(
      &terminal_size,
      build_command(command, directory),
      #[cfg(unix)]
      shell_reporter,
    )?;
    creation.process_observation_enabled = process_inspector.is_some();
    let session = Arc::new(Terminal::new(
      &self.inner,
      creation,
      initial_state(terminal_size),
      pty,
      #[cfg(windows)]
      wsl_profile,
    ));

    #[cfg(windows)]
    if !initial_output.is_empty() {
      session.append_output(&initial_output);
    }
    #[cfg(unix)]
    attach_shell_report_target(&shell_report_target, &session);
    if let (Some(monitor), Some(inspector)) = (&self.inner.process_monitor, process_inspector) {
      monitor.register(inspector, &session);
    }

    Ok(StartedTerminal {
      terminal: session,
      reader,
      #[cfg(windows)]
      child,
    })
  }

  pub(crate) fn clear_managed(&self) {
    lock(&self.inner.managed).clear();
  }

  pub(crate) fn manage(
    &self,
    expected_instance: Option<&str>,
    task_id: &str,
    run_id: &str,
    operation: ctmux_ipc::ManagedOperation,
  ) -> Result<ctmux_ipc::LocalControlServerMessage, String> {
    use ctmux_ipc::{LocalControlServerMessage, ManagedOperation};
    use std::collections::hash_map::Entry;
    if expected_instance.is_some_and(|id| id != self.inner.instance_id) {
      return Err("ctmuxd instance changed".into());
    }
    let task_uuid = Uuid::parse_str(task_id).map_err(|error| error.to_string())?;
    let run_uuid = Uuid::parse_str(run_id).map_err(|error| error.to_string())?;
    if !matches!(operation, ManagedOperation::Status) && expected_instance.is_none() {
      return Err("mutations require a pinned ctmuxd instance".into());
    }
    let key = (task_uuid, run_uuid);
    let mut managed = lock(&self.inner.managed);
    if !managed.contains_key(&key)
      && !matches!(operation, ManagedOperation::Status)
      && managed.len() >= MAX_MANAGED_RUNS
    {
      return Err("managed run capacity reached; restart ctmuxd after stopping tasks".into());
    }
    match operation {
      ManagedOperation::Start {
        command,
        working_directory,
      } => match managed.entry(key) {
        Entry::Vacant(entry) => {
          let session = self
            .create_terminal(
              Some(format!("task-{}", run_uuid.simple())),
              Some(command),
              working_directory,
              TerminalSize::default(),
              None,
              true,
            )
            .map_err(|error| error.to_string())?;
          entry.insert(ManagedRun::Terminal(session));
        }
        Entry::Occupied(entry) if matches!(entry.get(), ManagedRun::Retired) => {
          return Err("this managed run has already been retired".into());
        }
        Entry::Occupied(_) => {}
      },
      ManagedOperation::Stop => match managed.entry(key) {
        Entry::Vacant(entry) => {
          entry.insert(ManagedRun::Retired);
        }
        Entry::Occupied(entry) => {
          if let ManagedRun::Terminal(session) = entry.get()
            && session.is_running()
          {
            session.kill().map_err(|error| error.to_string())?;
          }
        }
      },
      ManagedOperation::Release => {
        if let Some(ManagedRun::Terminal(session)) = managed.get(&key)
          && session.is_running()
        {
          return Err("stop a managed session before releasing its outcome".into());
        }
        managed.insert(key, ManagedRun::Retired);
        self.inner.changed.notify_one();
      }
      ManagedOperation::Status => {}
    }
    let session = managed.get(&key).and_then(ManagedRun::info);
    Ok(LocalControlServerMessage::ManagedSession {
      instance_id: self.inner.instance_id.clone(),
      session,
    })
  }

  pub fn list(&self) -> Vec<SessionInfo> {
    self
      .session_rows(false)
      .into_iter()
      .map(|row| row.session)
      .collect()
  }

  pub fn list_with_clients(&self) -> Vec<ctmux_proto::SessionUsage> {
    self.session_rows(true)
  }

  fn session_rows(&self, include_clients: bool) -> Vec<ctmux_proto::SessionUsage> {
    let registry = lock(&self.inner.registry);
    let mut sessions: Vec<_> = registry
      .sessions
      .values()
      .filter_map(|session| {
        registry
          .terminals
          .get(session.view.layout.first_terminal())
          .map(|terminal| ctmux_proto::SessionUsage {
            session: terminal.info(),
            clients: include_clients.then(|| presence::session_viewers(&registry, session)),
          })
      })
      .collect();
    sessions.sort_by(|left, right| {
      left
        .session
        .created_at_ms
        .cmp(&right.session.created_at_ms)
        .then_with(|| left.session.name.cmp(&right.session.name))
    });
    sessions
  }

  pub(crate) fn snapshot_for_cooperative_restart(&self) -> Vec<Arc<Terminal>> {
    let registry = lock(&self.inner.registry);
    registry
      .terminals
      .values()
      .chain(registry.held.values().map(|held| &held.terminal))
      .cloned()
      .collect()
  }

  /// Root selectors open the first terminal; terminal IDs address execution directly.
  pub fn resolve(&self, selector: &str) -> Result<Arc<Terminal>, SessionManagerError> {
    let registry = lock(&self.inner.registry);
    if let Some(terminal) = registry.terminals.get(selector) {
      return Ok(Arc::clone(terminal));
    }
    let session = registry.root(selector)?;
    registry
      .terminals
      .get(session.view.layout.first_terminal())
      .cloned()
      .ok_or_else(|| SessionManagerError::NotFound {
        selector: selector.into(),
      })
  }

  /// Write to a live terminal ID only. Never interpret a session selector as
  /// permission to send input to whichever pane happens to be first.
  pub(crate) fn send_pane(
    &self,
    id: &str,
    data: &[u8],
    if_idle: bool,
  ) -> Result<(), SessionManagerError> {
    let terminal = lock(&self.inner.registry)
      .terminals
      .get(id)
      .cloned()
      .ok_or(SessionManagerError::PaneUnavailable)?;

    // Match the attachment input lock order. Hold the lease lock through the
    // write so an idle check cannot race a claim, even during reconnect grace.
    // Expire any due loan first. A one-shot send is not owner activity:
    // it neither vetoes a handoff nor extends the borrower's idle timer.
    terminal.change_input(|leases, _| {
      if if_idle && leases.owner().is_some() {
        return Err(SessionManagerError::InputLeaseHeld);
      }
      let mut writer = lock(&terminal.writer);
      {
        // Revalidate after waiting for another write. A pane held for undo is
        // no longer live. Never hold the registry across blocking PTY I/O.
        let registry = lock(&self.inner.registry);
        if !registry
          .terminals
          .get(id)
          .is_some_and(|current| Arc::ptr_eq(current, &terminal))
          || !terminal.is_running()
          || registry
            .sessions
            .get(&lock(&terminal.owner).session_id)
            .is_none_or(|session| session.closing)
        {
          return Err(SessionManagerError::PaneUnavailable);
        }
      }
      writer
        .write_all(data)
        .and_then(|()| writer.flush())
        .map_err(SessionManagerError::PaneWrite)
    })
  }

  pub fn session_count(&self) -> usize {
    let managed = lock(&self.inner.managed);
    let registry = lock(&self.inner.registry);
    let retained = managed
      .values()
      .filter(|run| match run {
        ManagedRun::Terminal(session) => !registry.terminals.contains_key(&session.id),
        #[cfg(unix)]
        ManagedRun::Ended { .. } => true,
        ManagedRun::Retired => false,
      })
      .count();
    registry.terminals.len() + registry.held.len() + retained
  }

  pub fn ever_had_session(&self) -> bool {
    self.inner.ever_had_session.load(Ordering::Acquire)
  }

  pub async fn changed(&self) {
    self.inner.changed.notified().await;
  }

  pub(crate) fn enable_workspace_tracking(&self) {
    if !self.inner.workspace_tracking.swap(true, Ordering::AcqRel) {
      self.inner.mark_workspace_dirty();
    }
  }

  pub(crate) fn workspace_revision(&self) -> u64 {
    self.inner.workspace_revision.load(Ordering::Acquire)
  }

  pub(crate) async fn workspace_changed(&self) {
    self.inner.workspace_changed.notified().await;
    self.inner.workspace_pending.store(false, Ordering::Release);
  }
}

struct NameReservation {
  manager: Arc<SessionManagerInner>,
  name: String,
  active: bool,
}

impl NameReservation {
  fn name(&self) -> &str {
    &self.name
  }

  fn commit(
    mut self,
    session_id: String,
    session: Arc<Terminal>,
    placement: Option<(String, ctmux_proto::SplitAxis)>,
  ) -> Result<(), SessionManagerError> {
    let mut registry = lock(&self.manager.registry);
    registry.pending_names.remove(&self.name);
    if let Some((target_id, axis)) = placement {
      let (owner, layout) = registry.plan_split(&target_id, &session_id, axis)?;
      let root = registry
        .sessions
        .get_mut(&owner.session_id)
        .expect("terminal owner exists");
      root.view.layout = layout;
      root.view.zoomed_terminal_id = None;
      root.view.revision += 1;
      *lock(&session.owner) = owner.clone();
      registry.terminals.insert(session_id, session);
      registry.publish_event_view(&owner.session_id);
      registry
        .reflow_view(&owner.session_id)
        .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
      self.active = false;
      return Ok(());
    }
    let owner = lock(&session.owner).clone();
    registry.sessions.insert(
      owner.session_id.clone(),
      Session {
        id: owner.session_id.clone(),
        closing: false,
        name: self.name.clone(),
        view: View {
          id: owner.view_id,
          revision: 0,
          canvas_size: session.info().terminal_size,
          zoomed_terminal_id: None,
          leases: AttachmentLeaseRegistry::default(),
          layout: ctmux_proto::ViewLayout::Terminal {
            terminal_id: session_id.clone(),
          },
        },
      },
    );
    registry.terminals.insert(session_id, session);
    registry.publish_event_view(&owner.session_id);
    self.active = false;
    Ok(())
  }
}

impl Drop for NameReservation {
  fn drop(&mut self) {
    if self.active {
      lock(&self.manager.registry)
        .pending_names
        .remove(&self.name);
    }
  }
}

#[cfg(unix)]
fn start_session_workers(
  reader: UnixReader,
  session: &Arc<Terminal>,
  manager: &Arc<SessionManagerInner>,
) -> Result<(), SessionManagerError> {
  let manager = Arc::downgrade(manager);
  let result = spawn_unix_workers(reader, session, manager.clone());
  if result.is_err() {
    let exit_code = session.child.abort_start().ok().flatten();
    finish_terminal(session, &manager, exit_code);
  }
  result
}

#[cfg(unix)]
fn spawn_unix_workers(
  reader: UnixReader,
  session: &Arc<Terminal>,
  manager: Weak<SessionManagerInner>,
) -> Result<(), SessionManagerError> {
  // Start the waiter first. A failed spawn leaves no reader to keep the PTY
  // alive, and the caller still owns child cleanup if either thread fails.
  let (reader_ready, reader_thread) =
    std::sync::mpsc::channel::<std::thread::JoinHandle<std::io::Result<()>>>();
  let waiter_session = Arc::clone(session);
  let waiter = std::thread::Builder::new()
    .name(format!("ctmux-waiter-{}", &session.id[..8]))
    .spawn(move || {
      let Ok(reader_thread) = reader_thread.recv() else {
        return;
      };
      // An observation outside the gate can block indefinitely, but it never
      // consumes a child's exit status. The waiter must pass the gate before
      // reaping, so an acknowledged park leaves the status for the successor.
      let exit_code = loop {
        let observation = waiter_session.child.wait_for_exit();
        waiter_session.workers.begin_reap();
        match observation.and_then(|()| waiter_session.child.reap_child()) {
          Ok(Some(code)) => break Some(code),
          Ok(None) => {}
          Err(_) => break None,
        }
      };
      let _reader_result = reader_thread.join();
      finish_terminal(&waiter_session, &manager, exit_code);
    })
    .map_err(SessionManagerError::WaiterThread)?;

  let reader_session = Arc::clone(session);
  match std::thread::Builder::new()
    .name(format!("ctmux-reader-{}", &session.id[..8]))
    .spawn(move || reader.run(|bytes| reader_session.append_output(bytes)))
  {
    Ok(reader_thread) => reader_ready
      .send(reader_thread)
      .expect("waiter receives reader handle before waiting for child"),
    Err(error) => {
      drop(reader_ready);
      let _waiter_result = waiter.join();
      return Err(SessionManagerError::ReaderThread(error));
    }
  }
  Ok(())
}

#[cfg(windows)]
fn start_session_workers(
  mut child: Box<dyn portable_pty::Child + Send + Sync>,
  reader: Box<dyn Read + Send>,
  session: &Arc<Terminal>,
  manager: &Arc<SessionManagerInner>,
) -> Result<(), SessionManagerError> {
  let session_id = session.id.clone();
  let reader_session = Arc::clone(session);
  let reader_thread = std::thread::Builder::new()
    .name(format!("ctmux-reader-{}", &session_id[..8]))
    .spawn(move || read_pty(reader, &reader_session))
    .map_err(SessionManagerError::ReaderThread)?;

  let manager = Arc::downgrade(manager);
  let waiter_session = Arc::clone(session);
  std::thread::Builder::new()
    .name(format!("ctmux-waiter-{}", &session_id[..8]))
    .spawn(move || {
      let exit_code = child.wait().ok().map(|status| status.exit_code());
      // ConPTY keeps the output pipe open until the pseudoconsole closes.
      // Drop it on this waiter thread while the reader continues to drain.
      let master = lock(&waiter_session.master).take();
      drop(master);
      let _reader_result = reader_thread.join();
      finish_terminal(&waiter_session, &manager, exit_code);
    })
    .map_err(SessionManagerError::WaiterThread)?;

  Ok(())
}

fn finish_terminal(
  terminal: &Terminal,
  manager: &Weak<SessionManagerInner>,
  exit_code: Option<u32>,
) {
  terminal.publish_ended(exit_code);
  if let Some(manager) = manager.upgrade() {
    {
      let mut registry = lock(&manager.registry);
      if let Some(hub) = lock(&manager.events).upgrade() {
        hub.removed(
          &terminal.id,
          ctmux_proto::TerminalRemoval::Exited,
          exit_code,
        );
      }
      registry.held.remove(&terminal.id);
      registry.remove_terminal(&terminal.id);
    }
    manager.changed.notify_one();
    terminal.notify_workspace_change();
  }
}

#[derive(Debug, Error)]
pub enum SessionManagerError {
  #[error("invalid view operation: {0}")]
  InvalidView(String),
  #[error("invalid session name: {message}")]
  InvalidName { message: String },
  #[error("a session named '{name}' already exists")]
  AlreadyExists { name: String },
  #[error("session '{selector}' was not found")]
  NotFound { selector: String },
  #[error("no live pane with that terminal ID")]
  PaneUnavailable,
  #[error("the pane's input lease is held")]
  InputLeaseHeld,
  #[error("could not finish writing pane input: {0}")]
  PaneWrite(std::io::Error),
  #[error("pane undo ticket is invalid or expired")]
  PaneUndoUnavailable,
  #[error("could not create PTY: {0}")]
  Pty(String),
  #[error("could not spawn child process: {0}")]
  Spawn(String),
  #[error(transparent)]
  #[cfg(unix)]
  ShellReporter(#[from] ShellReporterError),
  #[error("could not start PTY reader thread: {0}")]
  ReaderThread(std::io::Error),
  #[error("could not start child waiter thread: {0}")]
  WaiterThread(std::io::Error),
}

#[derive(Debug, Error)]
pub enum SessionControlError {
  #[error("invalid view operation: {0}")]
  InvalidView(String),
  #[error("this attachment does not own the session input lease")]
  InputLeaseRequired,
  #[error("input was queued before the latest handoff")]
  StaleInput,
  #[error("this attachment does not own the session layout lease")]
  LayoutLeaseRequired,
  #[error("I/O error: {0}")]
  Io(#[from] std::io::Error),
  #[error("PTY error: {0}")]
  Pty(String),
}

#[derive(Debug, Error)]
pub enum PaneMoveError {
  #[error(transparent)]
  Control(#[from] SessionControlError),
  #[error(transparent)]
  Manager(#[from] SessionManagerError),
}

fn launch_pty(
  terminal_size: &TerminalSize,
  mut command: CommandBuilder,
  #[cfg(unix)] shell_reporter: ShellReporter,
) -> Result<LaunchedPty, SessionManagerError> {
  let pair = native_pty_system()
    .openpty(to_pty_size(terminal_size))
    .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
  #[cfg(unix)]
  let (master, writer, workers, reader) = {
    let master = UnixPty::from_master(pair.master.as_ref())
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    let writer = master
      .try_clone_writer()
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    let reader = master
      .try_clone_reader()
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    let (workers, reader) =
      UnixWorkers::new(reader).map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    (master, Box::new(writer), workers, reader)
  };
  command.env("TERM", "xterm-256color");
  #[cfg(unix)]
  command.env("CTMUX_SHELL_STATE_PIPE", shell_reporter.path());
  let child = pair
    .slave
    .spawn_command(command)
    .map_err(|error| SessionManagerError::Spawn(error.to_string()))?;
  // Capture the birth token while we still own the unreaped child handle.
  // Slow cwd and process tree work runs on the monitor's thread.
  #[cfg(unix)]
  let process_inspector = child
    .process_id()
    .and_then(|pid| ctmux_process_info::Inspector::new(pid).ok());
  #[cfg(windows)]
  let crate::conpty::PtyIo {
    reader,
    writer,
    initial_output,
  } = {
    let reader = pair
      .master
      .try_clone_reader()
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    let writer = pair
      .master
      .take_writer()
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?;
    crate::conpty::initialize(reader, writer)
      .map_err(|error| SessionManagerError::Pty(error.to_string()))?
  };
  #[cfg(unix)]
  let child = {
    let mut spawned = child;
    let owner = spawned
      .process_id()
      .ok_or_else(|| std::io::Error::other("PTY child has no process ID"))
      .and_then(UnixChild::new);
    match owner {
      Ok(owner) => owner,
      Err(error) => {
        if error.raw_os_error() != Some(rustix::io::Errno::CHILD.raw_os_error()) {
          let _ignored = spawned.kill();
        }
        let _ignored = spawned.wait();
        return Err(SessionManagerError::Spawn(error.to_string()));
      }
    }
  };
  drop(pair.slave);

  Ok(LaunchedPty {
    pty: TerminalPty {
      #[cfg(unix)]
      master,
      #[cfg(windows)]
      master: pair.master,
      writer,
      #[cfg(unix)]
      child,
      #[cfg(unix)]
      workers,
      #[cfg(unix)]
      shell_reporter: Some(shell_reporter),
    },
    #[cfg(unix)]
    process_inspector,
    reader,
    #[cfg(windows)]
    child,
    #[cfg(windows)]
    initial_output,
  })
}

#[cfg(any(windows, test))]
fn wsl_command(command: Option<CommandSpec>, directory: Option<String>) -> CommandSpec {
  let arguments = command
    .into_iter()
    .flat_map(|command| std::iter::once(command.program).chain(command.arguments));
  let mut argv = ctl_core::windows_shell::wsl_command(directory, arguments).into_iter();
  CommandSpec {
    program: argv.next().expect("WSL launcher"),
    arguments: argv.collect(),
  }
}

#[test]
fn wsl_panes_start_in_linux_home_and_preserve_structured_commands() {
  let shell = wsl_command(None, None);
  assert_eq!(shell.program, "wsl.exe");
  assert_eq!(shell.arguments, ["--cd", "~"]);
  let program = wsl_command(
    Some(CommandSpec {
      program: "/usr/bin/printf".into(),
      arguments: vec!["%s".into(), "a $value; b".into()],
    }),
    Some("/home/a b".into()),
  );
  assert_eq!(program.program, "wsl.exe");
  assert_eq!(
    program.arguments,
    [
      "--cd",
      "/home/a b",
      "--exec",
      "/usr/bin/printf",
      "%s",
      "a $value; b"
    ]
  );
}

fn build_command(
  command: Option<CommandSpec>,
  working_directory: Option<String>,
) -> CommandBuilder {
  let mut builder = if let Some(command) = command {
    let mut builder = CommandBuilder::new(command.program);
    builder.args(command.arguments);
    builder
  } else {
    CommandBuilder::new_default_prog()
  };
  if let Ok(directory) = ctl_core::paths::directory() {
    let bin = directory.join("bin");
    if bin.is_dir() {
      path::include_managed_clients(&mut builder, &bin);
    } else {
      path::include_managed_clients(&mut builder, &directory.join("current"));
    }
  }

  if let Some(working_directory) = working_directory {
    builder.cwd(working_directory);
  }
  builder
}

#[cfg(windows)]
fn read_pty(mut reader: Box<dyn Read + Send>, session: &Arc<Terminal>) {
  let mut buffer = vec![0_u8; 16 * 1024];
  loop {
    match reader.read(&mut buffer) {
      Ok(0) | Err(_) => return,
      Ok(bytes_read) => session.append_output(&buffer[..bytes_read]),
    }
  }
}

#[cfg(unix)]
fn apply_shell_report_to_terminal(
  terminal: &mut TerminalState,
  report: ShellReport,
) -> Option<ShellState> {
  let ShellReport {
    shell,
    cwd,
    prompt_phase,
    current_command_line,
    running_command,
  } = report;
  // A reporter may be buggy or malicious. The two active text forms are
  // phase-exclusive: never retain an editable buffer outside a prompt or a
  // running summary outside the running phase.
  let (current_command_line, running_command) = match prompt_phase {
    PromptPhase::AtPrompt | PromptPhase::Editing => (current_command_line, None),
    PromptPhase::Running => (None, running_command),
    PromptPhase::Unknown => (None, None),
  };

  let mut candidate = terminal.shell_state.clone();
  candidate.shell = shell;
  set_observed_cwd(&mut candidate, cwd.as_ref(), terminal.native_cwd.as_ref());
  candidate.prompt_phase = prompt_phase;
  candidate.command_line_redacted = false;
  candidate.current_command_line = current_command_line;
  candidate.running_command_redacted = false;
  candidate.running_command = running_command;
  if !candidate.has_valid_metadata() {
    return None;
  }
  if prompt_phase == PromptPhase::AtPrompt {
    terminal
      .program_status
      .expire_active(&mut candidate.program_status);
  }
  terminal.reported_cwd = cwd;
  if candidate == terminal.shell_state {
    return None;
  }

  terminal.shell_state = candidate;
  Some(revise_shell_state(terminal))
}

fn set_observed_cwd(state: &mut ShellState, reported: Option<&String>, native: Option<&String>) {
  let (cwd, source) = if let Some(cwd) = reported {
    (Some(cwd.clone()), Some(CwdSource::ShellIntegration))
  } else if let Some(cwd) = native {
    (Some(cwd.clone()), Some(CwdSource::Process))
  } else {
    (None, None)
  };
  state.cwd_display = cwd.as_deref().map(display_working_directory);
  state.cwd = cwd;
  state.cwd_source = source;
}

#[cfg(unix)]
fn apply_process_observation_to_terminal(
  terminal: &mut TerminalState,
  observation: Option<ctmux_process_info::Snapshot>,
) -> Option<ShellState> {
  let (native_cwd, process) = observation.map_or((None, None), |observation| {
    let cwd = observation
      .cwd
      .and_then(|path| path.into_os_string().into_string().ok());
    let foreground = match observation.foreground {
      ctmux_process_info::Foreground::Unknown => ForegroundProcess::Unknown,
      ctmux_process_info::Foreground::Shell => ForegroundProcess::Shell,
      ctmux_process_info::Foreground::Child(process) => ForegroundProcess::Child {
        pid: process.identity.pid,
        name: process.name,
      },
    };
    (
      cwd,
      Some(ShellProcessState {
        pid: observation.shell.identity.pid,
        name: observation.shell.name,
        foreground,
      }),
    )
  });
  apply_native_observation(terminal, native_cwd, process, None)
}

fn apply_native_observation(
  terminal: &mut TerminalState,
  native_cwd: Option<String>,
  process: Option<ShellProcessState>,
  display: Option<String>,
) -> Option<ShellState> {
  let mut candidate = terminal.shell_state.clone();
  let returned_to_shell = matches!(
    candidate.process.as_ref().map(|p| &p.foreground),
    Some(ForegroundProcess::Child { .. })
  ) && matches!(
    process.as_ref().map(|p| &p.foreground),
    Some(ForegroundProcess::Shell)
  );
  candidate.process = process;
  set_observed_cwd(
    &mut candidate,
    terminal.reported_cwd.as_ref(),
    native_cwd.as_ref(),
  );
  if display.is_some() && terminal.reported_cwd.is_none() {
    candidate.cwd_display = display;
  }
  if !candidate.has_valid_metadata() {
    return None;
  }
  if returned_to_shell {
    terminal
      .program_status
      .expire_active(&mut candidate.program_status);
  }
  terminal.native_cwd = native_cwd;
  if candidate == terminal.shell_state {
    return None;
  }
  terminal.shell_state = candidate;
  Some(revise_shell_state(terminal))
}

fn display_working_directory(cwd: &str) -> String {
  target_home_directory()
    .as_deref()
    .and_then(|home| abbreviate_home_directory(cwd, home))
    .unwrap_or_else(|| cwd.into())
}

fn target_home_directory() -> Option<std::ffi::OsString> {
  #[cfg(unix)]
  const HOME_ENVIRONMENT: &str = "HOME";
  #[cfg(windows)]
  const HOME_ENVIRONMENT: &str = "USERPROFILE";
  #[cfg(not(any(unix, windows)))]
  const HOME_ENVIRONMENT: &str = "HOME";

  std::env::var_os(HOME_ENVIRONMENT)
}

fn abbreviate_home_directory(path: &str, home: &OsStr) -> Option<String> {
  let path = Path::new(path);
  let home = Path::new(home);
  if home.as_os_str().is_empty() || path.is_absolute() != home.is_absolute() {
    return None;
  }

  let relative = path.strip_prefix(home).ok()?;
  if relative.as_os_str().is_empty() {
    return Some("~".into());
  }

  Path::new("~")
    .join(relative)
    .into_os_string()
    .into_string()
    .ok()
}

fn revise_shell_state(terminal: &mut TerminalState) -> ShellState {
  terminal.shell_state.revision = terminal
    .shell_state
    .revision
    .checked_add(1)
    .expect("shell-state revision exhausted");
  terminal.shell_state.observed_sequence = terminal.journal.next_sequence();
  terminal.shell_state.clone()
}

fn refresh_checkpoint_after_output(
  terminal: &mut TerminalState,
  previous_history_generation: u64,
  checkpoint_interval_bytes: u64,
) {
  let checkpoint_is_stale = terminal.journal.earliest_sequence() > terminal.checkpoint.sequence;
  let checkpoint_is_due = terminal
    .journal
    .next_sequence()
    .saturating_sub(terminal.checkpoint.sequence)
    >= checkpoint_interval_bytes;
  let history_was_cleared = previous_history_generation != terminal.history.generation;
  let primary_reflowed = terminal.primary_reflow_pending && !terminal.history_alternate_screen;
  let replacement_required = history_was_cleared || primary_reflowed;
  if replacement_required {
    // A reset or deferred primary-buffer reflow is another replacing
    // boundary even without a grid change.
    // Reuse the revision fence so delta-only resumes cannot retain stale
    // history after ED3/RIS at the same raw-output offset.
    terminal.geometry_revision = terminal
      .geometry_revision
      .checked_add(1)
      .expect("terminal replacement revision exhausted");
  }
  if checkpoint_is_stale || checkpoint_is_due || replacement_required {
    refresh_checkpoint(terminal);
  }
  if replacement_required {
    terminal.primary_reflow_pending &= terminal.history_alternate_screen;
    terminal.record_replacement_boundary();
  }
}

fn refresh_checkpoint(terminal: &mut TerminalState) {
  refresh_history(terminal);
  // AVT does not retain application mouse, paste, or keyboard modes. Restore
  // them before its dump, which ends with a potentially incomplete parser
  // prefix that must remain the final bytes of the checkpoint payload.
  let mut payload = terminal.input_modes.restore_keyboard_sequence();
  terminal.checkpoint_keyboard_prefix_bytes = payload.len();
  payload.push_str(&terminal.input_modes.restore_sequences());
  payload.push_str(&terminal.terminal.dump());
  terminal.checkpoint = TerminalCheckpoint {
    format: TERMINAL_CHECKPOINT_FORMAT.into(),
    format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
    sequence: terminal.journal.next_sequence(),
    terminal_size: terminal.terminal_size.clone(),
    payload: payload.into_bytes(),
    input_prefix: terminal.pending_input.clone(),
  };
  terminal.checkpoint_history = terminal.history.snapshot(terminal.checkpoint.sequence);
  terminal
    .checkpoint_history_rows
    .clone_from(&terminal.primary_history_rows);
  terminal.checkpoint_geometry_revision = terminal.geometry_revision;
}

fn refresh_history(terminal: &mut TerminalState) {
  if terminal.history_alternate_screen {
    // Captured primary rows can still have the previous width. Keep their
    // physical representation, but respect the current checkpoint's row cap
    // when alternate-screen resize reduces its retention budget.
    let limit = terminal_scrollback_rows(&terminal.terminal_size);
    if terminal.primary_history_rows.len() > limit {
      let evicted = terminal.primary_history_rows.len() - limit;
      let rows = terminal.primary_history_rows[evicted..].to_vec();
      PhysicalHistory::replace(&mut terminal.primary_history_rows, rows);
      terminal
        .history
        .replace(terminal.primary_history_rows.lines(), true);
    }
    return;
  }
  let history_rows = terminal
    .terminal
    .lines()
    .count()
    .saturating_sub(usize::from(terminal.terminal_size.rows));
  let retained_rows = history_rows.min(terminal_scrollback_rows(&terminal.terminal_size));
  // Count actual AVT evictions and any rows a smaller checkpoint budget
  // excludes after a resize. Filling the buffer alone loses no history.
  let source_truncated = terminal.durable_history.next_row != 0 || history_rows > retained_rows;
  let mut unwrapper = avt::util::TextUnwrapper::new();
  let rows: Vec<_> = terminal
    .terminal
    .lines()
    .skip(history_rows - retained_rows)
    .take(retained_rows)
    .map(|line| ctmux_core::history::capture_row(line, unwrapper.push(line).is_none()))
    .collect();
  PhysicalHistory::replace(&mut terminal.primary_history_rows, rows);
  terminal
    .history
    .replace(terminal.primary_history_rows.lines(), source_truncated);
}

/// Count current text without copying style spans or forcing a checkpoint.
/// Small output below the checkpoint interval still changes retained history.
fn retained_history_statistics(terminal: &mut TerminalState) -> u64 {
  let sequence = terminal.journal.next_sequence();
  if let Some(cached) = terminal.history_statistics
    && cached.sequence == sequence
    && cached.geometry_revision == terminal.geometry_revision
    && cached.history_generation == terminal.history.generation
  {
    return cached.retained_bytes;
  }
  let retained_bytes = if terminal.history_alternate_screen {
    terminal.primary_history_rows.retained_text_bytes()
  } else {
    let history_rows = terminal
      .terminal
      .lines()
      .count()
      .saturating_sub(usize::from(terminal.terminal_size.rows));
    let retained_rows = history_rows.min(terminal_scrollback_rows(&terminal.terminal_size));
    let mut unwrapper = avt::util::TextUnwrapper::new();
    terminal
      .terminal
      .lines()
      .skip(history_rows - retained_rows)
      .take(retained_rows)
      .filter_map(|line| unwrapper.push(line))
      .map(|line| line.trim_end().len() as u64 + 1)
      .fold(0_u64, u64::saturating_add)
  };
  terminal.history_statistics = Some(HistoryStatisticsCache {
    sequence,
    geometry_revision: terminal.geometry_revision,
    history_generation: terminal.history.generation,
    retained_bytes,
  });
  retained_bytes
}

fn terminal_emulator(terminal_size: &TerminalSize) -> avt::Vt {
  // ctmuxd owns a bounded authoritative scrollback in addition to its live
  // checkpoint. Raw output remains a short delta journal, not history state.
  avt::Vt::builder()
    .reflow_cursor_line(false)
    .size(
      usize::from(terminal_size.columns),
      usize::from(terminal_size.rows),
    )
    .scrollback_limit(terminal_scrollback_rows(terminal_size))
    .build()
}

fn terminal_scrollback_rows(terminal_size: &TerminalSize) -> usize {
  let columns = usize::from(terminal_size.columns).max(1);
  TERMINAL_SCROLLBACK_MAX_ROWS.min(TERMINAL_SCROLLBACK_MAX_CELLS / columns)
}

fn feed_terminal_output(terminal: &mut TerminalState, data: &[u8]) -> Option<TuiHint> {
  feed_terminal_bytes_inner(terminal, data)
}

#[cfg(all(test, unix))]
fn feed_terminal_bytes(terminal: &mut TerminalState, data: &[u8]) {
  let _ignored = feed_terminal_bytes_inner(terminal, data);
}

fn feed_terminal_bytes_inner(terminal: &mut TerminalState, data: &[u8]) -> Option<TuiHint> {
  terminal.history_statistics = None;
  let mut tui_hint = None;
  terminal.pending_input.extend_from_slice(data);

  loop {
    match std::str::from_utf8(&terminal.pending_input) {
      Ok(valid) => {
        let valid = valid.to_owned();
        tui_hint = feed_terminal_text(terminal, &valid).or(tui_hint);
        terminal.pending_input.clear();
        break;
      }
      Err(error) => {
        let valid_up_to = error.valid_up_to();
        if valid_up_to > 0 {
          let valid = String::from_utf8(terminal.pending_input[..valid_up_to].to_vec())
            .expect("valid UTF-8 prefix reported by std::str::from_utf8");
          tui_hint = feed_terminal_text(terminal, &valid).or(tui_hint);
          terminal.pending_input.drain(..valid_up_to);
          continue;
        }

        let Some(invalid_length) = error.error_len() else {
          break;
        };
        tui_hint = feed_terminal_character(terminal, '\u{fffd}').or(tui_hint);
        terminal.pending_input.drain(..invalid_length);
      }
    }
  }

  tui_hint
}

fn feed_terminal_text(terminal: &mut TerminalState, text: &str) -> Option<TuiHint> {
  let mut tui_hint = None;
  let gc_interval =
    (TERMINAL_FEED_CELL_BUDGET / usize::from(terminal.terminal_size.columns).max(1)).max(1);
  for (index, ch) in text.chars().enumerate() {
    tui_hint = feed_terminal_character(terminal, ch).or(tui_hint);
    if (index + 1).is_multiple_of(gc_interval) {
      terminal.collect_history_evictions();
    }
  }
  // `Vt::feed` deliberately defers dirty-line collection and scrollback GC;
  // LF-heavy batches can allocate a full row for each byte. Periodic empty
  // batches keep intermediate allocation bounded without changing the parser.
  terminal.collect_history_evictions();
  tui_hint
}

fn feed_terminal_character(terminal: &mut TerminalState, ch: char) -> Option<TuiHint> {
  use avt::parser::{EdScope, Function};

  terminal.input_modes.feed(ch);
  let mut encoded = [0; 4];
  let tui_hint = terminal
    .alternate_screen
    .observe(ch.encode_utf8(&mut encoded).as_bytes());
  let before = terminal.history_control_parser.state;
  if matches!(
    before,
    avt::parser::State::OscString | avt::parser::State::Escape
  ) || ch == '\u{9d}'
  {
    terminal
      .program_status
      .observe(before, ch, &mut terminal.shell_state.program_status);
  }
  let history_action = match terminal.history_control_parser.feed(ch) {
    Some(function @ (Function::Decset(_) | Function::Decrst(_))) => {
      // DecModes intentionally hides its mode slice. Execute the completed
      // function on a tiny public Terminal to follow AVT's actual buffer switch
      // semantics, including combined modes and the 47/1047 aliases.
      let mut probe = avt::terminal::Terminal::new((2, 1), Some(0));
      if terminal.history_alternate_screen {
        probe.execute(Function::Decset(
          vec![avt::parser::DecMode::AltScreenBuffer].into(),
        ));
      }
      probe.execute(function);
      let alternate = probe.active_buffer_type() == avt::terminal::BufferType::Alternate;
      if alternate && !terminal.history_alternate_screen {
        // Capture before this final control character switches away from the
        // primary buffer. Vt::lines() otherwise exposes alternate rows.
        terminal.collect_history_evictions();
        refresh_history(terminal);
      }
      terminal.history_alternate_screen = alternate;
      None
    }
    Some(Function::Ed(EdScope::SavedLines)) => Some(false),
    Some(Function::Ris) => {
      terminal
        .program_status
        .reset(&mut terminal.shell_state.program_status);
      Some(true)
    }
    _ => None,
  };
  terminal.terminal.feed(ch);

  let Some(terminal_already_reset) = history_action else {
    apply_pending_history_clear(terminal);
    return tui_hint;
  };
  terminal.history.clear();
  terminal.durable_history.clear();
  PhysicalHistory::replace(&mut terminal.primary_history_rows, Vec::new());
  if terminal_already_reset {
    terminal.history_alternate_screen = false;
    terminal.history_clear_pending = false;
    return terminal.alternate_screen.reset().or(tui_hint);
  }
  terminal.history_clear_pending = true;
  apply_pending_history_clear(terminal);
  tui_hint
}

fn apply_pending_history_clear(terminal: &mut TerminalState) {
  if !terminal.history_clear_pending || terminal.history_alternate_screen {
    return;
  }

  // AVT currently parses ED 3 but intentionally leaves saved lines intact.
  // Replaying its primary-screen dump into a fresh bounded emulator preserves
  // the live view and parser prefix while dropping only the old scrollback.
  let payload = terminal.terminal.dump();
  let mut replacement = terminal_emulator(&terminal.terminal_size);
  replacement.feed_str(&payload);
  terminal.terminal = replacement;
  terminal.history_clear_pending = false;
}

fn to_pty_size(size: &TerminalSize) -> PtySize {
  PtySize {
    rows: size.rows,
    cols: size.columns,
    pixel_width: size.pixel_width,
    pixel_height: size.pixel_height,
  }
}

fn unix_time_ms() -> u64 {
  let millis = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_millis();
  u64::try_from(millis).unwrap_or(u64::MAX)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex
    .lock()
    .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(all(test, unix))]
mod tests {
  mod lifecycle;
  mod subscriptions;
  use super::*;
  use ctmux_proto::TerminalHistoryRow;
  use std::sync::mpsc;
  use std::sync::{Arc, Barrier};
  use std::thread;

  #[cfg(unix)]
  struct PtyViewFixture {
    manager: SessionManager,
    terminals: Vec<Arc<Terminal>>,
    directory: std::path::PathBuf,
  }

  #[cfg(unix)]
  impl PtyViewFixture {
    fn new() -> Self {
      use std::os::unix::fs::PermissionsExt as _;
      let directory =
        std::env::temp_dir().join(format!("ctmux-resize-rollback-{}", Uuid::new_v4()));
      std::fs::create_dir(&directory).unwrap();
      std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
      let manager = SessionManager::new(directory.clone(), 64 * 1024, 4 * 1024);
      let mut fixture = Self {
        manager,
        terminals: Vec::new(),
        directory,
      };
      // Input checks must not end the fixture before later lease assertions.
      let command = CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), "while IFS= read -r line; do :; done".into()],
      };
      let root = fixture
        .manager
        .create(
          Some("rollback".into()),
          Some(command.clone()),
          None,
          TerminalSize::default(),
        )
        .unwrap();
      fixture.terminals.push(root.clone());
      let secondary = fixture
        .manager
        .split_terminal(
          root.id.clone(),
          ctmux_proto::SplitAxis::Horizontal,
          Some(command.clone()),
          None,
          TerminalSize::default(),
        )
        .unwrap();
      fixture.terminals.push(secondary.clone());
      let third = fixture
        .manager
        .split_terminal(
          secondary.id.clone(),
          ctmux_proto::SplitAxis::Vertical,
          Some(command),
          None,
          TerminalSize::default(),
        )
        .unwrap();
      fixture.terminals.push(third);
      fixture
    }
  }

  #[cfg(unix)]
  impl Drop for PtyViewFixture {
    fn drop(&mut self) {
      for terminal in &self.terminals {
        let _killed = terminal.kill();
      }
      let _removed = std::fs::remove_dir_all(&self.directory);
    }
  }

  #[test]
  fn history_statistics_include_hidden_panes_and_small_live_changes_without_checkpointing() {
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let session_id = root.info().session_id;
    assert_eq!(root.session_history_statistics().unwrap().retained_bytes, 0);
    let mut expected = 0_u64;
    for (index, pane) in fixture.terminals.iter().enumerate() {
      let checkpoint = lock(&pane.state).checkpoint.sequence;
      let rows = usize::from(pane.info().terminal_size.rows);
      let text = format!("pane{index}");
      pane.append_output(format!("{}live", format!("{text}\r\n").repeat(rows + 2)).as_bytes());
      // This output is much smaller than the 4KiB checkpoint interval.
      assert_eq!(lock(&pane.state).checkpoint.sequence, checkpoint);
      expected += (text.len() as u64 + 1) * 3;
      let statistics = pane.session_history_statistics().unwrap();
      assert_eq!(statistics.session_id, session_id);
      assert_eq!(statistics.retained_bytes, expected);
      assert_eq!(pane.session_history_statistics().unwrap(), statistics);
    }
    // Zoom hides other panes but does not release any of their retained history.
    let attachment = root.create_attachment(false, true);
    root
      .set_view_zoom_inner(&attachment.attachment_id, Some(root.id.clone()))
      .unwrap();
    assert_eq!(
      root.session_history_statistics().unwrap().retained_bytes,
      expected
    );
    let third = &fixture.terminals[2];
    let third_bytes = ("pane2".len() as u64 + 1) * 3;
    third.append_output(b"\x1b[3J");
    assert_eq!(
      root.session_history_statistics().unwrap().retained_bytes,
      expected - third_bytes
    );
  }

  #[cfg(unix)]
  #[test]
  fn session_rename_preserves_identity_layout_leases_and_updates_every_owner() {
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let attachment = root.create_attachment(true, true);
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    let root_info = root.info();
    let mut updates = fixture.terminals[1].subscribe_view();
    updates.borrow_and_update();
    let renamed = fixture
      .manager
      .rename(&before.session_id, "renamed".into())
      .unwrap();
    assert_eq!(renamed.session_id, root_info.session_id);
    assert_eq!(renamed.terminal_id, root_info.terminal_id);
    assert_eq!(renamed.view_id, root_info.view_id);
    assert_eq!(renamed.created_at_ms, root_info.created_at_ms);
    assert_eq!(renamed.terminal_size, root_info.terminal_size);
    assert_eq!(renamed.name, "renamed");
    let after = fixture.manager.view("renamed").unwrap();
    let mut expected = before.clone();
    expected.session_name = "renamed".into();
    expected.revision += 1;
    assert_eq!(after, expected);
    assert!(updates.has_changed().unwrap());
    assert_eq!(updates.borrow_and_update().as_ref(), Some(&after));
    for terminal in &fixture.terminals {
      assert_eq!(terminal.info().name, "renamed");
      assert!(matches!(
        *lock(&terminal.lifecycle),
        SessionLifecycle::Running
      ));
    }
    assert!(root.owns_input_lease(&attachment.attachment_id));
    assert!(
      root
        .layout_lease_status(&attachment.attachment_id)
        .owned_by_client
    );
    assert!(fixture.manager.view("rollback").is_err());
    assert_eq!(fixture.manager.list()[0].name, "renamed");
    assert!(matches!(
      fixture
        .manager
        .update_view(&before.session_id, before.revision, before.layout),
      Err(SessionManagerError::InvalidView(_))
    ));
    fixture
      .manager
      .rename(&before.session_id, "renamed".into())
      .unwrap();
    assert!(!updates.has_changed().unwrap());
    assert_eq!(fixture.manager.view("renamed").unwrap(), after);
  }

  #[cfg(unix)]
  #[test]
  fn session_rename_rejects_invalid_reserved_managed_and_closing_targets() {
    let mut fixture = PtyViewFixture::new();
    let root_id = fixture.terminals[0].info().session_id;
    for name in ["", "has spaces", "../invalid"] {
      assert!(matches!(
        fixture.manager.rename(&root_id, name.into()),
        Err(SessionManagerError::InvalidName { .. })
      ));
    }
    let too_long = "a".repeat(65);
    assert!(matches!(
      fixture.manager.rename(&root_id, too_long),
      Err(SessionManagerError::InvalidName { .. })
    ));
    let reserved = fixture
      .manager
      .reserve_name(Some("reserved".into()))
      .unwrap();
    assert!(matches!(
      fixture.manager.rename(&root_id, "reserved".into()),
      Err(SessionManagerError::AlreadyExists { .. })
    ));
    drop(reserved);
    let managed = fixture
      .manager
      .create_terminal(
        Some("managed".into()),
        Some(CommandSpec {
          program: "/bin/sh".into(),
          arguments: vec!["-c".into(), "IFS= read -r line".into()],
        }),
        None,
        TerminalSize::default(),
        None,
        true,
      )
      .unwrap();
    fixture.terminals.push(managed.clone());
    assert!(matches!(
      fixture.manager.rename(&root_id, "managed".into()),
      Err(SessionManagerError::AlreadyExists { .. })
    ));
    assert!(matches!(
      fixture
        .manager
        .rename(&managed.info().session_id, "renamed-task".into()),
      Err(SessionManagerError::InvalidView(_))
    ));
    assert!(matches!(
      fixture.manager.rename("missing", "new-name".into()),
      Err(SessionManagerError::NotFound { .. })
    ));
    fixture.manager.begin_termination(&root_id).unwrap();
    assert!(matches!(
      fixture.manager.rename(&root_id, "renamed".into()),
      Err(SessionManagerError::InvalidView(_))
    ));
    assert_eq!(
      fixture.manager.view(&root_id).unwrap().session_name,
      "rollback"
    );
  }

  #[cfg(unix)]
  #[test]
  fn failed_pane_reflow_restores_zoom_layout_revision_and_previous_pty_size() {
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let secondary = &fixture.terminals[1];
    let third = &fixture.terminals[2];
    let secondary_size = secondary.info().terminal_size;
    let attachment = root.create_attachment(true, true);
    root
      .set_view_zoom(&attachment.attachment_id, Some(root.id.clone()))
      .unwrap();
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    // Keep the live PTY handle outside its terminal so the child stays running,
    // but fail its geometry request after the first sibling has already resized.
    let master = lock(&third.master).take();
    let result = root.resize_pane(
      &attachment.attachment_id,
      &root.id,
      ctmux_proto::ResizeDirection::Right,
      5,
    );
    *lock(&third.master) = master;
    assert!(matches!(result, Err(SessionControlError::Pty(_))));
    assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
    assert_eq!(root.info().terminal_size, TerminalSize::default());
    assert_eq!(secondary.info().terminal_size, secondary_size);
    let master = lock(&third.master).take();
    let result = root.resize_divider(
      &attachment.attachment_id,
      &ctmux_proto::DividerResize {
        view_id: before.view_id.clone(),
        expected_revision: before.revision,
        split_path: Vec::new(),
        boundary: 0,
        position: 45,
      },
    );
    *lock(&third.master) = master;
    assert!(matches!(result, Err(SessionControlError::Pty(_))));
    assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
    assert_eq!(root.info().terminal_size, TerminalSize::default());
    assert_eq!(secondary.info().terminal_size, secondary_size);
    root
      .resize(
        &attachment.attachment_id,
        TerminalSize {
          columns: 100,
          ..TerminalSize::default()
        },
      )
      .unwrap();
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    let master = lock(&third.master).take();
    let result = root.set_view_zoom(&attachment.attachment_id, None);
    *lock(&third.master) = master;
    assert!(matches!(result, Err(SessionControlError::Pty(_))));
    assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
    assert_eq!(secondary.info().terminal_size, secondary_size);
  }

  fn pane_target(view: &ctmux_proto::ViewInfo, terminal: &str) -> ctmux_proto::PaneTarget {
    ctmux_proto::PaneTarget {
      session_id: view.session_id.clone(),
      view_id: view.view_id.clone(),
      expected_revision: view.revision,
      terminal_id: terminal.into(),
    }
  }

  #[test]
  fn attached_pane_moves_recheck_lease_and_observed_source_before_mutation() {
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let owner = root.create_attachment(true, true);
    let other = fixture.terminals[1].create_attachment(false, false);
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    let target = pane_target(&before, &fixture.terminals[2].id);
    for stale in [
      ctmux_proto::PaneTarget {
        session_id: "foreign".into(),
        ..target.clone()
      },
      ctmux_proto::PaneTarget {
        view_id: "foreign".into(),
        ..target.clone()
      },
      ctmux_proto::PaneTarget {
        expected_revision: before.revision + 1,
        ..target.clone()
      },
      ctmux_proto::PaneTarget {
        terminal_id: "foreign".into(),
        ..target.clone()
      },
    ] {
      assert!(matches!(
        root.swap_pane(&owner.attachment_id, &stale, true),
        Err(SessionControlError::InvalidView(_))
      ));
      assert!(matches!(
        root.break_pane(&owner.attachment_id, &stale, None),
        Err(PaneMoveError::Control(SessionControlError::InvalidView(_)))
      ));
      assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
    }
    assert!(matches!(
      root.swap_pane(&other.attachment_id, &target, true),
      Err(SessionControlError::LayoutLeaseRequired)
    ));
    root.release_lease(&owner.attachment_id, LeaseKind::Layout);
    fixture.terminals[1].acquire_lease(&other.attachment_id, LeaseKind::Layout);
    assert!(matches!(
      root.swap_pane(&owner.attachment_id, &target, false),
      Err(SessionControlError::LayoutLeaseRequired)
    ));
    assert!(matches!(
      root.break_pane(&owner.attachment_id, &target, None),
      Err(PaneMoveError::Control(
        SessionControlError::LayoutLeaseRequired
      ))
    ));
    assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
  }

  #[test]
  fn attached_swap_wraps_leaf_order_and_preserves_weighted_slots() {
    use super::topology::LayoutExt as _;
    fn swap(layout: &mut ctmux_proto::ViewLayout, left: &str, right: &str) {
      match layout {
        ctmux_proto::ViewLayout::Terminal { terminal_id } if terminal_id == left => {
          right.clone_into(terminal_id);
        }
        ctmux_proto::ViewLayout::Terminal { terminal_id } if terminal_id == right => {
          left.clone_into(terminal_id);
        }
        ctmux_proto::ViewLayout::Split { children, .. } => {
          for child in children {
            swap(child, left, right);
          }
        }
        ctmux_proto::ViewLayout::Layers { .. } => unreachable!("tiled fixture"),
        ctmux_proto::ViewLayout::Terminal { .. } => {}
      }
    }
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let owner = root.create_attachment(true, true);
    root
      .resize_pane(
        &owner.attachment_id,
        &root.id,
        ctmux_proto::ResizeDirection::Right,
        5,
      )
      .unwrap();
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    assert!(before.layout.has_weights());
    let target = pane_target(&before, &root.id);
    let swapped = root.swap_pane(&owner.attachment_id, &target, true).unwrap();
    let mut expected = before.layout.clone();
    let last = before.layout.terminal_ids().last().unwrap().clone();
    swap(&mut expected, &root.id, &last);
    assert_eq!(swapped.layout, expected);
    assert_eq!(swapped.revision, before.revision + 1);
    assert_eq!(swapped.session_id, before.session_id);
    for pane in &swapped.panes {
      let terminal = fixture.manager.resolve(&pane.terminal_id).unwrap();
      assert_eq!(terminal.info().terminal_size.columns, pane.columns);
      assert_eq!(terminal.info().terminal_size.rows, pane.rows);
    }
    let restored = root
      .swap_pane(
        &owner.attachment_id,
        &pane_target(&swapped, &root.id),
        false,
      )
      .unwrap();
    assert_eq!(restored.layout, before.layout);
    assert!(root.owns_input_lease(&owner.attachment_id));
  }

  #[tokio::test]
  async fn borrowed_input_survives_hot_reload_with_its_lender_revision_and_deadline() {
    use attachment_checkpoint::AttachmentCheckpoint;
    use ctmux_proto::{BorrowTimeout, InputDecision, InputRequest};

    let fixture = PtyViewFixture::new();
    let source = &fixture.terminals[1];
    let lender = source.create_attachment(true, false);
    let borrower = source.create_attachment(false, false);
    for participant in [&lender, &borrower] {
      source.mark_attached(&participant.attachment_token, participant.generation);
    }
    let request = InputRequest::Borrow {
      timeout: BorrowTimeout::IdleMs(10000),
    };
    let requested = source
      .input_action(
        &borrower.attachment_token,
        borrower.generation,
        InputAction::Request {
          request,
          expected_revision: 0,
        },
      )
      .unwrap();
    let request_id = requested.input_control.unwrap().pending.unwrap().request_id;
    let granted = source
      .input_action(
        &lender.attachment_token,
        lender.generation,
        InputAction::Respond {
          request_id,
          decision: InputDecision::Allow,
        },
      )
      .unwrap();
    let deadline = lock(&source.leases).loan.as_ref().unwrap().deadline;
    let grace = Instant::now() + std::time::Duration::from_secs(30);
    for participant in [&lender, &borrower] {
      assert!(source.suspend_attachment_inner(
        &participant.attachment_token,
        participant.generation,
        grace
      ));
    }
    let checkpoint = AttachmentCheckpoint::capture(source).unwrap();
    let encoded = serde_json::to_vec(&checkpoint).unwrap();
    let checkpoint: AttachmentCheckpoint = serde_json::from_slice(&encoded).unwrap();
    let restored = &fixture.terminals[2];
    assert_eq!(checkpoint.restore(restored).unwrap(), Vec::<String>::new());
    restored.rearm_attachment_deadlines();
    let resumed = restored
      .resume_attachment(&borrower.attachment_token)
      .unwrap();
    assert!(resumed.leases.input.owned_by_client);
    assert_eq!(
      resumed.leases.input.input_revision(),
      granted.input_revision()
    );
    let restored_deadline = lock(&restored.leases).loan.as_ref().unwrap().deadline;
    let tolerance = std::time::Duration::from_millis(10);
    assert!((deadline - tolerance..=deadline + tolerance).contains(&restored_deadline));
    let original = restored
      .resume_attachment(&lender.attachment_token)
      .unwrap();
    assert!(
      original
        .leases
        .input
        .input_control
        .unwrap()
        .borrowed
        .unwrap()
        .lent_by_client
    );
    restored.release_lease(&resumed.attachment_id, LeaseKind::Input);
    let status = restored.take_input_update(&original.attachment_id);
    assert!(status.owned_by_client && status.input_revision() > granted.input_revision());
  }

  #[test]
  fn suspended_attachment_checkpoint_keeps_identity_and_fences_stale_cleanup() {
    use attachment_checkpoint::AttachmentCheckpoint;

    let fixture = PtyViewFixture::new();
    let terminal = &fixture.terminals[1];
    let identity = ctl_core::presence::ClientIdentity {
      instance_id: "handoff-fixture".into(),
      device_name: None,
      client_name: "fixture-client".into(),
      client_version: "1".into(),
    };
    let attachment = terminal
      .create_peer_attachment(
        true,
        true,
        presence::AttachmentPeer::Process(identity.clone()),
      )
      .unwrap();
    assert!(AttachmentCheckpoint::capture(terminal).is_err());
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    let token = &attachment.attachment_token;
    let generation = attachment.generation;
    assert!(terminal.suspend_attachment_inner(token, generation, deadline));
    assert!(!terminal.suspend_attachment_inner(token, generation, deadline));
    assert!(!terminal.expire_attachment_inner(token, generation));

    let checkpoint = AttachmentCheckpoint::capture(terminal).unwrap();
    assert_eq!(
      checkpoint.attachment_ids().collect::<Vec<_>>(),
      [attachment.attachment_id.as_str()]
    );
    let encoded = serde_json::to_vec(&checkpoint).unwrap();
    let checkpoint: AttachmentCheckpoint = serde_json::from_slice(&encoded).unwrap();
    checkpoint.validate().unwrap();
    assert!(terminal.close_attachment_inner(token, generation));
    assert_eq!(checkpoint.restore(terminal).unwrap(), Vec::<String>::new());
    {
      let records = lock(&terminal.attachments);
      let saved = &records[token];
      assert!(matches!(&saved.peer, presence::AttachmentPeer::Process(peer) if peer == &identity));
      assert!(saved.reconnect_deadline.unwrap() <= deadline + std::time::Duration::from_millis(1));
    }
    // The graph checkpoint restores view owners independently of pane input.
    assert!(
      terminal
        .acquire_lease(&attachment.attachment_id, LeaseKind::Layout)
        .owned_by_client
    );

    let resumed = terminal.resume_attachment(token).unwrap();
    assert_eq!(resumed.attachment_id, attachment.attachment_id);
    assert_eq!(resumed.attachment_token, *token);
    assert_eq!(resumed.generation, generation + 1);
    assert_eq!(*resumed.superseded.borrow(), resumed.generation);
    assert!(resumed.leases.input.owned_by_client && resumed.leases.layout.owned_by_client);
    assert!(terminal.suspend_attachment_inner(token, resumed.generation, Instant::now()));
    assert!(!terminal.close_attachment_inner(token, generation));
    assert!(!terminal.expire_attachment_inner(token, generation));
    assert!(terminal.owns_input_lease(&resumed.attachment_id));
    assert!(
      terminal
        .layout_lease_status(&resumed.attachment_id)
        .owned_by_client
    );
    assert!(terminal.expire_attachment_inner(token, resumed.generation));
  }

  #[test]
  fn overdue_attachment_cannot_resume_and_loses_both_leases_on_rearm() {
    use attachment_checkpoint::AttachmentCheckpoint;

    let fixture = PtyViewFixture::new();
    let terminal = &fixture.terminals[1];
    let attachment = terminal.create_attachment(true, true);
    let token = &attachment.attachment_token;
    let generation = attachment.generation;
    assert!(terminal.suspend_attachment_inner(token, generation, Instant::now()));
    // An overdue token cannot be renewed even while its timer has yet to run.
    assert!(terminal.resume_attachment(token).is_none());
    let checkpoint = AttachmentCheckpoint::capture(terminal).unwrap();

    terminal.rearm_attachment_deadlines();
    assert_eq!(
      checkpoint.restore(terminal).unwrap(),
      [attachment.attachment_id]
    );
    assert!(terminal.resume_attachment(token).is_none());
    let contender = fixture.terminals[0].create_attachment(false, true);
    assert!(contender.leases.layout.owned_by_client);
    let pane_contender = terminal.create_attachment(true, false);
    assert!(pane_contender.leases.input.owned_by_client);
  }

  #[test]
  fn attached_break_preserves_input_attachment_token_and_publishes_both_views() {
    let fixture = PtyViewFixture::new();
    let moved = &fixture.terminals[0];
    let owner = moved.create_attachment(true, true);
    let before = fixture.manager.view(&moved.info().session_id).unwrap();
    let mut source_updates = fixture.terminals[1].subscribe_view();
    let mut moved_updates = moved.subscribe_view();
    source_updates.borrow_and_update();
    moved_updates.borrow_and_update();
    let sequence = moved.info().next_sequence;
    let (promoted, source) = moved
      .break_pane(
        &owner.attachment_id,
        &pane_target(&before, &moved.id),
        Some("moved".into()),
      )
      .unwrap();
    assert_ne!(promoted.session_id, before.session_id);
    assert_eq!(promoted.session_name, "moved");
    assert_eq!(promoted.revision, 0);
    assert_eq!(promoted.terminals.len(), 1);
    assert_eq!(promoted.terminals[0].terminal_id, moved.id);
    assert_eq!(moved.info().session_id, promoted.session_id);
    assert!(moved.info().next_sequence >= sequence);
    assert_eq!(source.session_id, before.session_id);
    assert_eq!(source.revision, before.revision + 1);
    assert!(
      !source
        .terminals
        .iter()
        .any(|terminal| terminal.terminal_id == moved.id)
    );
    assert_eq!(moved_updates.borrow_and_update().as_ref(), Some(&promoted));
    assert_eq!(source_updates.borrow_and_update().as_ref(), Some(&source));
    assert!(moved.owns_input_lease(&owner.attachment_id));
    assert_eq!(
      moved.layout_lease_status(&owner.attachment_id),
      LeaseStatus::default()
    );
    let resumed = moved
      .resume_attachment(&owner.attachment_token)
      .expect("same live token");
    assert_eq!(resumed.attachment_id, owner.attachment_id);
    assert_eq!(resumed.attachment_token, owner.attachment_token);
    assert!(resumed.leases.input.owned_by_client);
    assert!(!resumed.leases.layout.held);
    moved
      .write_input(&resumed.attachment_id, b"still-owned\n")
      .unwrap();
    assert!(
      moved
        .acquire_lease(&resumed.attachment_id, LeaseKind::Layout)
        .owned_by_client
    );
    assert!(
      !fixture.terminals[1]
        .layout_lease_status(&resumed.attachment_id)
        .held
    );
  }

  #[test]
  fn attached_moves_restore_weighted_layout_zoom_and_geometry_when_reflow_fails() {
    let fixture = PtyViewFixture::new();
    let root = &fixture.terminals[0];
    let failed = &fixture.terminals[2];
    let owner = root.create_attachment(true, true);
    root
      .resize_pane(
        &owner.attachment_id,
        &root.id,
        ctmux_proto::ResizeDirection::Right,
        5,
      )
      .unwrap();
    root
      .set_view_zoom(&owner.attachment_id, Some(root.id.clone()))
      .unwrap();
    let before = fixture.manager.view(&root.info().session_id).unwrap();
    let sizes: Vec<_> = fixture
      .terminals
      .iter()
      .map(|terminal| terminal.info().terminal_size)
      .collect();
    let master = lock(&failed.master).take();
    let swap = root.swap_pane(&owner.attachment_id, &pane_target(&before, &root.id), true);
    let breakout = root.break_pane(
      &owner.attachment_id,
      &pane_target(&before, &root.id),
      Some("atomic-breakout".into()),
    );
    *lock(&failed.master) = master;
    assert!(matches!(swap, Err(SessionControlError::Pty(_))));
    assert!(
      matches!(
        breakout,
        Err(PaneMoveError::Control(SessionControlError::Pty(_)))
      ),
      "{breakout:?}"
    );
    assert_eq!(fixture.manager.view(&before.session_id).unwrap(), before);
    assert_eq!(root.info().session_id, before.session_id);
    assert!(
      root
        .layout_lease_status(&owner.attachment_id)
        .owned_by_client
    );
    assert!(root.owns_input_lease(&owner.attachment_id));
    assert!(matches!(
      fixture.manager.view("atomic-breakout"),
      Err(SessionManagerError::NotFound { .. })
    ));
    for (terminal, size) in fixture.terminals.iter().zip(sizes) {
      assert_eq!(terminal.info().terminal_size, size);
    }
  }

  #[test]
  fn failed_topology_reflow_notifies_current_layout_ownership() {
    let fixture = PtyViewFixture::new();
    let moved = &fixture.terminals[0];
    let remaining = &fixture.terminals[1];
    let failed = &fixture.terminals[2];
    let original_session = moved.info().session_id;
    let owner = moved.create_attachment(true, true);
    let observer = remaining.create_attachment(false, false);
    let mut old_view_updates = remaining.subscribe_view();
    let mut old_lease_updates = remaining.subscribe_layout_leases();
    old_view_updates.borrow_and_update();
    old_lease_updates.borrow_and_update();

    // Promotion changes ownership even when resizing the surviving view fails.
    let master = lock(&failed.master).take();
    let promoted = fixture
      .manager
      .promote_terminal(&moved.id, Some("moved".into()))
      .unwrap();
    *lock(&failed.master) = master;
    assert!(!old_view_updates.has_changed().unwrap());
    assert!(old_lease_updates.has_changed().unwrap());
    assert_eq!(
      remaining.layout_lease_status(&observer.attachment_id),
      LeaseStatus::default()
    );
    assert_eq!(
      moved.layout_lease_status(&owner.attachment_id),
      LeaseStatus::default()
    );

    assert!(
      moved
        .acquire_lease(&owner.attachment_id, LeaseKind::Layout)
        .owned_by_client
    );
    assert!(
      remaining
        .acquire_lease(&observer.attachment_id, LeaseKind::Layout)
        .owned_by_client
    );
    let mut moved_view_updates = moved.subscribe_view();
    let mut moved_lease_updates = moved.subscribe_layout_leases();
    moved_view_updates.borrow_and_update();
    moved_lease_updates.borrow_and_update();

    // The source registry is discarded before destination PTY reflow. Its
    // former owner must learn that the destination's owner now controls it.
    let master = lock(&failed.master).take();
    let merged = fixture
      .manager
      .merge_sessions(&promoted.session_id, &original_session);
    *lock(&failed.master) = master;
    assert!(matches!(merged, Err(SessionManagerError::Pty(_))));
    assert_eq!(moved.info().session_id, original_session);
    assert!(!moved_view_updates.has_changed().unwrap());
    assert!(moved_lease_updates.has_changed().unwrap());
    assert_eq!(
      moved.layout_lease_status(&owner.attachment_id),
      LeaseStatus {
        held: true,
        owned_by_client: false,
        input_control: None,
      }
    );
    assert!(
      remaining
        .layout_lease_status(&observer.attachment_id)
        .owned_by_client
    );
  }

  #[test]
  fn automatic_names_are_monotonic_and_safe_under_concurrent_reservations() {
    const AUTOMATIC_RESERVATIONS: u64 = 16;

    let manager = SessionManager::new(std::path::PathBuf::new(), 1, 1);
    let explicit = manager
      .reserve_name(Some("session-7".into()))
      .expect("the explicit name should be reserved");
    let barrier = Arc::new(Barrier::new(
      usize::try_from(AUTOMATIC_RESERVATIONS).expect("test count fits in usize") + 1,
    ));
    let mut handles = Vec::new();

    for _ in 0..AUTOMATIC_RESERVATIONS {
      let manager = manager.clone();
      let barrier = Arc::clone(&barrier);
      handles.push(thread::spawn(move || {
        let reservation = manager
          .reserve_name(None)
          .expect("automatic names should remain available");
        barrier.wait();
        reservation
      }));
    }

    barrier.wait();
    let names: HashSet<_> = handles
      .into_iter()
      .map(|handle| {
        let reservation = handle
          .join()
          .expect("name reservation thread should complete");
        reservation.name().to_owned()
      })
      .collect();
    let expected: HashSet<_> = (1..=AUTOMATIC_RESERVATIONS + 1)
      .filter(|sequence| *sequence != 7)
      .map(|sequence| format!("session-{sequence}"))
      .collect();
    assert_eq!(names, expected);

    drop(explicit);
    let next = manager
      .reserve_name(None)
      .expect("released names must not rewind the automatic sequence");
    assert_eq!(next.name(), "session-18");
  }

  #[test]
  fn automatic_names_wrap_and_skip_live_and_pending_names() {
    let fixture = PtyViewFixture::new();
    let manager = &fixture.manager;
    manager.rename("rollback", "session-1".into()).unwrap();
    let _pending = manager.reserve_name(Some("session-2".into())).unwrap();
    lock(&manager.inner.registry).next_automatic_name = u64::MAX;

    let last = manager.reserve_name(None).unwrap();
    assert_eq!(last.name(), format!("session-{}", u64::MAX));
    assert_eq!(lock(&manager.inner.registry).next_automatic_name, 1);
    assert_eq!(manager.reserve_name(None).unwrap().name(), "session-3");
  }

  #[test]
  fn checkpoint_preserves_a_partial_escape_sequence() {
    let mut source = terminal_state();
    feed_terminal_bytes(&mut source, b"\x1b[");
    refresh_checkpoint(&mut source);
    let checkpoint = source.checkpoint.clone();

    feed_terminal_bytes(&mut source, b"2J\x1b[Hcheckpoint");
    let mut restored = terminal_state_from_checkpoint(checkpoint);
    feed_terminal_bytes(&mut restored, b"2J\x1b[Hcheckpoint");

    assert_eq!(source.terminal.text(), restored.terminal.text());
    assert!(restored.terminal.text().join("\n").contains("checkpoint"));
  }

  #[test]
  fn checkpoint_preserves_application_input_modes_and_partial_mode_sequence() {
    let mut source = terminal_state();
    feed_terminal_bytes(&mut source, b"ready\x1b[?1002;2004h\x1b[?1006");
    refresh_checkpoint(&mut source);
    let checkpoint = source.checkpoint.clone();
    let mut restored = terminal_state_from_checkpoint(checkpoint);
    assert_eq!(restored.terminal.dump(), source.terminal.dump());
    assert_eq!(restored.input_modes.mouse(), source.input_modes.mouse());
    assert!(restored.input_modes.bracketed_paste());

    // AVT encodes the partial CSI as a C1 control in its dump. The restored
    // mode observer must finish the same sequence when its final byte arrives.
    feed_terminal_bytes(&mut source, b"h\r\nnext");
    feed_terminal_bytes(&mut restored, b"h\r\nnext");
    assert_eq!(restored.terminal.dump(), source.terminal.dump());
    assert_eq!(restored.input_modes.mouse(), source.input_modes.mouse());
    assert!(restored.input_modes.bracketed_paste());

    feed_terminal_bytes(&mut source, b"\x1b[?1002;1006;2004l");
    refresh_checkpoint(&mut source);
    let restored = terminal_state_from_checkpoint(source.checkpoint.clone());
    assert_eq!(restored.input_modes.mouse(), source.input_modes.mouse());
    assert!(!restored.input_modes.mouse().enabled());
    assert!(!restored.input_modes.bracketed_paste());
  }

  #[test]
  fn checkpoint_restores_keyboard_mode_before_a_partial_mode_change() {
    use ctmux_core::mouse::ModifyOtherKeys;
    let mut source = terminal_state();
    feed_terminal_bytes(&mut source, b"ready\x1b[>4;2m\x1b[?1002;2004h\x1b[>4;1");
    refresh_checkpoint(&mut source);
    let checkpoint = source.checkpoint.clone();
    let prefix_bytes = source.checkpoint_keyboard_prefix_bytes;
    assert_eq!(&checkpoint.payload[..prefix_bytes], b"\x1b[>4;2m");
    let mut restored = terminal_state_from_checkpoint(checkpoint.clone());
    assert_eq!(
      restored.input_modes.modify_other_keys(),
      ModifyOtherKeys::Mode2
    );
    assert_eq!(restored.terminal.dump(), source.terminal.dump());

    // Older contracts remove only the captured preamble. The mouse/paste
    // modes and AVT's incomplete CSI must remain byte-for-byte unchanged.
    let mut legacy_checkpoint = checkpoint;
    legacy_checkpoint.payload.drain(..prefix_bytes);
    let mut legacy = terminal_state_from_checkpoint(legacy_checkpoint);
    assert_eq!(legacy.input_modes.modify_other_keys(), ModifyOtherKeys::Off);
    assert_eq!(legacy.input_modes.mouse(), source.input_modes.mouse());
    assert!(legacy.input_modes.bracketed_paste());
    assert_eq!(legacy.terminal.dump(), source.terminal.dump());

    for state in [&mut source, &mut restored, &mut legacy] {
      feed_terminal_bytes(state, b"m\r\nnext");
      assert_eq!(
        state.input_modes.modify_other_keys(),
        ModifyOtherKeys::Mode1
      );
    }
    assert_eq!(restored.terminal.dump(), source.terminal.dump());
    assert_eq!(legacy.terminal.dump(), source.terminal.dump());
    feed_terminal_bytes(&mut source, b"\x1b[>4n");
    refresh_checkpoint(&mut source);
    assert_eq!(
      &source.checkpoint.payload[..source.checkpoint_keyboard_prefix_bytes],
      b"\x1b[>4;0m"
    );
    assert_eq!(
      terminal_state_from_checkpoint(source.checkpoint.clone())
        .input_modes
        .modify_other_keys(),
      ModifyOtherKeys::Off
    );
  }

  #[test]
  fn delivery_uses_the_keyboard_preamble_from_its_geometry_checkpoint() {
    let fixture = PtyViewFixture::new();
    let terminal = &fixture.terminals[0];
    let (captured, prefix_bytes, current_sequence) = {
      let mut state = lock(&terminal.state);
      let generation = state.history.generation;
      let data = b"\x1b[>4;2m\x1b[3J";
      feed_terminal_bytes(&mut state, data);
      state.journal.append(data);
      refresh_checkpoint_after_output(&mut state, generation, u64::MAX);
      let captured = state
        .last_geometry_checkpoint
        .as_ref()
        .unwrap()
        .checkpoint
        .clone();
      let prefix_bytes = state
        .last_geometry_checkpoint
        .as_ref()
        .unwrap()
        .checkpoint_keyboard_prefix_bytes;
      let later = b"\x1b[>4;0m";
      feed_terminal_bytes(&mut state, later);
      state.journal.append(later);
      refresh_checkpoint(&mut state);
      assert_eq!(
        &state.checkpoint.payload[..state.checkpoint_keyboard_prefix_bytes],
        later
      );
      (captured, prefix_bytes, state.journal.next_sequence())
    };
    assert_eq!(terminal.pending_output_bytes(0, None), None);
    assert_eq!(
      terminal.pending_output_bytes(captured.sequence, Some(u64::MAX)),
      Some(current_sequence - captured.sequence)
    );
    assert!(terminal.read_delivery(0, None, 3, false).unwrap().is_none());
    let Some(LiveDelivery::Checkpoint(snapshot)) =
      terminal.read_delivery(0, None, 3, true).unwrap()
    else {
      panic!("a delivery before the geometry boundary should replace the checkpoint");
    };
    assert_eq!(snapshot.checkpoint.as_ref(), Some(&captured));
    assert_eq!(snapshot.checkpoint_keyboard_prefix_bytes, prefix_bytes);
    assert_eq!(&captured.payload[..prefix_bytes], b"\x1b[>4;2m");
    let Some(LiveDelivery::Output(frame)) = terminal
      .read_delivery(
        captured.sequence,
        snapshot.checkpoint_geometry_revision,
        3,
        true,
      )
      .unwrap()
    else {
      panic!("delivery after the geometry checkpoint should resume with raw output");
    };
    assert_eq!(frame.sequence_start, captured.sequence);
    assert_eq!(frame.data, b"\x1b[>");
    let latest = terminal.fresh_snapshot().unwrap();
    let checkpoint = latest.checkpoint.unwrap();
    assert_eq!(
      &checkpoint.payload[..latest.checkpoint_keyboard_prefix_bytes],
      b"\x1b[>4;0m"
    );
    let resumed = terminal
      .snapshot_for_attach(Some(current_sequence))
      .unwrap();
    assert!(resumed.checkpoint.is_none());
    assert_eq!(resumed.checkpoint_keyboard_prefix_bytes, 0);
  }

  #[test]
  fn checkpoint_preserves_an_incomplete_utf8_character() {
    let mut source = terminal_state();
    feed_terminal_bytes(&mut source, &[0xe6]);
    refresh_checkpoint(&mut source);
    let checkpoint = source.checkpoint.clone();

    feed_terminal_bytes(&mut source, &[0x97, 0xa5]);
    let mut restored = terminal_state_from_checkpoint(checkpoint);
    feed_terminal_bytes(&mut restored, &[0x97, 0xa5]);

    assert_eq!(source.terminal.text(), restored.terminal.text());
    assert!(restored.terminal.text().join("\n").contains('日'));
  }

  #[test]
  fn checkpoint_parser_retains_bounded_scrollback_behind_the_live_view() {
    let mut terminal = terminal_state();
    let rows = usize::from(terminal.terminal_size.rows);

    for _ in 0..(rows + 10) {
      feed_terminal_bytes(&mut terminal, b"line\r\n");
    }

    assert_eq!(terminal.terminal.view().count(), rows);
    assert!(terminal.terminal.lines().count() > rows);
  }

  #[test]
  fn one_wide_output_batch_bounds_primary_rows_before_entering_alternate_screen() {
    let mut terminal = terminal_state_with_size(1000, 2, 1024);
    let limit = terminal_scrollback_rows(&terminal.terminal_size);
    let output = format!("{}\x1b[?1049hUI", "\r\n".repeat(limit * 2));

    feed_terminal_bytes(&mut terminal, output.as_bytes());
    assert!(terminal.history_alternate_screen);
    for ch in "\x1b[?1049l".chars() {
      let _hint = feed_terminal_character(&mut terminal, ch);
    }

    // Switching buffers does not collect the hidden primary buffer. Inspect it
    // before the next batch's final GC to catch intermediate unbounded growth.
    let row_budget = TERMINAL_FEED_CELL_BUDGET / usize::from(terminal.terminal_size.columns);
    assert!(terminal.terminal.lines().count() <= limit + 2 + row_budget);
  }

  #[test]
  fn erasing_the_incoming_history_wrap_invalidates_the_baseline() {
    let mut terminal = terminal_state_with_size(5, 2, 1024);
    terminal.append_output(b"abcdefghijk", u64::MAX);
    retained_history_statistics(&mut terminal);
    assert!(
      terminal
        .overwrite_grid(terminal.journal.next_sequence())
        .is_none()
    );
    terminal.append_output(b"\x1b[1;1H\x1b[2Kx", u64::MAX);
    assert!(terminal.history_statistics.is_none());
    assert_eq!(
      terminal.overwrite_grid(terminal.journal.next_sequence()),
      Some((5, 2))
    );
  }

  #[test]
  fn redraws_reuse_retained_history_but_scrolling_invalidates_it() {
    let mut terminal = terminal_state_with_size(20, 2, 1024);
    terminal.append_output(b"old\r\nabc\r\nlive", u64::MAX);
    let retained = retained_history_statistics(&mut terminal);
    assert_eq!(retained, 4);
    for data in [
      b"\rprogress 1".as_slice(),
      b"\x1b[1;1Hcount 1",
      b"\x1b[2;1Hlive",
      "\x1b[2;1H\x1b[2K\x1b[36m⠙\x1b[0m live".as_bytes(),
    ] {
      terminal.append_output(data, u64::MAX);
      let cached = terminal.history_statistics.unwrap();
      assert_eq!(cached.sequence, terminal.journal.next_sequence());
      assert_eq!(cached.retained_bytes, retained);
    }
    terminal.append_output(b"\r\nnext", u64::MAX);
    assert!(terminal.history_statistics.is_none());
    assert_eq!(retained_history_statistics(&mut terminal), retained + 8);
    terminal.append_output(&[0xc2], u64::MAX);
    assert_eq!(
      terminal.overwrite_grid(terminal.journal.next_sequence()),
      None
    );
    assert_eq!(terminal.overwrite_grid(0), None);
  }

  #[test]
  fn current_history_statistics_match_physical_history_for_utf8_wraps_and_alternate_screen() {
    let mut terminal = terminal_state_with_size(5, 2, 1024);
    for text in [
      "é界 word  \r\nblank\r\nlive",
      "\r\n\u{85}\r\n\u{feff}\r\nlast",
      "\x1b[?1049hignored alternate scroll\r\n\r\n\r\n",
      "\x1b[?1049l\r\nnew line\r\nlive",
      "\x1b[3J",
    ] {
      feed_terminal_bytes(&mut terminal, text.as_bytes());
      let current = retained_history_statistics(&mut terminal);
      refresh_history(&mut terminal);
      assert_eq!(
        current,
        terminal.primary_history_rows.retained_text_bytes(),
        "{text:?}"
      );
    }
  }

  #[test]
  fn history_contains_only_complete_logical_lines_above_the_live_view() {
    let mut terminal = terminal_state_with_size(5, 2, 1024);

    feed_terminal_bytes(&mut terminal, b"first\r\nsecond\r\nlive");
    refresh_history(&mut terminal);

    assert_eq!(terminal.history.snapshot(0).lines, vec!["first"]);
  }

  #[test]
  fn history_omits_trailing_padding_after_hard_line_breaks() {
    for newline in ["\r\n", "\n"] {
      let mut terminal = terminal_state_with_size(12, 2, 1024);
      let output = format!("first{newline}{newline}live");

      feed_terminal_bytes(&mut terminal, output.as_bytes());
      refresh_history(&mut terminal);

      let history = terminal.history.snapshot(0);
      assert_eq!(history.lines, vec!["first"], "newline: {newline:?}");
      assert_eq!(history.retained_bytes, 6);
    }
  }

  #[test]
  fn bare_line_feed_preserves_next_line_column_in_history() {
    let mut terminal = terminal_state_with_size(12, 2, 1024);

    feed_terminal_bytes(&mut terminal, b"first\nx\r\none\r\nlive");
    refresh_history(&mut terminal);

    assert_eq!(terminal.history.snapshot(0).lines, vec!["first", "     x"]);
  }

  #[test]
  fn soft_wrapped_history_is_one_logical_line_across_resize() {
    let mut terminal = terminal_state_with_size(5, 2, 1024);

    feed_terminal_bytes(&mut terminal, b"abcdefghij\r\none\r\ntwo");
    refresh_history(&mut terminal);
    assert_eq!(terminal.history.snapshot(0).lines, vec!["abcdefghij"]);

    terminal.terminal.resize(10, 2);
    terminal.terminal_size.columns = 10;
    refresh_history(&mut terminal);
    assert_eq!(terminal.history.snapshot(0).lines, vec!["abcdefghij"]);
  }

  #[test]
  fn prompt_resize_redraw_retains_previous_output_and_checkpoint_cursor() {
    let mut terminal = terminal_state_with_size(60, 8, 1024);
    let restored = "Restored session: Wed Oct 7 19:23:45 CST 2026";
    let prompt = "\x1b[34mclouds\x1b[39m@Clouds-MacbookM2 ~ % ";
    feed_terminal_bytes(&mut terminal, format!("{restored}\r\n{prompt}").as_bytes());
    // Actual zsh SIGWINCH redraws: narrow the prompt to two physical rows,
    // then move up from its last row when repainting at the wider size.
    for (columns, prefix) in [(22, "\r\r"), (60, "\r\r\x1b[A")] {
      terminal.terminal.resize(columns, 8);
      terminal.terminal_size.columns = u16::try_from(columns).unwrap();
      feed_terminal_bytes(
        &mut terminal,
        format!("{prefix}\x1b[0m\x1b[27m\x1b[24m\x1b[J{prompt}").as_bytes(),
      );
      refresh_checkpoint(&mut terminal);
    }
    let mut projection = terminal_state_from_checkpoint(terminal.checkpoint.clone());
    for state in [&mut terminal, &mut projection] {
      feed_terminal_bytes(state, b"cccclc");
      let rows: Vec<_> = state.terminal.view().map(avt::Line::text).collect();
      assert_eq!(rows[0].trim_end(), restored);
      assert_eq!(rows[1].trim_end(), "clouds@Clouds-MacbookM2 ~ % cccclc");
      assert_eq!(state.terminal.cursor(), (34, 1));
    }
  }

  #[test]
  fn alternate_screen_output_does_not_replace_primary_history() {
    let mut terminal = terminal_state_with_size(8, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"history\r\nprimary\r\nlive");
    refresh_history(&mut terminal);
    let primary_history = terminal.history.snapshot(0);

    feed_terminal_output(&mut terminal, b"\x1b[?1049halternate\r\ncontent\r\nmore");
    refresh_history(&mut terminal);
    assert_eq!(terminal.history.snapshot(0), primary_history);

    feed_terminal_output(&mut terminal, b"\x1b[?1049l");
    refresh_history(&mut terminal);
    assert_eq!(terminal.history.snapshot(0), primary_history);
  }

  #[test]
  fn physical_history_preserves_partial_wrap_and_primary_rows_before_alternate() {
    let mut terminal = terminal_state_with_size(3, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"abcdefghi\x1b[?1049hUI");
    refresh_checkpoint(&mut terminal);
    assert_eq!(
      &terminal.checkpoint_history_rows[..],
      &[TerminalHistoryRow {
        text: "abc".into(),
        wrapped: true,
        styles: Vec::new(),
      }]
    );
    assert_eq!(terminal.checkpoint_history.lines, Vec::<String>::new());
    feed_terminal_bytes(&mut terminal, b"\x1b[?1049l\r\nnext\r\nlast");
    refresh_checkpoint(&mut terminal);
    assert_eq!(terminal.checkpoint_history.lines[0], "abcdefghi");
  }

  #[test]
  fn physical_history_retains_colors_and_attributes_across_checkpoint_capture() {
    use ctmux_proto::{TerminalColor, TerminalStyle};
    let mut terminal = terminal_state_with_size(8, 2, 1024);
    feed_terminal_bytes(
      &mut terminal,
      "\x1b[1;3;4;38;2;12;34;56;48;5;22m界R\x1b[0m\r\nnext\r\nlive".as_bytes(),
    );
    refresh_checkpoint(&mut terminal);
    let row = &terminal.checkpoint_history_rows[0];
    assert_eq!(row.text.trim_end(), "界R");
    assert_eq!(row.styles.len(), 1);
    assert_eq!(row.styles[0].start, 0);
    assert_eq!(row.styles[0].length, 2);
    assert_eq!(
      row.styles[0].style,
      TerminalStyle {
        foreground: Some(TerminalColor::Rgb {
          red: 12,
          green: 34,
          blue: 56
        }),
        background: Some(TerminalColor::Indexed { index: 22 }),
        bold: true,
        italic: true,
        underline: true,
        ..TerminalStyle::default()
      }
    );
  }

  #[test]
  fn returning_to_primary_after_alternate_resize_replaces_the_checkpoint() {
    let mut terminal = terminal_state_with_size(3, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"abcdefghijkl\x1b[?1049hUI");
    terminal.primary_reflow_pending = true;
    terminal.terminal.resize(6, 2);
    terminal.terminal_size.columns = 6;
    refresh_checkpoint(&mut terminal);
    let before_return = terminal.checkpoint_history_rows.clone();
    assert_eq!(before_return.len(), 2);
    assert!(before_return.iter().all(|row| row.text.len() == 3));

    let data = b"\x1b[?1049l";
    feed_terminal_bytes(&mut terminal, data);
    terminal.journal.append(data);
    refresh_checkpoint_after_output(&mut terminal, 0, u64::MAX);

    assert!(!terminal.primary_reflow_pending);
    assert_eq!(terminal.geometry_revision, 1);
    assert_eq!(
      terminal.last_geometry_change_sequence,
      Some(data.len() as u64)
    );
    assert_ne!(terminal.checkpoint_history_rows, before_return);
    assert_eq!(terminal.checkpoint.sequence, data.len() as u64);
    let restored = terminal_state_from_checkpoint(terminal.checkpoint.clone());
    assert_eq!(restored.terminal.dump(), terminal.terminal.dump());
    let retained = terminal.last_geometry_checkpoint.as_ref().unwrap();
    assert_eq!(retained.history_rows, terminal.checkpoint_history_rows);
    assert_eq!(retained.geometry_revision, terminal.geometry_revision);
  }

  #[test]
  fn physical_history_and_generation_clear_together() {
    let mut terminal = terminal_state_with_size(8, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"history\r\nprimary\r\nlive");
    refresh_checkpoint(&mut terminal);
    assert!(!terminal.checkpoint_history_rows.is_empty());
    let captured = Arc::clone(&terminal.checkpoint_history_rows);
    let captured_bytes = Arc::clone(&captured.encoded(true).unwrap().data);
    feed_terminal_bytes(&mut terminal, b"\x1b[3J");
    refresh_checkpoint(&mut terminal);
    assert!(terminal.checkpoint_history_rows.is_empty());
    assert_eq!(terminal.checkpoint_history.generation, 1);
    assert!(!Arc::ptr_eq(&terminal.checkpoint_history_rows, &captured));
    assert_ne!(
      terminal
        .checkpoint_history_rows
        .encoded(true)
        .unwrap()
        .content_hash,
      captured.encoded(true).unwrap().content_hash
    );
    assert_eq!(&*captured_bytes, &*captured.encoded(true).unwrap().data);
  }

  #[test]
  fn physical_history_cache_changes_for_reflow_even_when_logical_revision_does_not() {
    let mut terminal = terminal_state_with_size(4, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"abcdefghijkl\r\none\r\ntwo");
    refresh_checkpoint(&mut terminal);
    let captured = Arc::clone(&terminal.checkpoint_history_rows);
    let captured_history = terminal.checkpoint_history.clone();
    let captured_bytes = Arc::clone(&captured.encoded(true).unwrap().data);
    refresh_checkpoint(&mut terminal);
    assert!(Arc::ptr_eq(&terminal.checkpoint_history_rows, &captured));
    terminal.terminal.resize(6, 2);
    terminal.terminal_size.columns = 6;
    refresh_checkpoint(&mut terminal);
    assert_eq!(terminal.checkpoint_history.lines, captured_history.lines);
    assert_eq!(
      terminal.checkpoint_history.revision,
      captured_history.revision
    );
    assert!(!Arc::ptr_eq(&terminal.checkpoint_history_rows, &captured));
    let changed = terminal.checkpoint_history_rows.encoded(true).unwrap();
    assert_ne!(
      changed.content_hash,
      captured.encoded(true).unwrap().content_hash
    );
    assert_eq!(&*captured_bytes, &*captured.encoded(true).unwrap().data);
  }

  #[test]
  fn alternate_resize_bounds_captured_primary_rows_by_the_new_retention_budget() {
    let mut terminal = terminal_state_with_size(3, 2, 1024);
    feed_terminal_bytes(&mut terminal, "row\r\n".repeat(300).as_bytes());
    feed_terminal_bytes(&mut terminal, b"\x1b[?1049hUI");
    assert!(terminal.primary_history_rows.len() > 250);
    let captured = Arc::clone(&terminal.primary_history_rows);
    let captured_bytes = Arc::clone(&captured.encoded(true).unwrap().data);
    terminal.terminal.resize(4000, 2);
    terminal.terminal_size.columns = 4000;
    refresh_checkpoint(&mut terminal);

    assert_eq!(terminal.checkpoint_history_rows.len(), 250);
    assert!(terminal.checkpoint_history.truncated);
    assert_eq!(terminal.checkpoint_history.generation, 0);
    assert!(!Arc::ptr_eq(&terminal.checkpoint_history_rows, &captured));
    assert_ne!(
      terminal
        .checkpoint_history_rows
        .encoded(true)
        .unwrap()
        .content_hash,
      captured.encoded(true).unwrap().content_hash
    );
    assert_eq!(&*captured_bytes, &*captured.encoded(true).unwrap().data);
    assert!(
      terminal
        .checkpoint_history_rows
        .iter()
        .all(|row| row.text.len() == 3)
    );
  }

  #[test]
  fn saved_history_controls_replace_a_checkpoint_before_journal_eviction() {
    for clear in [b"\x1b[3J".as_slice(), b"\x1bc".as_slice()] {
      let mut terminal = terminal_state_with_size(8, 2, 1024);
      let initial = b"history\r\nprimary\r\nlive";
      feed_terminal_bytes(&mut terminal, initial);
      terminal.journal.append(initial);
      refresh_checkpoint(&mut terminal);
      let previous_generation = terminal.history.generation;

      feed_terminal_bytes(&mut terminal, clear);
      terminal.journal.append(clear);
      refresh_checkpoint_after_output(&mut terminal, previous_generation, u64::MAX);

      assert_eq!(terminal.journal.earliest_sequence(), 0);
      assert_eq!(
        terminal.checkpoint.sequence,
        terminal.journal.next_sequence()
      );
      assert_eq!(
        terminal.checkpoint_history.generation,
        previous_generation + 1
      );
      assert!(terminal.checkpoint_history_rows.is_empty());
      assert_eq!(terminal.geometry_revision, 1);
      assert_eq!(
        terminal.last_geometry_change_sequence,
        Some(terminal.checkpoint.sequence)
      );
    }
  }

  #[test]
  fn clearing_history_during_alternate_resize_keeps_the_primary_reflow_fence() {
    let mut terminal = terminal_state_with_size(3, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"abcdefghijkl\x1b[?1049hUI");
    terminal.primary_reflow_pending = true;
    terminal.terminal.resize(6, 2);
    terminal.terminal_size.columns = 6;
    feed_terminal_bytes(&mut terminal, b"\x1b[3J");
    terminal.journal.append(b"\x1b[3J");
    refresh_checkpoint_after_output(&mut terminal, 0, u64::MAX);
    assert!(terminal.primary_reflow_pending);

    feed_terminal_bytes(&mut terminal, b"\x1b[?1049l");
    terminal.journal.append(b"\x1b[?1049l");
    refresh_checkpoint_after_output(&mut terminal, 1, u64::MAX);
    assert!(!terminal.primary_reflow_pending);
    assert_eq!(terminal.geometry_revision, 2);
    assert!(terminal.checkpoint_history_rows.is_empty());
  }

  #[test]
  fn erase_saved_lines_starts_a_new_history_generation() {
    let mut terminal = terminal_state_with_size(8, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"history\r\nprimary\r\nlive");
    refresh_checkpoint(&mut terminal);
    let old_checkpoint_history = terminal.checkpoint_history.clone();
    assert_eq!(old_checkpoint_history.lines, vec!["history"]);

    feed_terminal_bytes(&mut terminal, b"\x1b[3J");
    refresh_history(&mut terminal);

    let history = terminal.history.snapshot(0);
    assert_eq!(history.generation, old_checkpoint_history.generation + 1);
    assert_eq!(history.lines, Vec::<String>::new());
    assert_eq!(terminal.checkpoint_history, old_checkpoint_history);
    assert_eq!(terminal.terminal.lines().count(), 2);
  }

  #[test]
  fn output_after_erasing_saved_lines_in_the_same_chunk_is_retained() {
    let mut terminal = terminal_state_with_size(12, 2, 1024);
    feed_terminal_bytes(&mut terminal, b"old-history\r\nprimary\r\nlive");
    refresh_history(&mut terminal);
    assert_eq!(terminal.history.snapshot(0).lines, vec!["old-history"]);

    feed_terminal_bytes(
      &mut terminal,
      b"\x1b[3J\x1b[2J\x1b[Hnew-history\r\nnew-screen\r\nlive",
    );
    refresh_history(&mut terminal);

    assert_eq!(terminal.history.snapshot(0).lines, vec!["new-history"]);
  }

  #[test]
  fn bounded_history_discards_whole_oldest_lines() {
    let mut history = TerminalHistory::new(8);

    history.replace(&["one".into(), "two".into(), "three".into()], false);
    let first = history.snapshot(0);
    assert_eq!(first.lines, vec!["three"]);
    assert_eq!(first.retained_bytes, 6);
    assert!(first.truncated);

    history.replace(&["three".into()], false);
    assert_eq!(history.snapshot(0), first);

    history.clear();
    let cleared = history.snapshot(0);
    assert_eq!(cleared.generation, first.generation + 1);
    assert!(!cleared.truncated);
    assert_eq!(cleared.lines, Vec::<String>::new());
  }

  #[test]
  fn alternate_screen_hint_tracks_private_modes_across_chunks() {
    let mut tracker = AlternateScreenTracker::default();

    assert_eq!(tracker.observe(b"prompt"), Some(TuiHint::Inline));
    assert_eq!(tracker.observe(b"\x1b[?10"), None);
    assert_eq!(tracker.observe(b"49h"), Some(TuiHint::AlternateScreen));
    assert_eq!(tracker.observe(b"\x1b[?1049h"), None);
    assert_eq!(tracker.observe(b"\x1b[?47h"), None);
    assert_eq!(tracker.observe(b"\x1b[?1049l"), None);
    assert_eq!(tracker.observe(b"\x1b[?47l"), Some(TuiHint::Inline));
  }

  #[test]
  fn alternate_screen_hint_ignores_non_private_csi_sequences() {
    let mut tracker = AlternateScreenTracker::default();

    assert_eq!(tracker.observe(b"\x1b[2J\x1b[H"), Some(TuiHint::Inline));
    assert_eq!(tracker.observe(b"\x1b[1049h"), None);
    assert_eq!(tracker.observe(b"\x1b[?2004h"), None);
  }

  #[test]
  fn shell_report_tracks_cwd_and_replaces_edit_text_with_running_summary() {
    let mut terminal = terminal_state();
    let _output = terminal.journal.append(b"ready");
    let editing = ShellReport {
      shell: ctmux_proto::ShellDescriptor {
        shell_type: ctmux_proto::ShellType::Zsh,
        integration_version: Some(2),
        capabilities: ctmux_proto::ShellCapabilities {
          reports_cwd: true,
          reports_command_line: true,
          reports_cursor: true,
          reports_prompt_phase: true,
          reports_running_command: true,
        },
      },
      cwd: Some("/workspace".into()),
      prompt_phase: PromptPhase::Editing,
      current_command_line: Some(ctmux_proto::CommandLine {
        text: "cargo test".into(),
        cursor_scalar_offset: Some(10),
      }),
      running_command: None,
    };

    let editing_state = apply_shell_report_to_terminal(&mut terminal, editing)
      .expect("changed shell report should produce a state revision");
    assert_eq!(editing_state.revision, 1);
    assert_eq!(editing_state.observed_sequence, 5);
    assert_eq!(
      editing_state
        .current_command_line
        .as_ref()
        .map(|line| line.text.as_str()),
      Some("cargo test")
    );

    let running = ShellReport {
      shell: editing_state.shell,
      cwd: editing_state.cwd,
      prompt_phase: PromptPhase::Running,
      current_command_line: None,
      running_command: Some("cargo test --workspace".into()),
    };
    let running_state = apply_shell_report_to_terminal(&mut terminal, running)
      .expect("running state should clear prior editable text");
    assert_eq!(running_state.revision, 2);
    assert_eq!(running_state.current_command_line, None);
    assert_eq!(
      running_state.running_command.as_deref(),
      Some("cargo test --workspace")
    );
  }

  #[test]
  fn program_status_expires_on_job_exit_and_private_prompt_reports() {
    let mut terminal = terminal_state();
    let mut sample = native_sample("/native");
    apply_process_observation_to_terminal(&mut terminal, Some(sample.clone()));
    terminal.append_output(
      b"\x1b]7501;state=blocked\x07\x1b]7501;state=done:id=build\x07",
      1,
    );
    sample.foreground = ctmux_process_info::Foreground::Shell;
    let state = apply_process_observation_to_terminal(&mut terminal, Some(sample)).unwrap();
    assert_eq!(state.program_status.unwrap().records.len(), 1);
    terminal.append_output(b"\x1b]7501;state=working\x07", 1);
    let state = apply_shell_report_to_terminal(&mut terminal, cwd_report(None)).unwrap();
    let status = state.program_status.unwrap();
    assert_eq!(status.records.len(), 1);
    assert_eq!(status.records[0].id.as_deref(), Some("build"));
  }

  #[test]
  fn native_observations_provide_cwd_and_job_without_inventing_shell_reports() {
    let mut terminal = terminal_state();
    let _output = terminal.journal.append(b"ready");
    let sample = native_sample("/native");
    let state = apply_process_observation_to_terminal(&mut terminal, Some(sample.clone())).unwrap();
    assert_eq!(state.revision, 1);
    assert_eq!(state.observed_sequence, 5);
    assert_eq!(state.cwd.as_deref(), Some("/native"));
    assert_eq!(state.cwd_source, Some(CwdSource::Process));
    assert_eq!(state.shell, ctmux_proto::ShellDescriptor::default());
    assert_eq!(state.prompt_phase, PromptPhase::Unknown);
    assert_eq!(state.current_command_line, None);
    assert_eq!(state.running_command, None);
    assert_eq!(
      state.process.unwrap().foreground,
      ForegroundProcess::Child {
        pid: 20,
        name: Some("sleep".into())
      }
    );
    assert_eq!(
      apply_process_observation_to_terminal(&mut terminal, Some(sample)),
      None
    );
    assert_eq!(terminal.shell_state.revision, 1);

    let unavailable = apply_process_observation_to_terminal(&mut terminal, None).unwrap();
    assert_eq!(unavailable.cwd, None);
    assert_eq!(unavailable.cwd_source, None);
    assert_eq!(unavailable.process, None);
    assert_eq!(unavailable.revision, 2);
  }

  #[test]
  fn shell_reports_win_over_native_cwd_and_native_failures_preserve_reports() {
    let mut terminal = terminal_state();
    apply_process_observation_to_terminal(&mut terminal, Some(native_sample("/physical")));
    let state =
      apply_shell_report_to_terminal(&mut terminal, cwd_report(Some("/logical"))).unwrap();
    assert_eq!(state.cwd.as_deref(), Some("/logical"));
    assert_eq!(state.cwd_source, Some(CwdSource::ShellIntegration));
    assert!(state.process.is_some());
    let revision = state.revision;
    assert_eq!(
      apply_process_observation_to_terminal(&mut terminal, Some(native_sample("/new-physical"))),
      None
    );
    assert_eq!(terminal.native_cwd.as_deref(), Some("/new-physical"));
    assert_eq!(terminal.shell_state.revision, revision);

    let missing = apply_process_observation_to_terminal(&mut terminal, None).unwrap();
    assert_eq!(missing.cwd.as_deref(), Some("/logical"));
    assert_eq!(missing.cwd_source, Some(CwdSource::ShellIntegration));
    assert_eq!(missing.prompt_phase, PromptPhase::AtPrompt);
    assert_eq!(missing.process, None);
  }

  #[test]
  fn reports_without_cwd_use_the_latest_native_fallback() {
    let mut terminal = terminal_state();
    apply_shell_report_to_terminal(&mut terminal, cwd_report(Some("/logical")));
    apply_process_observation_to_terminal(&mut terminal, Some(native_sample("/physical")));
    let state = apply_shell_report_to_terminal(&mut terminal, cwd_report(None)).unwrap();
    assert_eq!(state.cwd.as_deref(), Some("/physical"));
    assert_eq!(state.cwd_source, Some(CwdSource::Process));
    assert_eq!(state.prompt_phase, PromptPhase::AtPrompt);
  }

  fn native_sample(cwd: &str) -> ctmux_process_info::Snapshot {
    let shell = ctmux_process_info::ProcessInfo {
      identity: ctmux_process_info::ProcessIdentity {
        pid: 10,
        start_time: 1,
      },
      parent_pid: 1,
      process_group: 10,
      name: Some("sh".into()),
    };
    ctmux_process_info::Snapshot {
      shell,
      cwd: Some(cwd.into()),
      foreground: ctmux_process_info::Foreground::Child(ctmux_process_info::ProcessInfo {
        identity: ctmux_process_info::ProcessIdentity {
          pid: 20,
          start_time: 2,
        },
        parent_pid: 10,
        process_group: 20,
        name: Some("sleep".into()),
      }),
    }
  }

  fn cwd_report(cwd: Option<&str>) -> ShellReport {
    ShellReport {
      shell: ctmux_proto::ShellDescriptor {
        shell_type: ctmux_proto::ShellType::Sh,
        integration_version: Some(1),
        capabilities: ctmux_proto::ShellCapabilities {
          reports_cwd: true,
          reports_prompt_phase: true,
          ..ctmux_proto::ShellCapabilities::default()
        },
      },
      cwd: cwd.map(str::to_owned),
      prompt_phase: PromptPhase::AtPrompt,
      current_command_line: None,
      running_command: None,
    }
  }

  #[test]
  fn working_directory_display_abbreviates_only_the_home_path_boundary() {
    assert_eq!(
      abbreviate_home_directory("/Users/me", OsStr::new("/Users/me")),
      Some("~".into())
    );
    assert_eq!(
      abbreviate_home_directory("/Users/me/project", OsStr::new("/Users/me")),
      Some("~/project".into())
    );
    assert_eq!(
      abbreviate_home_directory("/Users/meanwhile", OsStr::new("/Users/me")),
      None
    );
    assert_eq!(
      abbreviate_home_directory("/work/project", OsStr::new("/Users/me")),
      None
    );
  }

  #[test]
  fn serialized_shell_state_publication_never_regresses_the_watch_snapshot() {
    let publisher = Arc::new(ShellStatePublisher::new(ShellState::default()));
    let mut receiver = publisher.subscribe();
    let first_publication = publisher.begin();

    let (ready_sender, ready_receiver) = mpsc::channel();
    let second_publisher = Arc::clone(&publisher);
    let second = thread::spawn(move || {
      ready_sender
        .send(())
        .expect("test should wait for the second publisher");
      let publication = second_publisher.begin();
      let state = ShellState {
        revision: 2,
        ..ShellState::default()
      };
      publication.publish(state);
    });
    ready_receiver
      .recv()
      .expect("second publisher should be ready to contend");

    let first_state = ShellState {
      revision: 1,
      ..ShellState::default()
    };
    first_publication.publish(first_state);
    drop(first_publication);
    second.join().expect("second publisher should complete");

    assert_eq!(receiver.borrow_and_update().revision, 2);
  }

  fn terminal_state() -> TerminalState {
    let terminal_size = TerminalSize::default();
    terminal_state_with_size(
      terminal_size.columns,
      terminal_size.rows,
      TERMINAL_HISTORY_CAPACITY_BYTES,
    )
  }

  fn terminal_state_with_size(
    columns: u16,
    rows: u16,
    history_capacity_bytes: usize,
  ) -> TerminalState {
    let terminal_size = TerminalSize {
      columns,
      rows,
      ..TerminalSize::default()
    };
    TerminalState::new(terminal_size, 1024, history_capacity_bytes)
  }

  fn terminal_state_from_checkpoint(checkpoint: TerminalCheckpoint) -> TerminalState {
    let mut terminal = terminal_emulator(&checkpoint.terminal_size);
    let payload = String::from_utf8(checkpoint.payload.clone())
      .expect("checkpoint payload is generated from a UTF-8 VT dump");
    terminal.feed_str(&payload);
    let mut input_modes = TerminalInputModes::default();
    for ch in payload.chars() {
      input_modes.feed(ch);
    }
    let keyboard_prefix = input_modes.restore_keyboard_sequence();
    let checkpoint_keyboard_prefix_bytes =
      if checkpoint.payload.starts_with(keyboard_prefix.as_bytes()) {
        keyboard_prefix.len()
      } else {
        0
      };
    TerminalState {
      terminal,
      input_modes,
      history_control_parser: avt::parser::Parser::new(),
      program_status: program_status::Observer::default(),
      history_clear_pending: false,
      history_alternate_screen: false,
      primary_reflow_pending: false,
      primary_history_rows: Arc::default(),
      history_statistics: None,
      history: TerminalHistory::new(TERMINAL_HISTORY_CAPACITY_BYTES),
      durable_history: DurableHistory::default(),
      checkpoint_history: TerminalHistory::new(TERMINAL_HISTORY_CAPACITY_BYTES).snapshot(0),
      checkpoint_history_rows: Arc::default(),
      pending_input: checkpoint.input_prefix.clone(),
      journal: OutputJournal::new(1024),
      terminal_size: checkpoint.terminal_size.clone(),
      checkpoint,
      checkpoint_keyboard_prefix_bytes,
      checkpoint_geometry_revision: 0,
      geometry_revision: 0,
      last_geometry_change_sequence: None,
      last_geometry_checkpoint: None,
      shell_state: ShellState::default(),
      native_cwd: None,
      reported_cwd: None,
      alternate_screen: AlternateScreenTracker::default(),
    }
  }
}
