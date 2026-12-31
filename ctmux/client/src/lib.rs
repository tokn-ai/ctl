pub mod archive;
pub mod cache;
pub mod events;
pub mod history;
pub mod history_cache;
mod history_retention;
mod history_sync;
mod metrics;
pub mod session;
pub mod settings;
pub mod view;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, size};
pub use ctmux_proto::{
  BorrowTimeout, DEFAULT_PRESENTATION_WINDOW_BYTES, DeliveryMode, HistoryCompression, InputControl,
  InputDecision, InputOutcome, InputRequest,
};
use ctmux_proto::{
  ClientMessage, CodecError, ErrorCode, FrameReader, LeaseKind, LeaseStatus, ResizeDirection,
  ServerMessage, SessionInfo, ShellState, TerminalCheckpoint, TerminalHistoryManifest,
  TerminalHistoryRow, TerminalHistorySnapshot, TerminalSize, read_frame,
  supports_incremental_history, write_frame,
};
pub use metrics::AttachmentStatistics;
use std::collections::VecDeque;
use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

const DETACH_BYTE: u8 = 0x1d;
const KEEP_INPUT_BYTE: u8 = 0x07; // Ctrl-G, only while a request or loan is active.
const HISTORY_CACHE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(1);
// `ctmux_vt_state` is an initialization stream, not an idempotent patch. The
// raw terminal presenter therefore starts every restore from a defined state.
const CHECKPOINT_RENDERER_RESET: &[u8] = b"\x1bc\x1b[2J\x1b[H";

/// Stable metadata sent during the `ctmux` protocol handshake.
#[derive(Debug, Clone)]
pub struct ClientIdentity {
  pub name: String,
  pub version: String,
}

/// Parameters for opening an attachment over an already-selected transport.
#[allow(
  clippy::struct_excessive_bools,
  reason = "each flag mirrors an independently negotiated attachment capability"
)]
#[derive(Debug, Clone)]
pub struct AttachRequest {
  /// Newest physical history rows to request. Older daemons always send the full window.
  pub history_rows: Option<u64>,
  pub session: String,
  pub resume_from: Option<u64>,
  pub terminal_size: TerminalSize,
  pub request_input_lease: bool,
  pub request_layout_lease: bool,
  /// Request the current editable command line when daemon policy allows it.
  pub request_command_line: bool,
  /// Request the current non-editable running-command summary when daemon
  /// policy allows it.
  pub request_running_command: bool,
  /// Maximum raw output ctmuxd may send beyond renderer-applied state.
  pub presentation_window_bytes: u64,
}

/// Session metadata and attachment-relative state returned by `ctmuxd`.
#[derive(Debug, Clone)]
pub struct AttachedSession {
  /// Version metadata from this exact transport handshake.
  pub handshake_info: HandshakeInfo,
  /// Opaque credential for rebinding this logical attachment after an
  /// unexpected transport loss.
  pub attachment_token: String,
  pub session: SessionInfo,
  pub replay_from: u64,
  pub history_gap: bool,
  pub checkpoint: Option<TerminalCheckpoint>,
  pub history: Option<TerminalHistorySnapshot>,
  pub history_manifest: Option<TerminalHistoryManifest>,
  pub terminal_size_mismatch: bool,
  pub input_lease: LeaseStatus,
  pub layout_lease: LeaseStatus,
  /// Complete shell-awareness state as it existed when the attachment opened.
  ///
  /// Use [`Self::shell_state_cache`] to observe newer state snapshots while
  /// the attachment remains active.
  pub shell_state: ShellState,
  /// Server-negotiated attachment liveness settings.
  pub liveness: AttachmentLiveness,
  shell_state_cache: ShellStateCache,
}

impl AttachedSession {
  /// Returns a clone of this attachment's silent, thread-safe shell-state
  /// cache.
  ///
  /// The standard interactive attachment updates this cache from
  /// `shell_state_changed` messages without writing metadata to the terminal.
  #[must_use]
  pub fn shell_state_cache(&self) -> ShellStateCache {
    self.shell_state_cache.clone()
  }
}

/// A latest-value cache of complete shell-awareness state snapshots.
///
/// A cache is initialized from the `attached` snapshot and accepts only
/// strictly newer daemon revisions. It is deliberately independent of raw
/// output sequence tracking: `observed_sequence` helps a renderer correlate
/// state with output, but never changes reconnect/resume behavior.
#[derive(Debug, Clone)]
pub struct ShellStateCache {
  state: Arc<RwLock<ShellState>>,
}

impl ShellStateCache {
  /// Creates a cache initialized with an attachment or one-shot state
  /// snapshot.
  #[must_use]
  pub fn new(initial_state: ShellState) -> Self {
    Self {
      state: Arc::new(RwLock::new(initial_state)),
    }
  }

  /// Returns the latest accepted complete shell-awareness snapshot.
  #[must_use]
  pub fn snapshot(&self) -> ShellState {
    match self.state.read() {
      Ok(state) => state.clone(),
      Err(poisoned) => poisoned.into_inner().clone(),
    }
  }

  /// Replaces the cached snapshot only when it has a newer daemon revision.
  ///
  /// Returns whether the cache changed. Equal revisions are deliberately
  /// ignored so a delayed event cannot regress per-attachment state.
  #[must_use]
  pub fn apply_if_newer(&self, state: ShellState) -> bool {
    let mut cached_state = match self.state.write() {
      Ok(state) => state,
      Err(poisoned) => poisoned.into_inner(),
    };
    if state.revision <= cached_state.revision {
      return false;
    }

    *cached_state = state;
    true
  }
}

/// A current shell-awareness snapshot retrieved without an attachment.
#[derive(Debug, Clone)]
pub struct SessionShellState {
  pub session: SessionInfo,
  pub shell_state: ShellState,
}

/// Portable attachment liveness settings negotiated during the handshake.
///
/// A client should send a [`ClientMessage::Heartbeat`] at least this often and
/// regard an attachment as disconnected when no server message arrives within
/// [`Self::peer_timeout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentLiveness {
  pub heartbeat_interval: Duration,
  pub peer_timeout: Duration,
}

/// Metadata returned by a successful `ctmux` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeInfo {
  pub server_version: String,
  pub protocol_version: ctl_core::protocol::ProtocolVersion,
  pub protocols: Vec<ctl_core::component::ProtocolInfo>,
  pub build: Option<ctl_core::component::ComponentBuildInfo>,
  pub attachment_liveness: AttachmentLiveness,
}

/// History transfer and automatic lease recovery for an interactive attachment.
///
/// This is a fallback after a reconnect token expires and the client must open
/// a new attachment while a stale attachment still owns a lease. The client
/// retries only leases it does not own; it never asks the daemon to displace
/// another logical attachment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InteractiveAttachOptions {
  /// Permit extra compression on remote history transfers when negotiated.
  pub history_compression: HistoryCompression,
  pub reacquire_input_lease: bool,
  pub reacquire_layout_lease: bool,
  /// Apply the current local terminal size once after a later layout lease
  /// acquisition. The initial attach never resizes without initial layout
  /// ownership.
  pub resize_after_layout_reacquire: bool,
}

/// Why an interactive attachment stopped reading or writing its transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachExitReason {
  Detached,
  ConnectionClosed,
  SessionEnded { exit_code: Option<u32> },
}

/// The final stream position observed by an interactive attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachExit {
  pub reason: AttachExitReason,
  /// The last raw sequence the presentation layer explicitly acknowledged.
  ///
  /// Reconnect using this value, not [`Self::received_sequence`]. It is kept
  /// under the historical field name for existing CLI callers. `None` means a
  /// checkpoint is queued but not yet renderer-acknowledged, so reconnect must
  /// omit `resume_from` and request a new checkpoint.
  pub next_sequence: Option<u64>,
  /// The last raw sequence accepted from the daemon, which can be ahead of
  /// `next_sequence` while a renderer has queued but not yet applied output.
  pub received_sequence: u64,
}

/// Configuration for a renderer-neutral attachment controller.
///
/// The controller owns the attachment transport, heartbeats, server-message
/// decoding, and capability state. A presentation layer owns the returned
/// [`AttachmentControl`] and [`AttachmentEvents`], so it can render raw bytes
/// without taking responsibility for protocol liveness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentControllerOptions {
  /// Allow extra compression on full and incremental history page requests.
  /// The default still uses compact rows under contract 1.5.30 and later.
  pub history_compression: HistoryCompression,
  /// Whether the presentation layer can faithfully render the attached PTY
  /// grid before it receives a checkpoint.
  ///
  /// Set this to `false` for a presenter that cannot recreate the daemon's
  /// current grid. Its reconnect cursor remains absent until it applies a
  /// compatible checkpoint.
  pub renderer_starts_compatible: bool,
  /// Retry an unowned input lease at each heartbeat. This never displaces
  /// another attachment.
  pub reacquire_input_lease: bool,
  /// Retry an unowned layout lease at each heartbeat. This never displaces
  /// another attachment.
  pub reacquire_layout_lease: bool,
  /// Apply this explicitly chosen size once after a later successful layout
  /// lease reacquisition. It is ignored when this attachment already owned
  /// layout at startup.
  pub resize_after_layout_reacquire: Option<TerminalSize>,
  /// Maximum locally queued presentation commands before callers backpressure.
  pub command_queue_capacity: usize,
  /// Maximum ordered daemon events buffered for the presentation layer.
  ///
  /// Consumers must continuously drain this queue. The controller deliberately
  /// applies backpressure instead of dropping canonical raw output. This also
  /// bounds the controller's unacknowledged-event ledger, so a consumer that
  /// drains events but never acknowledges them cannot grow memory without
  /// limit.
  pub event_queue_capacity: usize,
}

impl Default for AttachmentControllerOptions {
  fn default() -> Self {
    Self {
      history_compression: HistoryCompression::None,
      renderer_starts_compatible: true,
      reacquire_input_lease: false,
      reacquire_layout_lease: false,
      resize_after_layout_reacquire: None,
      command_queue_capacity: 64,
      event_queue_capacity: 128,
    }
  }
}

/// How the payload covers its half-open range in the original PTY byte stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvanceKind {
  /// Exact output bytes. The byte count must match the range.
  Raw,
  /// Atomic VT repaint replacing a longer range of screen-only redraws.
  Repaint,
}

/// An ordered event delivered by an [`AttachmentController`].
///
/// A replacement establishes the base for subsequent advances and history.
/// Only replacements and advances move the live byte cursor. Legacy geometry
/// changes update the parser grid independently of the client's viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentEvent {
  Replace {
    checkpoint: TerminalCheckpoint,
    history: TerminalHistorySnapshot,
    history_manifest: Option<TerminalHistoryManifest>,
    history_gap: bool,
  },
  /// Verified primary rows at a prior replacement. Install off-screen and
  /// replay intervening advances before publication. Never rewind live state.
  HistoryReady {
    snapshot_id: String,
    rows: Arc<[TerminalHistoryRow]>,
  },
  Advance {
    kind: AdvanceKind,
    sequence_start: u64,
    sequence_end: u64,
    data: Vec<u8>,
  },
  PtyGeometryChanged {
    terminal_size: TerminalSize,
    observed_sequence: u64,
  },
  /// Latest server-owned view, including saved geometry and zoom state.
  ViewChanged {
    view: ctmux_proto::ViewInfo,
  },
  /// A pane resize acknowledgement correlated with its queued request.
  PaneResizeResult {
    request_id: String,
    outcome: ctmux_proto::PaneResizeOutcome,
  },
  /// A correlated pane move result; the presenter decides which view to adopt.
  PaneMoveResult {
    request_id: String,
    outcome: ctmux_proto::PaneMoveOutcome,
  },
  LeaseStatus {
    lease: LeaseKind,
    status: LeaseStatus,
    notification: bool,
  },
  ShellStateChanged {
    state: ShellState,
  },
  HeartbeatAck {
    nonce: u64,
  },
  /// A non-fatal daemon rejection of an input or layout action.
  ServerError {
    code: ErrorCode,
    message: String,
  },
  SessionEnded {
    session_id: String,
    exit_code: Option<u32>,
  },
  Exited {
    exit: AttachExit,
  },
}

/// Current attachment-local lease state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentLeases {
  pub input: LeaseStatus,
  pub layout: LeaseStatus,
}

/// A cloneable, thread-safe state cache maintained by an attachment controller.
///
/// Its `resume_sequence` is the only value a reconnecting caller should use as
/// `AttachRequest::resume_from`. It advances only when a presentation layer
/// acknowledges a checkpoint, contiguous raw output or a screen delta. Receiving
/// bytes from the daemon or advisory shell metadata cannot advance the cursor.
#[derive(Debug, Clone)]
pub struct AttachmentState {
  received_sequence: Arc<AtomicU64>,
  resume_sequence: Arc<RwLock<Option<u64>>>,
  leases: Arc<RwLock<AttachmentLeases>>,
  terminal_size: Arc<RwLock<TerminalSize>>,
  shell_state_cache: ShellStateCache,
  metrics: metrics::Metrics,
}

impl AttachmentState {
  fn from_attached(attached: &AttachedSession) -> Self {
    let terminal_size = attached.checkpoint.as_ref().map_or_else(
      || attached.session.terminal_size.clone(),
      |checkpoint| checkpoint.terminal_size.clone(),
    );
    Self {
      received_sequence: Arc::new(AtomicU64::new(attached.replay_from)),
      resume_sequence: Arc::new(RwLock::new(
        attached
          .checkpoint
          .is_none()
          .then_some(attached.replay_from),
      )),
      leases: Arc::new(RwLock::new(AttachmentLeases {
        input: attached.input_lease.clone(),
        layout: attached.layout_lease.clone(),
      })),
      terminal_size: Arc::new(RwLock::new(terminal_size)),
      shell_state_cache: attached.shell_state_cache(),
      metrics: metrics::Metrics::default(),
    }
  }

  /// Returns the raw byte sequence most recently accepted from the daemon.
  ///
  /// This can be ahead of the presentation layer and is never safe as a
  /// reconnect cursor on its own.
  #[must_use]
  pub fn received_sequence(&self) -> u64 {
    self.received_sequence.load(Ordering::Acquire)
  }

  /// Returns traffic, local presentation lag, and negotiated session statistics.
  #[must_use]
  pub fn statistics(&self) -> AttachmentStatistics {
    self.metrics.snapshot()
  }

  /// Returns the raw byte sequence the presentation layer has applied.
  ///
  /// Use this value for `AttachRequest::resume_from` after a disconnect.
  #[must_use]
  pub fn resume_sequence(&self) -> Option<u64> {
    match self.resume_sequence.read() {
      Ok(resume_sequence) => *resume_sequence,
      Err(poisoned) => *poisoned.into_inner(),
    }
  }

  /// Returns [`Self::resume_sequence`].
  ///
  /// This compatibility spelling intentionally means the safe, applied cursor,
  /// not the newest bytes received from the daemon.
  #[must_use]
  pub fn next_sequence(&self) -> Option<u64> {
    self.resume_sequence()
  }

  /// Returns current input and layout statuses as observed by this attachment.
  #[must_use]
  pub fn leases(&self) -> AttachmentLeases {
    match self.leases.read() {
      Ok(leases) => leases.clone(),
      Err(poisoned) => poisoned.into_inner().clone(),
    }
  }

  /// Returns the last authoritative PTY geometry received by this attachment.
  #[must_use]
  pub fn terminal_size(&self) -> TerminalSize {
    match self.terminal_size.read() {
      Ok(terminal_size) => terminal_size.clone(),
      Err(poisoned) => poisoned.into_inner().clone(),
    }
  }

  /// Returns the shared current shell-awareness cache.
  #[must_use]
  pub fn shell_state_cache(&self) -> ShellStateCache {
    self.shell_state_cache.clone()
  }

  fn set_lease(&self, lease: LeaseKind, status: LeaseStatus) {
    let mut leases = match self.leases.write() {
      Ok(leases) => leases,
      Err(poisoned) => poisoned.into_inner(),
    };
    match lease {
      LeaseKind::Input => leases.input = status,
      LeaseKind::Layout => leases.layout = status,
    }
  }

  fn mark_lease_not_owned(&self, lease: LeaseKind) {
    let mut leases = match self.leases.write() {
      Ok(leases) => leases,
      Err(poisoned) => poisoned.into_inner(),
    };
    match lease {
      LeaseKind::Input => leases.input.owned_by_client = false,
      LeaseKind::Layout => leases.layout.owned_by_client = false,
    }
  }

  fn lease_status(&self, lease: LeaseKind) -> LeaseStatus {
    let leases = self.leases();
    match lease {
      LeaseKind::Input => leases.input,
      LeaseKind::Layout => leases.layout,
    }
  }

  fn set_terminal_size(&self, terminal_size: TerminalSize) {
    let mut cached_size = match self.terminal_size.write() {
      Ok(terminal_size) => terminal_size,
      Err(poisoned) => poisoned.into_inner(),
    };
    *cached_size = terminal_size;
  }

  fn set_received_sequence(&self, received_sequence: u64) {
    self
      .received_sequence
      .store(received_sequence, Ordering::Release);
  }

  fn set_resume_sequence(&self, resume_sequence: Option<u64>) {
    let mut cached_sequence = match self.resume_sequence.write() {
      Ok(resume_sequence) => resume_sequence,
      Err(poisoned) => poisoned.into_inner(),
    };
    *cached_sequence = resume_sequence;
  }
}

/// Commands a presentation layer may submit to an active attachment.
///
/// Heartbeats are intentionally absent: they are generated by the controller.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AttachmentCommand {
  Input {
    data: Vec<u8>,
    revision: u64,
    terminal_reply: bool,
  },
  SetDeliveryMode {
    mode: DeliveryMode,
  },
  Resize {
    terminal_size: TerminalSize,
  },
  SetViewZoom {
    terminal_id: Option<String>,
  },
  ResizePane {
    terminal_id: String,
    direction: ResizeDirection,
    amount: u16,
    request_id: String,
  },
  ResizeDivider {
    divider: ctmux_proto::DividerResize,
    request_id: String,
  },
  SwapPane {
    target: ctmux_proto::PaneTarget,
    previous: bool,
    request_id: String,
  },
  BreakPane {
    target: ctmux_proto::PaneTarget,
    name: Option<String>,
    request_id: String,
  },
  AcquireLease {
    lease: LeaseKind,
  },
  RequestInput {
    request: InputRequest,
    expected_revision: u64,
  },
  RespondInput {
    request_id: u64,
    decision: InputDecision,
  },
  ReleaseLease {
    lease: LeaseKind,
  },
  RequestCheckpoint {
    history_rows: Option<u64>,
  },
  Detach,
}

/// Confirms that a renderer has applied one ordered presentation event.
///
/// The controller uses these local messages both to determine the safe
/// reconnect cursor and to publish coalesced delivery progress to ctmuxd. A
/// renderer never writes protocol frames itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresentationAck {
  Output { sequence_end: u64 },
  Checkpoint { sequence: u64 },
  CheckpointIncompatible { sequence: u64 },
  Geometry { observed_sequence: u64 },
  GeometryIncompatible { observed_sequence: u64 },
}

struct PresentationAcknowledgement {
  acknowledgement: PresentationAck,
  completion: oneshot::Sender<Result<(), AttachmentAcknowledgementError>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPresentation {
  Output { sequence_end: u64 },
  Checkpoint { sequence: u64 },
  Geometry { observed_sequence: u64 },
}

struct TrackedPresentation {
  presentation: PendingPresentation,
  receipt: metrics::PresentationReceipt,
}

/// Failure to queue a presentation command locally.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AttachmentCommandError {
  #[error("this attachment does not own the input lease")]
  InputLeaseRequired,
  #[error("input borrowing and handoff decisions require ctmux contract 1.5.35")]
  InputHandoffUnavailable,
  #[error("input borrowing requires a positive timeout")]
  InvalidBorrowTimeout,
  #[error("this attachment does not own the PTY layout lease")]
  LayoutLeaseRequired,
  #[error("checkpoint recovery requires ctmux contract 1.1.14")]
  CheckpointRecoveryUnavailable,
  #[error("history windows require ctmux contract 1.5.36 and a depth of 1 to 10000 rows")]
  InvalidHistoryWindow,
  #[error("view zoom requires ctmux contract 1.1.15")]
  ViewZoomUnavailable,
  #[error("pane resizing requires ctmux contract 1.1.16")]
  PaneResizeUnavailable,
  #[error("divider resizing requires ctmux contract 1.1.17")]
  DividerResizeUnavailable,
  #[error("pane moves require ctmux contract 1.1.19")]
  PaneMoveUnavailable,
  #[error("attachment controller is no longer running")]
  Closed,
}

/// Failure to apply a renderer acknowledgement in the attachment controller.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AttachmentAcknowledgementError {
  #[error("attachment controller is no longer running")]
  Closed,
  #[error("unexpected presentation acknowledgement {actual}; expected {expected}")]
  Rejected { expected: String, actual: String },
}

/// Cloneable command endpoint for an [`AttachmentController`].
///
/// A successful command method only means the request entered the local
/// ordered queue. The daemon remains authoritative; a race with lease loss is
/// reported later as [`AttachmentEvent::ServerError`]. Renderer
/// acknowledgement methods return only after the controller accepts the next
/// ordered presentation event and updates its renderer-applied resume state.
#[derive(Debug, Clone)]
pub struct AttachmentControl {
  protocol_version: ctl_core::protocol::ProtocolVersion,
  commands: mpsc::Sender<AttachmentCommand>,
  acknowledgements: mpsc::Sender<PresentationAcknowledgement>,
  state: AttachmentState,
}

impl AttachmentControl {
  /// Returns the state cache maintained by the controller.
  #[must_use]
  pub fn state(&self) -> AttachmentState {
    self.state.clone()
  }

  /// Queues raw PTY input when this attachment currently owns input.
  ///
  /// # Errors
  ///
  /// Returns an error when input is not currently owned or the controller has
  /// already stopped.
  pub async fn input(&self, data: Vec<u8>) -> Result<(), AttachmentCommandError> {
    self.queue_input(data, None, false).await
  }

  /// Send a terminal-generated query reply without vetoing an input request
  /// or extending a borrower's idle timeout.
  ///
  /// # Errors
  /// Returns the same errors as [`Self::input`].
  pub async fn terminal_reply(&self, data: Vec<u8>) -> Result<(), AttachmentCommandError> {
    self.queue_input(data, None, true).await
  }

  /// Keep a renderer queue bound to the input turn it observed.
  ///
  /// # Errors
  /// Rejects stale input, loss of ownership and a closed command channel.
  pub async fn input_for_lease(
    &self,
    data: Vec<u8>,
    revision: u64,
    terminal_reply: bool,
  ) -> Result<(), AttachmentCommandError> {
    self.queue_input(data, Some(revision), terminal_reply).await
  }

  async fn queue_input(
    &self,
    data: Vec<u8>,
    expected: Option<u64>,
    terminal_reply: bool,
  ) -> Result<(), AttachmentCommandError> {
    let status = self.state.lease_status(LeaseKind::Input);
    let revision = if self.supports_input_handoff() {
      status.input_revision()
    } else {
      0
    };
    if !status.owned_by_client || expected.is_some_and(|value| value != revision) {
      return Err(AttachmentCommandError::InputLeaseRequired);
    }
    self
      .send(AttachmentCommand::Input {
        data,
        revision,
        terminal_reply: terminal_reply && self.supports_input_handoff(),
      })
      .await
  }

  /// Selects delivery for this attachment. Older contracts keep streaming raw
  /// output. A switch back to streaming may still leave screen deltas in flight.
  ///
  /// # Errors
  ///
  /// Returns an error if the command is supported and the controller has stopped.
  pub async fn set_delivery_mode(&self, mode: DeliveryMode) -> Result<(), AttachmentCommandError> {
    if !ctmux_proto::supports_state_delivery(self.protocol_version) {
      return Ok(());
    }
    self.send(AttachmentCommand::SetDeliveryMode { mode }).await
  }

  /// Queues an explicit PTY resize when this attachment currently owns layout.
  ///
  /// # Errors
  ///
  /// Returns an error when layout is not currently owned or the controller has
  /// already stopped.
  pub async fn resize(&self, terminal_size: TerminalSize) -> Result<(), AttachmentCommandError> {
    if !self.state.lease_status(LeaseKind::Layout).owned_by_client {
      return Err(AttachmentCommandError::LayoutLeaseRequired);
    }
    self.send(AttachmentCommand::Resize { terminal_size }).await
  }

  /// Whether the negotiated contract supports server-owned view zoom.
  #[must_use]
  pub fn supports_view_zoom(&self) -> bool {
    ctmux_proto::supports_view_zoom(self.protocol_version)
  }

  /// Queues view zoom or restores the split layout with `None`.
  ///
  /// # Errors
  /// Returns an error when the contract lacks zoom, layout is not owned, or
  /// the controller has stopped. The daemon validates terminal membership.
  pub async fn set_view_zoom(
    &self,
    terminal_id: Option<String>,
  ) -> Result<(), AttachmentCommandError> {
    if !self.supports_view_zoom() {
      return Err(AttachmentCommandError::ViewZoomUnavailable);
    }
    if !self.state.lease_status(LeaseKind::Layout).owned_by_client {
      return Err(AttachmentCommandError::LayoutLeaseRequired);
    }
    self
      .send(AttachmentCommand::SetViewZoom { terminal_id })
      .await
  }

  /// Whether the negotiated contract supports keyboard pane resizing.
  #[must_use]
  pub fn supports_pane_resize(&self) -> bool {
    ctmux_proto::supports_pane_resize(self.protocol_version)
  }

  /// Whether the negotiated contract supports an exact mouse divider target.
  #[must_use]
  pub fn supports_divider_resize(&self) -> bool {
    ctmux_proto::supports_divider_resize(self.protocol_version)
  }

  /// Whether checkpoints retain application-requested modified-key modes.
  #[must_use]
  pub fn supports_extended_keys(&self) -> bool {
    ctmux_proto::supports_extended_keys(self.protocol_version)
  }

  /// Whether the negotiated contract supports atomic attached pane moves.
  #[must_use]
  pub fn supports_pane_moves(&self) -> bool {
    ctmux_proto::supports_pane_moves(self.protocol_version)
  }

  /// Queues a swap with the previous or next pane in the source layout.
  ///
  /// The daemon validates source identity, revision, membership, and ownership
  /// together. Results retain the request ID without adopting topology locally.
  ///
  /// # Errors
  /// Returns an error when the contract lacks pane moves, layout is not owned,
  /// or the controller has stopped.
  pub async fn swap_pane(
    &self,
    target: ctmux_proto::PaneTarget,
    previous: bool,
    request_id: String,
  ) -> Result<(), AttachmentCommandError> {
    self.check_pane_move()?;
    self
      .send(AttachmentCommand::SwapPane {
        target,
        previous,
        request_id,
      })
      .await
  }

  /// Queues promotion of a pane into a new flat session, retaining its process.
  ///
  /// The correlated result includes both the remaining source and new view.
  /// The presenter decides whether to follow the promoted pane.
  ///
  /// # Errors
  /// Returns an error when the contract lacks pane moves, layout is not owned,
  /// or the controller has stopped. The daemon validates the requested name.
  pub async fn break_pane(
    &self,
    target: ctmux_proto::PaneTarget,
    name: Option<String>,
    request_id: String,
  ) -> Result<(), AttachmentCommandError> {
    self.check_pane_move()?;
    self
      .send(AttachmentCommand::BreakPane {
        target,
        name,
        request_id,
      })
      .await
  }

  fn check_pane_move(&self) -> Result<(), AttachmentCommandError> {
    if !self.supports_pane_moves() {
      return Err(AttachmentCommandError::PaneMoveUnavailable);
    }
    if !self.state.lease_status(LeaseKind::Layout).owned_by_client {
      return Err(AttachmentCommandError::LayoutLeaseRequired);
    }
    Ok(())
  }

  /// Queues movement of the focused pane's nearest divider in cell units.
  ///
  /// The daemon validates membership and minimum pane sizes, atomically clears
  /// zoom after a movement, and acknowledges through `PaneResizeResult` using
  /// the supplied request ID. A clamped no-op preserves the current view.
  ///
  /// # Errors
  /// Returns an error when the contract lacks resizing, layout is not owned,
  /// or the controller has stopped.
  pub async fn resize_pane(
    &self,
    terminal_id: String,
    direction: ResizeDirection,
    amount: u16,
    request_id: String,
  ) -> Result<(), AttachmentCommandError> {
    if !self.supports_pane_resize() {
      return Err(AttachmentCommandError::PaneResizeUnavailable);
    }
    if !self.state.lease_status(LeaseKind::Layout).owned_by_client {
      return Err(AttachmentCommandError::LayoutLeaseRequired);
    }
    self
      .send(AttachmentCommand::ResizePane {
        terminal_id,
        direction,
        amount,
        request_id,
      })
      .await
  }

  /// Queues movement of a specific split divider to an absolute canvas cell.
  ///
  /// The daemon validates the view identity, revision, and split path before
  /// moving adjacent subtrees. Results use the existing correlated resize event.
  ///
  /// # Errors
  /// Returns an error when the contract lacks resizing, layout is not owned,
  /// or the controller has stopped. Stale views are rejected by the daemon.
  pub async fn resize_divider(
    &self,
    divider: ctmux_proto::DividerResize,
    request_id: String,
  ) -> Result<(), AttachmentCommandError> {
    if !self.supports_divider_resize() {
      return Err(AttachmentCommandError::DividerResizeUnavailable);
    }
    if !self.state.lease_status(LeaseKind::Layout).owned_by_client {
      return Err(AttachmentCommandError::LayoutLeaseRequired);
    }
    self
      .send(AttachmentCommand::ResizeDivider {
        divider,
        request_id,
      })
      .await
  }

  /// Asks the daemon to acquire an unheld input or layout lease.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has already stopped.
  pub async fn acquire_lease(&self, lease: LeaseKind) -> Result<(), AttachmentCommandError> {
    self.request_lease(lease).await
  }

  /// Request input or layout ownership; the outcome arrives as a lease event.
  ///
  /// Success means the command was queued, not that ownership was granted.
  /// # Errors
  /// Returns an error when the controller has already stopped.
  pub async fn request_lease(&self, lease: LeaseKind) -> Result<(), AttachmentCommandError> {
    self.send(AttachmentCommand::AcquireLease { lease }).await
  }

  /// Whether this connection can negotiate input with another writer.
  #[must_use]
  pub fn supports_input_handoff(&self) -> bool {
    ctmux_proto::supports_input_handoff(self.protocol_version)
  }

  /// Explicitly request permanent ownership, or reclaim input lent by this
  /// attachment. Earlier contracts can still acquire a free input lease.
  /// Wait for an owned [`AttachmentEvent::LeaseStatus`] before writing.
  ///
  /// # Errors
  /// Returns an error if the controller has stopped.
  pub async fn acquire_input(&self) -> Result<(), AttachmentCommandError> {
    self.request_input(InputRequest::Acquire).await
  }

  /// Request temporary input. The timeout starts at grant. Release early
  /// with [`Self::release_lease`] and [`LeaseKind::Input`].
  ///
  /// # Errors
  /// Rejects zero timeouts, unsupported connections and a stopped controller.
  pub async fn borrow_input(&self, timeout: BorrowTimeout) -> Result<(), AttachmentCommandError> {
    self.request_input(InputRequest::Borrow { timeout }).await
  }

  async fn request_input(&self, request: InputRequest) -> Result<(), AttachmentCommandError> {
    if !self.supports_input_handoff() {
      return match request {
        InputRequest::Acquire => self.request_lease(LeaseKind::Input).await,
        InputRequest::Borrow { .. } => Err(AttachmentCommandError::InputHandoffUnavailable),
      };
    }
    if let InputRequest::Borrow { timeout } = request
      && timeout.milliseconds() == 0
    {
      return Err(AttachmentCommandError::InvalidBorrowTimeout);
    }
    let expected_revision = self.state.lease_status(LeaseKind::Input).input_revision();
    self
      .send(AttachmentCommand::RequestInput {
        request,
        expected_revision,
      })
      .await
  }

  /// Allow or decline as the current writer, or cancel as the requester.
  /// The daemon checks the pending ID and caller's role under the input lock.
  ///
  /// # Errors
  /// Rejects unsupported connections and a stopped controller.
  pub async fn respond_input(
    &self,
    request_id: u64,
    decision: InputDecision,
  ) -> Result<(), AttachmentCommandError> {
    if !self.supports_input_handoff() {
      return Err(AttachmentCommandError::InputHandoffUnavailable);
    }
    self
      .send(AttachmentCommand::RespondInput {
        request_id,
        decision,
      })
      .await
  }

  /// Releases this attachment's input or layout lease.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has already stopped.
  pub async fn release_lease(&self, lease: LeaseKind) -> Result<(), AttachmentCommandError> {
    self.send(AttachmentCommand::ReleaseLease { lease }).await
  }

  /// Gracefully detaches without ending the persistent remote session.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has already stopped.
  pub async fn detach(&self) -> Result<(), AttachmentCommandError> {
    self.send(AttachmentCommand::Detach).await
  }

  /// Requests an authoritative recovery boundary without changing leases.
  ///
  /// # Errors
  /// Returns an error when this attachment has already closed.
  pub async fn request_checkpoint(&self) -> Result<(), AttachmentCommandError> {
    if self.protocol_version == ctmux_proto::CONTRACT_V1_0_13 {
      return Err(AttachmentCommandError::CheckpointRecoveryUnavailable);
    }
    self
      .send(AttachmentCommand::RequestCheckpoint { history_rows: None })
      .await
  }

  /// Request a new screen and a matching suffix of primary scrollback.
  ///
  /// # Errors
  /// Returns an error for an unsupported depth or contract, or a closed attachment.
  pub async fn request_history_rows(&self, rows: u64) -> Result<(), AttachmentCommandError> {
    if !ctmux_proto::valid_history_window(self.protocol_version, rows) {
      return Err(AttachmentCommandError::InvalidHistoryWindow);
    }
    self
      .send(AttachmentCommand::RequestCheckpoint {
        history_rows: Some(rows),
      })
      .await
  }

  /// Queue a speculative expansion without delaying input or a rendering tick.
  /// A busy command queue can be retried while the viewer still needs rows.
  #[must_use]
  pub fn try_request_history_rows(&self, rows: u64) -> bool {
    ctmux_proto::valid_history_window(self.protocol_version, rows)
      && self
        .commands
        .try_send(AttachmentCommand::RequestCheckpoint {
          history_rows: Some(rows),
        })
        .is_ok()
  }

  /// Acknowledges that the renderer applied an `output` or `screen_delta` event
  /// through this exact sequence end.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has stopped or this does not match
  /// the next ordered presentation event.
  pub async fn acknowledge_output(
    &self,
    sequence_end: u64,
  ) -> Result<(), AttachmentAcknowledgementError> {
    self
      .acknowledge(PresentationAck::Output { sequence_end })
      .await
  }

  /// Acknowledges that the renderer reset/applied a `checkpoint` event.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has stopped or this does not match
  /// the next ordered presentation event.
  pub async fn acknowledge_checkpoint(
    &self,
    sequence: u64,
  ) -> Result<(), AttachmentAcknowledgementError> {
    self
      .acknowledge(PresentationAck::Checkpoint { sequence })
      .await
  }

  /// Records a checkpoint that was displayed but not applied to a compatible
  /// terminal grid.
  ///
  /// Later output acknowledgements remain bookkeeping only; reconnect will
  /// keep omitting `resume_from` until a compatible checkpoint is applied.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has stopped or this does not match
  /// the next ordered presentation event.
  pub async fn acknowledge_checkpoint_incompatible(
    &self,
    sequence: u64,
  ) -> Result<(), AttachmentAcknowledgementError> {
    self
      .acknowledge(PresentationAck::CheckpointIncompatible { sequence })
      .await
  }

  /// Acknowledges that the renderer applied an ordered PTY geometry change.
  ///
  /// Geometry does not advance the raw resume cursor, but acknowledgement
  /// prevents a later output acknowledgement from overtaking the resize.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has stopped or this does not match
  /// the next ordered presentation event.
  pub async fn acknowledge_geometry(
    &self,
    observed_sequence: u64,
  ) -> Result<(), AttachmentAcknowledgementError> {
    self
      .acknowledge(PresentationAck::Geometry { observed_sequence })
      .await
  }

  /// Records an observed geometry transition that this renderer cannot apply.
  ///
  /// This removes the event from the ordered acknowledgement queue but keeps
  /// the reconnect cursor absent until a later checkpoint is successfully
  /// applied. Use it for a presentation such as a raw terminal that cannot
  /// adopt the daemon's PTY grid without changing its local viewport.
  ///
  /// # Errors
  ///
  /// Returns an error when the controller has stopped or this does not match
  /// the next ordered presentation event.
  pub async fn acknowledge_geometry_incompatible(
    &self,
    observed_sequence: u64,
  ) -> Result<(), AttachmentAcknowledgementError> {
    self
      .acknowledge(PresentationAck::GeometryIncompatible { observed_sequence })
      .await
  }

  async fn acknowledge(
    &self,
    acknowledgement: PresentationAck,
  ) -> Result<(), AttachmentAcknowledgementError> {
    let (completion, completed) = oneshot::channel();
    self
      .acknowledgements
      .send(PresentationAcknowledgement {
        acknowledgement,
        completion,
      })
      .await
      .map_err(|_error| AttachmentAcknowledgementError::Closed)?;
    completed
      .await
      .unwrap_or(Err(AttachmentAcknowledgementError::Closed))
  }

  async fn send(&self, command: AttachmentCommand) -> Result<(), AttachmentCommandError> {
    self
      .commands
      .send(command)
      .await
      .map_err(|_error| AttachmentCommandError::Closed)
  }
}

/// Ordered event receiver for an [`AttachmentController`].
#[derive(Debug)]
pub struct AttachmentEvents {
  receiver: mpsc::Receiver<AttachmentEvent>,
}

impl AttachmentEvents {
  /// Waits for the next ordered attachment event.
  pub async fn recv(&mut self) -> Option<AttachmentEvent> {
    self.receiver.recv().await
  }

  /// Attempts to receive an already-buffered attachment event.
  ///
  /// # Errors
  ///
  /// Returns `Empty` when no event is buffered or `Disconnected` after the
  /// controller closes the event stream.
  pub fn try_recv(&mut self) -> Result<AttachmentEvent, mpsc::error::TryRecvError> {
    self.receiver.try_recv()
  }
}

/// Renderer-neutral attachment driver.
///
/// Construct it after [`begin_attach`], then run it in a task appropriate for
/// the host runtime. The stream remains generic so local IPC and an injected
/// `ctl` byte stream use exactly the same attachment semantics.
pub struct AttachmentController<S> {
  stream: Option<S>,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  state: AttachmentState,
  liveness: AttachmentLiveness,
  options: AttachmentControllerOptions,
  commands: Option<mpsc::Receiver<AttachmentCommand>>,
  acknowledgements: Option<mpsc::Receiver<PresentationAcknowledgement>>,
  events: mpsc::Sender<AttachmentEvent>,
  initial_checkpoint: Option<CheckpointDelivery>,
  history_transfer: Option<history_sync::HistoryTransfer>,
  history_baseline: Option<history_sync::HistoryBaseline>,
  pending_history: Option<AttachmentEvent>,
  history_started: bool,
  history_requests: Option<watch::Sender<Option<ClientMessage>>>,
  history_received: Option<watch::Sender<Option<ClientMessage>>>,
  history_cache: Option<AttachmentHistoryCache>,
  history_cache_lookup: Option<HistoryCacheLookup>,
  history_cache_write: Option<JoinHandle<()>>,
  /// A renderer may continue to present raw bytes after declaring a geometry
  /// incompatible, but it cannot resume safely until a checkpoint is applied.
  renderer_requires_checkpoint: bool,
  pending_presentations: VecDeque<TrackedPresentation>,
}

#[derive(Clone)]
struct AttachmentHistoryCache {
  store: history_cache::HistoryCache,
  session_id: String,
  terminal_id: String,
}

struct HistoryCacheLookup {
  snapshot_id: String,
  deadline: Instant,
  task: JoinHandle<Option<Vec<u8>>>,
}

struct CheckpointDelivery {
  checkpoint: TerminalCheckpoint,
  history: TerminalHistorySnapshot,
  history_manifest: Option<TerminalHistoryManifest>,
  history_gap: bool,
  receipt: metrics::PresentationReceipt,
}

/// Performs the versioned `ctmux` handshake over any bidirectional stream.
///
/// # Errors
///
/// Returns liveness metadata after a successful handshake, or an error when
/// the transport fails, the daemon rejects the request, or its reply is
/// malformed.
pub async fn handshake<S>(
  stream: &mut S,
  identity: &ClientIdentity,
) -> Result<HandshakeInfo, ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  write_frame(
    stream,
    &ClientMessage::Handshake {
      protocol: ctmux_proto::protocol_offer(),
      client_name: identity.name.clone(),
      client_version: identity.version.clone(),
    },
  )
  .await?;

  match read_response(stream).await? {
    ServerMessage::HandshakeAccepted {
      protocol_version,
      protocols,
      server_version,
      build,
      heartbeat_interval_ms,
      attachment_liveness_timeout_ms,
      ..
    } if ctmux_proto::protocol_offer().accepts(protocol_version)
      && ctl_core::component::protocols_are_valid(&protocols)
      && protocols
        .iter()
        .any(|protocol| protocol.name == "ctmux" && protocol.supports(protocol_version)) =>
    {
      attachment_liveness(heartbeat_interval_ms, attachment_liveness_timeout_ms).map(
        |attachment_liveness| HandshakeInfo {
          server_version,
          protocol_version,
          protocols,
          build,
          attachment_liveness,
        },
      )
    }
    response => Err(unexpected("handshake_accepted", &response)),
  }
}

/// Sends a single non-attachment request over any supported transport.
///
/// The stream is consumed because one-shot `ctmux` requests complete after the
/// daemon sends their response.
///
/// # Errors
///
/// Returns an error when the handshake, request, or response fails.
pub async fn request<S>(
  mut stream: S,
  identity: &ClientIdentity,
  message: ClientMessage,
) -> Result<ServerMessage, ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  // A one-shot write may contain sensitive input. Check compatibility here
  // so raw request callers have the same protection as the typed client.
  if matches!(&message, ClientMessage::SendPane { data, .. } if !data.is_valid()) {
    return Err(ClientError::InvalidPaneInput);
  }
  let negotiated = handshake(&mut stream, identity).await?;
  if matches!(message, ClientMessage::SendPane { .. })
    && !ctmux_proto::supports_pane_send(negotiated.protocol_version)
  {
    return Err(ClientError::UnsupportedPaneSend(
      negotiated.protocol_version,
    ));
  }
  write_frame(&mut stream, &message).await?;
  read_response(&mut stream).await
}

/// Retrieves the current shell-awareness state without attaching to a session.
///
/// The daemon applies its command-line visibility policy to the returned
/// snapshot.
///
/// # Errors
///
/// Returns an error when the handshake, request, or response fails, or when
/// the daemon returns an unexpected response.
pub async fn get_shell_state<S>(
  stream: S,
  identity: &ClientIdentity,
  session: impl Into<String>,
) -> Result<SessionShellState, ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  match request(
    stream,
    identity,
    ClientMessage::GetShellState {
      session: session.into(),
    },
  )
  .await?
  {
    ServerMessage::ShellStateResponse {
      session,
      shell_state,
    } => Ok(SessionShellState {
      session,
      shell_state,
    }),
    response => Err(unexpected("shell_state_response", &response)),
  }
}

/// Opens an attachment over any supported transport.
///
/// The caller retains the stream and passes it to [`attach_interactive`] or a
/// custom renderer after this function returns.
///
/// # Errors
///
/// Returns an error when the handshake or attach request fails, or when the
/// daemon's first attachment message is not `attached`.
pub async fn begin_attach<S>(
  stream: S,
  identity: &ClientIdentity,
  request: AttachRequest,
) -> Result<(S, AttachedSession), ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let message = ClientMessage::AttachSession {
    session: request.session,
    resume_from: request.resume_from,
    terminal_size: request.terminal_size,
    request_input_lease: request.request_input_lease,
    request_layout_lease: request.request_layout_lease,
    request_command_line: request.request_command_line,
    request_running_command: request.request_running_command,
    presentation_window_bytes: request.presentation_window_bytes,
  };
  begin_attachment(stream, identity, message, request.history_rows).await
}

/// Rebinds a replacement transport to a recently disconnected attachment.
///
/// The daemon validates the opaque token, supersedes the prior transport, and
/// preserves the logical attachment's existing leases. `resume_from` remains
/// renderer-owned and independently determines raw output replay.
///
/// # Errors
///
/// Returns an error when the handshake fails, the token is invalid or
/// expired, or the daemon's first attachment message is malformed.
pub async fn resume_attach<S>(
  stream: S,
  identity: &ClientIdentity,
  attachment_token: String,
  request: AttachRequest,
) -> Result<(S, AttachedSession), ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let message = ClientMessage::ResumeAttachment {
    session: request.session,
    attachment_token,
    resume_from: request.resume_from,
    terminal_size: request.terminal_size,
    request_command_line: request.request_command_line,
    request_running_command: request.request_running_command,
    presentation_window_bytes: request.presentation_window_bytes,
  };
  begin_attachment(stream, identity, message, request.history_rows).await
}

async fn begin_attachment<S>(
  mut stream: S,
  identity: &ClientIdentity,
  message: ClientMessage,
  history_rows: Option<u64>,
) -> Result<(S, AttachedSession), ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let handshake = handshake(&mut stream, identity).await?;
  let client_identity = ctmux_proto::supports_client_presence(handshake.protocol_version)
    .then(|| ctl_core::presence::local_identity(&identity.name, &identity.version));
  write_frame(
    &mut stream,
    &ctmux_proto::OpeningRequest {
      history_rows: history_rows
        .filter(|_| ctmux_proto::supports_history_window(handshake.protocol_version)),
      request: message,
      client_identity,
    },
  )
  .await?;

  let response = read_response(&mut stream).await?;
  let ServerMessage::Attached {
    attachment_token,
    session,
    replay_from,
    history_gap,
    checkpoint,
    history,
    history_manifest,
    terminal_size_mismatch,
    input_lease,
    layout_lease,
    shell_state,
    ..
  } = response
  else {
    return Err(unexpected("attached", &response));
  };

  Ok((
    stream,
    AttachedSession {
      attachment_token,
      session,
      replay_from,
      history_gap,
      checkpoint,
      history: history.map(|history| *history),
      history_manifest: history_manifest.map(|manifest| *manifest),
      terminal_size_mismatch,
      input_lease,
      layout_lease,
      shell_state_cache: ShellStateCache::new(shell_state.clone()),
      shell_state,
      liveness: handshake.attachment_liveness,
      handshake_info: handshake,
    },
  ))
}

impl<S> AttachmentController<S> {
  /// Creates a renderer-neutral controller for a completed attachment.
  ///
  /// The returned [`AttachmentControl`] can be cloned into a GUI input bridge,
  /// while [`AttachmentEvents`] stays with its renderer. Run the controller in
  /// a task; it remains generic over the selected local or remote transport.
  ///
  /// # Errors
  ///
  /// Returns an error when queue capacities are zero or the initial checkpoint
  /// cannot safely seed a renderer's ordered raw-output stream.
  pub fn new(
    stream: S,
    attached: &AttachedSession,
    options: AttachmentControllerOptions,
  ) -> Result<(Self, AttachmentControl, AttachmentEvents), ClientError> {
    if options.command_queue_capacity == 0 || options.event_queue_capacity == 0 {
      return Err(ClientError::InvalidAttachmentQueueCapacity {
        command_queue_capacity: options.command_queue_capacity,
        event_queue_capacity: options.event_queue_capacity,
      });
    }
    match (attached.checkpoint.as_ref(), attached.history.as_ref()) {
      (Some(checkpoint), Some(history)) => {
        validate_checkpoint_bundle(checkpoint, history)?;
        if checkpoint.sequence != attached.replay_from {
          return Err(ClientError::InvalidInitialCheckpointSequence {
            checkpoint_sequence: checkpoint.sequence,
            replay_from: attached.replay_from,
          });
        }
      }
      (None, None) => {}
      _ => return Err(ClientError::CheckpointHistoryPresenceMismatch),
    }

    let state = AttachmentState::from_attached(attached);
    let (command_sender, commands) = mpsc::channel(options.command_queue_capacity);
    let (acknowledgement_sender, acknowledgements) = mpsc::channel(options.event_queue_capacity);
    let (events, event_receiver) = mpsc::channel(options.event_queue_capacity);
    let initial_checkpoint = attached
      .checkpoint
      .as_ref()
      .zip(attached.history.as_ref())
      .map(|(checkpoint, history)| CheckpointDelivery {
        checkpoint: checkpoint.clone(),
        history: history.clone(),
        history_manifest: attached.history_manifest.clone().map(|mut manifest| {
          manifest.delta = None;
          manifest
        }),
        history_gap: attached.history_gap,
        receipt: state.metrics.presentation_received(),
      });
    let history_transfer = attached
      .history_manifest
      .clone()
      .map(|manifest| {
        history_sync::HistoryTransfer::new(
          manifest,
          attached
            .checkpoint
            .as_ref()
            .ok_or(ClientError::CheckpointHistoryPresenceMismatch)?,
          attached
            .history
            .as_ref()
            .ok_or(ClientError::CheckpointHistoryPresenceMismatch)?,
          attached.handshake_info.protocol_version,
        )
      })
      .transpose()?;
    let renderer_requires_checkpoint =
      !options.renderer_starts_compatible || attached.checkpoint.is_some();
    if renderer_requires_checkpoint {
      state.set_resume_sequence(None);
    }
    let control = AttachmentControl {
      protocol_version: attached.handshake_info.protocol_version,
      commands: command_sender,
      acknowledgements: acknowledgement_sender,
      state: state.clone(),
    };

    Ok((
      Self {
        stream: Some(stream),
        protocol_version: attached.handshake_info.protocol_version,
        state,
        liveness: attached.liveness,
        options,
        commands: Some(commands),
        acknowledgements: Some(acknowledgements),
        events,
        initial_checkpoint,
        history_transfer,
        history_baseline: None,
        pending_history: None,
        history_started: false,
        history_requests: None,
        history_received: None,
        history_cache: None,
        history_cache_lookup: None,
        history_cache_write: None,
        renderer_requires_checkpoint,
        pending_presentations: VecDeque::new(),
      },
      control,
      AttachmentEvents {
        receiver: event_receiver,
      },
    ))
  }

  /// Reuses validated local scrollback for this attachment's session and pane.
  #[must_use]
  pub fn with_history_cache(
    mut self,
    store: history_cache::HistoryCache,
    session_id: String,
    terminal_id: String,
  ) -> Self {
    self.history_cache = Some(AttachmentHistoryCache {
      store,
      session_id,
      terminal_id,
    });
    self
  }

  /// Returns the cloneable cache that survives a transport disconnect.
  ///
  /// Use [`AttachmentState::resume_sequence`] as the next
  /// [`AttachRequest::resume_from`] value after selecting a new transport and
  /// calling [`begin_attach`] again.
  #[must_use]
  pub fn state(&self) -> AttachmentState {
    self.state.clone()
  }

  /// Runs the controller until detach, session exit, connection loss, or a
  /// fatal protocol error.
  ///
  /// This method does not render terminal bytes, read local input, or choose a
  /// viewport. It serializes outgoing commands, sends heartbeats, validates
  /// contiguous raw sequence ranges, and forwards only ordered presentation
  /// events.
  ///
  /// # Errors
  ///
  /// Returns an error for malformed or unsupported protocol state, a fatal
  /// server error, or a non-I/O transport/codec failure. Ordinary EOF and I/O
  /// disconnects return [`AttachExitReason::ConnectionClosed`].
  pub async fn run(mut self) -> Result<AttachExit, ClientError>
  where
    S: AsyncRead + AsyncWrite + Unpin,
  {
    let Some(stream) = self.stream.take() else {
      return Err(ClientError::AttachmentControllerAlreadyRun);
    };
    let Some(commands) = self.commands.take() else {
      return Err(ClientError::AttachmentControllerAlreadyRun);
    };
    let Some(acknowledgements) = self.acknowledgements.take() else {
      return Err(ClientError::AttachmentControllerAlreadyRun);
    };
    let (reader, writer) = tokio::io::split(metrics::MeteredStream::new(
      stream,
      self.state.metrics.clone(),
    ));
    let (incoming_sender, incoming_receiver) = mpsc::channel(self.options.event_queue_capacity);
    let (writer_status_sender, writer_status_receiver) = mpsc::unbounded_channel();
    let (presentation_progress_sender, presentation_progress_receiver) = watch::channel(None);
    let (history_request_sender, history_request_receiver) = watch::channel(None);
    let (history_received_sender, history_received_receiver) = watch::channel(None);
    self.history_requests = Some(history_request_sender);
    self.history_received =
      supports_incremental_history(self.protocol_version).then_some(history_received_sender);
    let peer_activity = Arc::new(Mutex::new(Instant::now()));
    // A Stream request has no response barrier. Once opted in, the reader
    // must accept state frames already in transit, even after switching back.
    let state_delivery_requested = AtomicBool::new(false);
    let reader = read_server_messages(
      reader,
      incoming_sender,
      Arc::clone(&peer_activity),
      self.state.metrics.clone(),
      self.protocol_version,
      self.options.history_compression,
      &state_delivery_requested,
    );
    let peer_silence = wait_for_peer_silence(peer_activity, self.liveness.peer_timeout);
    let drain_timeout = self.liveness.peer_timeout;
    let writer = drive_attachment_writer(
      writer,
      self.state.clone(),
      self.liveness,
      self.options.clone(),
      &state_delivery_requested,
      AttachmentWriterChannels {
        commands,
        presentation_progress: presentation_progress_receiver,
        history_requests: history_request_receiver,
        history_received: history_received_receiver,
        statuses: writer_status_sender,
      },
    );
    // Keep liveness outside all I/O and presentation waits. A blackholed SSH
    // pipe may block a write forever, including the heartbeat meant to detect
    // that failure. Canceling these futures closes only this attachment.
    let result = {
      let driver = self.drive(
        incoming_receiver,
        acknowledgements,
        presentation_progress_sender,
        writer_status_receiver,
      );
      tokio::pin!(reader);
      tokio::pin!(writer);
      tokio::pin!(driver);
      tokio::pin!(peer_silence);
      let mut reader_finished = false;
      let mut writer_finished = false;
      let writer_drain = tokio::time::sleep(drain_timeout);
      tokio::pin!(writer_drain);
      loop {
        tokio::select! {
          biased;
          result = &mut driver => break Some(result),
          () = &mut reader, if !reader_finished => reader_finished = true,
          () = &mut writer, if !writer_finished => {
            writer_finished = true;
            // A failed final acknowledgement does not erase already-sent
            // output or SessionEnded. Keep reading, but bound the drain even
            // if a one-way peer continues sending without accepting writes.
            writer_drain.as_mut().reset(Instant::now() + drain_timeout);
          }
          () = &mut peer_silence => break None,
          () = &mut writer_drain, if writer_finished => break None,
        }
      }
    };
    if let Some(write) = self.history_cache_write.take() {
      let _ = write.await;
    }
    match result {
      Some(result) => result,
      None => Ok(self.finish(AttachExitReason::ConnectionClosed)),
    }
  }

  async fn drive(
    &mut self,
    mut incoming: mpsc::Receiver<IncomingServerMessage>,
    mut acknowledgements: mpsc::Receiver<PresentationAcknowledgement>,
    presentation_progress: watch::Sender<Option<u64>>,
    mut writer_statuses: mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<AttachExit, ClientError> {
    if let Some(CheckpointDelivery {
      checkpoint,
      history,
      history_manifest,
      history_gap,
      receipt,
    }) = self.initial_checkpoint.take()
    {
      let queued = self.enqueue_presentation(
        PendingPresentation::Checkpoint {
          sequence: checkpoint.sequence,
        },
        receipt,
      );
      debug_assert!(
        queued,
        "a non-zero event queue accepts the initial checkpoint"
      );
      match self
        .emit_event(
          AttachmentEvent::Replace {
            checkpoint,
            history,
            history_manifest,
            history_gap,
          },
          &mut writer_statuses,
        )
        .await?
      {
        ControllerAction::Continue => {}
        ControllerAction::Exit { reason, .. } => return Ok(self.finish(reason)),
      }
    }

    let mut acknowledgements_open = true;

    loop {
      let presentation_capacity_available =
        self.pending_presentations.len() < self.options.event_queue_capacity;
      let event_sender = self.events.clone();
      let event_capacity_available = event_sender.capacity() > 0;
      let history_pending = self.pending_history.is_some();
      let lookup_pending = self.history_cache_lookup.is_some();
      tokio::select! {
        error = writer_failure(&mut writer_statuses) => return Err(error),
        acknowledgement = acknowledgements.recv(), if acknowledgements_open => {
          match acknowledgement {
            Some(acknowledgement) => {
              if let Some(applied_sequence) =
                self.accept_presentation_acknowledgement_request(acknowledgement)?
              {
                presentation_progress.send_replace(Some(applied_sequence));
                if !self.history_started && self.history_transfer.as_ref().is_some_and(|transfer| transfer.sequence() <= applied_sequence) {
                  self.history_started = true;
                  self.start_history_transfer()?;
                }
              }
            }
            None => acknowledgements_open = false,
          }
        }
        cached = async {
          let lookup = self.history_cache_lookup.as_mut().expect("history cache lookup");
          tokio::time::timeout_at(lookup.deadline, &mut lookup.task).await
        }, if lookup_pending => {
          if cached.is_err() {
            // A slow local filesystem must not delay history for later checkpoints.
            self.history_cache = None;
          }
          self.finish_history_cache_lookup(cached.ok().and_then(Result::ok).flatten())?;
        }
        incoming_message = incoming.recv(), if presentation_capacity_available && event_capacity_available && !history_pending => {
          match incoming_message {
            Some(IncomingServerMessage::Message { message, receipt }) => {
              match self.process_server_message(*message, receipt, &mut writer_statuses).await? {
                ControllerAction::Continue => {}
                ControllerAction::Exit { reason, .. } => {
                  return Ok(self.finish(reason));
                }
              }
            }
            Some(IncomingServerMessage::ConnectionClosed) | None => {
              return Ok(self.finish(AttachExitReason::ConnectionClosed));
            }
            Some(IncomingServerMessage::Fatal(error)) => return Err(error),
          }
        }
        // Wait for channel capacity without blocking acknowledgement handling.
        // History completion never participates in the presentation ledger.
        permit = event_sender.reserve(), if history_pending || !event_capacity_available => {
          let Ok(permit) = permit else { return Ok(self.finish(AttachExitReason::Detached)); };
          if let Some(history) = self.pending_history.take() {
            permit.send(history);
          }
        }
      }
    }
  }

  async fn process_server_message(
    &mut self,
    message: ServerMessage,
    receipt: Option<metrics::PresentationReceipt>,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    match message {
      ServerMessage::Output {
        sequence_start,
        sequence_end,
        data,
      } => {
        self.accept_output(sequence_start, sequence_end, &data)?;
        self
          .deliver_output(
            sequence_end,
            AttachmentEvent::Advance {
              kind: crate::AdvanceKind::Raw,
              sequence_start,
              sequence_end,
              data,
            },
            receipt.expect("output receipt recorded by reader"),
            writer_statuses,
          )
          .await
      }
      ServerMessage::ScreenDelta {
        sequence_start,
        sequence_end,
        data,
      } => {
        self.accept_screen_delta(sequence_start, sequence_end, &data)?;
        self
          .deliver_output(
            sequence_end,
            AttachmentEvent::Advance {
              kind: crate::AdvanceKind::Repaint,
              sequence_start,
              sequence_end,
              data,
            },
            receipt.expect("screen delta receipt recorded by reader"),
            writer_statuses,
          )
          .await
      }
      ServerMessage::Checkpoint {
        checkpoint,
        history,
        history_manifest,
        history_gap,
      } => {
        self
          .process_checkpoint(
            checkpoint,
            *history,
            history_manifest.map(|manifest| *manifest),
            history_gap,
            receipt.expect("checkpoint receipt recorded by reader"),
            writer_statuses,
          )
          .await
      }
      ServerMessage::HistoryPage {
        snapshot_id,
        offset,
        data,
        next_offset,
      } => self.process_history_page(&snapshot_id, offset, &data, next_offset),
      ServerMessage::HistorySnapshotExpired { snapshot_id } => {
        self.expire_history_transfer(&snapshot_id);
        Ok(ControllerAction::Continue)
      }
      ServerMessage::HistoryDeltaUnavailable { snapshot_id } => {
        if let Some(transfer) = &mut self.history_transfer
          && transfer.snapshot_id() == snapshot_id
          && transfer.retry_full()
        {
          self.advance_history_transfer()?;
        }
        Ok(ControllerAction::Continue)
      }
      ServerMessage::PtyGeometryChanged {
        terminal_size,
        observed_sequence,
      } => {
        self
          .accept_geometry_change(
            terminal_size,
            observed_sequence,
            receipt.expect("geometry receipt recorded by reader"),
            writer_statuses,
          )
          .await
      }
      message => self.process_status_message(message, writer_statuses).await,
    }
  }

  async fn process_status_message(
    &mut self,
    message: ServerMessage,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    match message {
      message @ (ServerMessage::ViewSnapshot { .. }
      | ServerMessage::PaneResizeResult { .. }
      | ServerMessage::PaneMoveResult { .. }) => {
        self.process_view_message(message, writer_statuses).await
      }
      ServerMessage::LeaseStatus {
        lease,
        status,
        notification,
      } => {
        self
          .process_lease_status(lease, status, notification, writer_statuses)
          .await
      }
      ServerMessage::ShellStateChanged { state } => {
        self.process_shell_state(state, writer_statuses).await
      }
      ServerMessage::HeartbeatAck { nonce, .. } => {
        self
          .emit_event(AttachmentEvent::HeartbeatAck { nonce }, writer_statuses)
          .await
      }
      ServerMessage::Detached => Ok(ControllerAction::Exit {
        reason: AttachExitReason::Detached,
      }),
      ServerMessage::SessionEnded {
        session_id,
        exit_code,
      } => {
        self
          .process_session_ended(session_id, exit_code, writer_statuses)
          .await
      }
      ServerMessage::Error { code, message } => {
        self
          .process_server_error(code, message, writer_statuses)
          .await
      }
      response => Err(unexpected(
        "output, screen_delta, checkpoint, pty_geometry_changed, shell_state_changed, lease_status, heartbeat_ack, detached, or session_ended",
        &response,
      )),
    }
  }

  async fn process_view_message(
    &mut self,
    message: ServerMessage,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    match message {
      ServerMessage::ViewSnapshot { view }
        if ctmux_proto::supports_view_zoom(self.protocol_version) =>
      {
        self
          .emit_event(AttachmentEvent::ViewChanged { view }, writer_statuses)
          .await
      }
      ServerMessage::PaneResizeResult {
        request_id,
        outcome,
      } if ctmux_proto::supports_pane_resize(self.protocol_version) => {
        self
          .process_resize_result(request_id, outcome, writer_statuses)
          .await
      }
      ServerMessage::PaneMoveResult {
        request_id,
        outcome,
      } if ctmux_proto::supports_pane_moves(self.protocol_version) => {
        self
          .process_move_result(request_id, outcome, writer_statuses)
          .await
      }
      response => Err(unexpected(
        "a view control result supported by the selected contract",
        &response,
      )),
    }
  }

  async fn deliver_output(
    &mut self,
    sequence_end: u64,
    event: AttachmentEvent,
    receipt: metrics::PresentationReceipt,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    let queued = self.enqueue_presentation(PendingPresentation::Output { sequence_end }, receipt);
    debug_assert!(
      queued,
      "presentation capacity is checked before receiving output"
    );
    self.emit_event(event, writer_statuses).await
  }

  async fn process_checkpoint(
    &mut self,
    checkpoint: TerminalCheckpoint,
    history: TerminalHistorySnapshot,
    mut history_manifest: Option<TerminalHistoryManifest>,
    history_gap: bool,
    receipt: metrics::PresentationReceipt,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    // Validate the paired manifest before mutating the live or resume cursor.
    let delta = history_manifest
      .as_mut()
      .and_then(|manifest| manifest.delta.take());
    let transfer = history_manifest
      .clone()
      .map(|mut manifest| {
        manifest.delta = delta;
        history_sync::HistoryTransfer::new(manifest, &checkpoint, &history, self.protocol_version)
      })
      .transpose()?;
    self.accept_checkpoint(&checkpoint, &history)?;
    self.history_transfer = transfer;
    self.history_started = false;
    self.pending_history = None;
    self.queue_history_request(None);
    let queued = self.enqueue_presentation(
      PendingPresentation::Checkpoint {
        sequence: checkpoint.sequence,
      },
      receipt,
    );
    debug_assert!(
      queued,
      "presentation capacity is checked before receiving checkpoints"
    );
    self
      .emit_event(
        AttachmentEvent::Replace {
          checkpoint,
          history,
          history_manifest,
          history_gap,
        },
        writer_statuses,
      )
      .await
  }

  fn queue_history_request(&self, message: Option<ClientMessage>) {
    if let Some(requests) = &self.history_requests {
      requests.send_replace(message);
    }
  }

  fn start_history_transfer(&mut self) -> Result<(), ClientError> {
    // Keep one disk lookup in flight. A superseding checkpoint gets its own
    // lookup once the old one returns, provided its presentation was applied.
    if self.history_cache_lookup.is_some() {
      return Ok(());
    }
    if let Some((transfer, baseline)) = self
      .history_transfer
      .as_mut()
      .zip(self.history_baseline.as_ref())
    {
      // Use the verified in-memory history before consulting the disk.
      if transfer.matches_baseline(baseline) {
        let decoded = transfer.decode_baseline(baseline)?;
        let transfer = self
          .history_transfer
          .take()
          .expect("matching transfer exists");
        self.publish_history(transfer, decoded, false);
        return Ok(());
      }
      if transfer.prefer_delta(baseline) {
        return self.advance_history_transfer();
      }
    }
    if let Some(cache) = self.history_cache.clone()
      && let Some(transfer) = self
        .history_transfer
        .as_ref()
        .filter(|transfer| !transfer.is_complete())
    {
      let (hash, size) = transfer.content_key();
      let hash = hash.to_owned();
      self.history_cache_lookup = Some(HistoryCacheLookup {
        snapshot_id: transfer.snapshot_id().to_owned(),
        deadline: Instant::now() + HISTORY_CACHE_LOOKUP_TIMEOUT,
        task: tokio::task::spawn_blocking(move || {
          cache
            .store
            .load(&cache.session_id, &cache.terminal_id, &hash, size)
            .ok()
            .flatten()
        }),
      });
      return Ok(());
    }
    self.advance_history_transfer()
  }

  fn finish_history_cache_lookup(&mut self, cached: Option<Vec<u8>>) -> Result<(), ClientError> {
    let lookup = self
      .history_cache_lookup
      .take()
      .expect("finished history cache lookup");
    if self
      .history_transfer
      .as_ref()
      .is_none_or(|transfer| transfer.snapshot_id() != lookup.snapshot_id)
    {
      return if self.history_started {
        self.start_history_transfer()
      } else {
        Ok(())
      };
    }
    if let Some(bytes) = cached {
      let mut transfer = self
        .history_transfer
        .take()
        .expect("cache hit has a transfer");
      transfer.use_cached_body(bytes);
      let decoded = transfer.decode()?;
      self.publish_history(transfer, decoded, false);
      Ok(())
    } else {
      self.advance_history_transfer()
    }
  }

  fn advance_history_transfer(&mut self) -> Result<(), ClientError> {
    let Some(mut transfer) = self.history_transfer.take() else {
      return Ok(());
    };
    if transfer.is_complete() {
      match transfer.decode() {
        Ok(decoded) => {
          self.publish_history(transfer, decoded, true);
          return Ok(());
        }
        Err(_) if transfer.retry_full() => {}
        Err(error) => return Err(error),
      }
    }
    self.queue_history_request(Some(transfer.request(self.options.history_compression)));
    self.history_transfer = Some(transfer);
    Ok(())
  }

  fn publish_history(
    &mut self,
    transfer: history_sync::HistoryTransfer,
    decoded: history_sync::DecodedHistory,
    persist: bool,
  ) {
    self.queue_history_request(None);
    // Acknowledgement is separate from page requests, which can be replaced
    // by a new checkpoint. It also completes cache hits and empty deltas.
    let snapshot_id = self
      .history_received
      .as_ref()
      .map(|_| transfer.snapshot_id().to_owned());
    let (event, baseline) = transfer.into_ready(decoded);
    if persist
      && let Some(cache) = self.history_cache.clone()
      && self
        .history_cache_write
        .as_ref()
        .is_none_or(JoinHandle::is_finished)
    {
      let bytes = Arc::clone(&baseline.bytes);
      self.history_cache_write = Some(tokio::task::spawn_blocking(move || {
        let _ = cache
          .store
          .save(&cache.session_id, &cache.terminal_id, &bytes);
      }));
    }
    if let Some((received, snapshot_id)) = self.history_received.as_ref().zip(snapshot_id) {
      received.send_replace(Some(ClientMessage::HistoryReceived {
        snapshot_id,
        content_hash: baseline.content_hash.clone(),
      }));
      self.history_baseline = Some(baseline);
    }
    self.pending_history = Some(event);
  }

  fn process_history_page(
    &mut self,
    snapshot_id: &str,
    offset: u64,
    data: &[u8],
    next_offset: Option<u64>,
  ) -> Result<ControllerAction, ClientError> {
    let Some(transfer) = self
      .history_transfer
      .as_mut()
      .filter(|transfer| transfer.snapshot_id() == snapshot_id)
    else {
      // A checkpoint may replace a transfer while its previous request is in
      // flight. Those pages never become part of the new projection.
      return Ok(ControllerAction::Continue);
    };
    if let Err(error) = transfer.accept_page(offset, data, next_offset)
      && !transfer.retry_full()
    {
      return Err(error);
    }
    self.advance_history_transfer()?;
    Ok(ControllerAction::Continue)
  }

  fn expire_history_transfer(&mut self, snapshot_id: &str) {
    if self
      .history_transfer
      .as_ref()
      .is_some_and(|transfer| transfer.snapshot_id() == snapshot_id)
    {
      self.history_transfer = None;
      self.history_started = false;
      self.pending_history = None;
      self.queue_history_request(Some(ClientMessage::RequestCheckpoint {
        history_rows: None,
      }));
    }
  }

  async fn process_lease_status(
    &mut self,
    lease: LeaseKind,
    status: LeaseStatus,
    notification: bool,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    self.state.set_lease(lease, status.clone());
    self
      .emit_event(
        AttachmentEvent::LeaseStatus {
          lease,
          status,
          notification,
        },
        writer_statuses,
      )
      .await
  }

  async fn process_shell_state(
    &mut self,
    state: ShellState,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    if self.state.shell_state_cache.apply_if_newer(state.clone()) {
      self
        .emit_event(
          AttachmentEvent::ShellStateChanged { state },
          writer_statuses,
        )
        .await
    } else {
      Ok(ControllerAction::Continue)
    }
  }

  async fn process_session_ended(
    &mut self,
    session_id: String,
    exit_code: Option<u32>,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    match self
      .emit_event(
        AttachmentEvent::SessionEnded {
          session_id,
          exit_code,
        },
        writer_statuses,
      )
      .await?
    {
      ControllerAction::Continue => Ok(ControllerAction::Exit {
        reason: AttachExitReason::SessionEnded { exit_code },
      }),
      exit @ ControllerAction::Exit { .. } => Ok(exit),
    }
  }

  async fn process_server_error(
    &mut self,
    code: ErrorCode,
    message: String,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    let lease = match code {
      ErrorCode::InputLeaseRequired => LeaseKind::Input,
      ErrorCode::LayoutLeaseRequired => LeaseKind::Layout,
      ErrorCode::InvalidRequest if ctmux_proto::supports_view_zoom(self.protocol_version) => {
        return self
          .emit_event(
            AttachmentEvent::ServerError { code, message },
            writer_statuses,
          )
          .await;
      }
      _ => return Err(ClientError::Server { code, message }),
    };
    self.state.mark_lease_not_owned(lease);
    self
      .emit_event(
        AttachmentEvent::ServerError { code, message },
        writer_statuses,
      )
      .await
  }

  async fn process_resize_result(
    &mut self,
    request_id: String,
    outcome: ctmux_proto::PaneResizeOutcome,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    if matches!(
      &outcome,
      ctmux_proto::PaneResizeOutcome::Rejected {
        code: ErrorCode::LayoutLeaseRequired,
        ..
      }
    ) {
      self.state.mark_lease_not_owned(LeaseKind::Layout);
    }
    self
      .emit_event(
        AttachmentEvent::PaneResizeResult {
          request_id,
          outcome,
        },
        writer_statuses,
      )
      .await
  }

  async fn process_move_result(
    &mut self,
    request_id: String,
    outcome: ctmux_proto::PaneMoveOutcome,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    if matches!(
      &outcome,
      ctmux_proto::PaneMoveOutcome::Rejected {
        code: ErrorCode::LayoutLeaseRequired,
        ..
      }
    ) {
      self.state.mark_lease_not_owned(LeaseKind::Layout);
    }
    self
      .emit_event(
        AttachmentEvent::PaneMoveResult {
          request_id,
          outcome,
        },
        writer_statuses,
      )
      .await
  }

  fn accept_output(
    &self,
    sequence_start: u64,
    sequence_end: u64,
    data: &[u8],
  ) -> Result<(), ClientError> {
    let expected_sequence = self.state.received_sequence();
    let frame_end = u64::try_from(data.len())
      .ok()
      .and_then(|length| sequence_start.checked_add(length));
    if sequence_start != expected_sequence || frame_end != Some(sequence_end) {
      return Err(ClientError::InvalidOutputSequence {
        expected_sequence,
        sequence_start,
        sequence_end,
        data_len: data.len(),
      });
    }
    self.state.set_received_sequence(sequence_end);
    Ok(())
  }

  fn accept_screen_delta(
    &self,
    sequence_start: u64,
    sequence_end: u64,
    data: &[u8],
  ) -> Result<(), ClientError> {
    let expected_sequence = self.state.received_sequence();
    let grid = self.state.terminal_size();
    if sequence_start != expected_sequence
      || !ctmux_proto::valid_screen_delta_for_grid(
        sequence_start,
        sequence_end,
        data,
        grid.columns,
        grid.rows,
      )
    {
      return Err(ClientError::InvalidScreenDelta {
        expected_sequence,
        sequence_start,
        sequence_end,
        data_len: data.len(),
      });
    }
    self.state.set_received_sequence(sequence_end);
    Ok(())
  }

  fn accept_checkpoint(
    &mut self,
    checkpoint: &TerminalCheckpoint,
    history: &TerminalHistorySnapshot,
  ) -> Result<(), ClientError> {
    validate_checkpoint_bundle(checkpoint, history)?;
    let previous_sequence = self.state.received_sequence();
    if checkpoint.sequence < previous_sequence {
      return Err(ClientError::StaleCheckpoint {
        checkpoint_sequence: checkpoint.sequence,
        previous_sequence,
      });
    }
    self.state.set_received_sequence(checkpoint.sequence);
    self.state.set_resume_sequence(None);
    self.renderer_requires_checkpoint = true;
    self
      .state
      .set_terminal_size(checkpoint.terminal_size.clone());
    Ok(())
  }

  async fn accept_geometry_change(
    &mut self,
    terminal_size: TerminalSize,
    observed_sequence: u64,
    receipt: metrics::PresentationReceipt,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    if observed_sequence < self.state.received_sequence() {
      return Ok(ControllerAction::Continue);
    }
    self.history_transfer = None;
    self.history_started = false;
    self.pending_history = None;
    self.queue_history_request(None);
    let expected_sequence = self.state.received_sequence();
    if observed_sequence != expected_sequence {
      return Err(ClientError::GeometryAheadOfOutput {
        expected_sequence,
        observed_sequence,
      });
    }

    self.state.set_terminal_size(terminal_size.clone());
    let queued =
      self.enqueue_presentation(PendingPresentation::Geometry { observed_sequence }, receipt);
    debug_assert!(
      queued,
      "presentation capacity is checked before receiving geometry"
    );
    self
      .emit_event(
        AttachmentEvent::PtyGeometryChanged {
          terminal_size,
          observed_sequence,
        },
        writer_statuses,
      )
      .await
  }

  fn enqueue_presentation(
    &mut self,
    presentation: PendingPresentation,
    receipt: metrics::PresentationReceipt,
  ) -> bool {
    if self.pending_presentations.len() >= self.options.event_queue_capacity {
      return false;
    }
    self.pending_presentations.push_back(TrackedPresentation {
      presentation,
      receipt,
    });
    true
  }

  async fn emit_event(
    &mut self,
    event: AttachmentEvent,
    writer_statuses: &mut mpsc::UnboundedReceiver<WriterStatus>,
  ) -> Result<ControllerAction, ClientError> {
    let send = self.events.send(event);
    tokio::pin!(send);
    tokio::select! {
      result = &mut send => {
        if result.is_ok() {
          Ok(ControllerAction::Continue)
        } else {
          Ok(ControllerAction::Exit {
            reason: AttachExitReason::Detached,
          })
        }
      }
      error = writer_failure(writer_statuses) => Err(error),
    }
  }

  fn accept_presentation_acknowledgement(
    &mut self,
    acknowledgement: PresentationAck,
  ) -> Result<Option<u64>, ClientError> {
    let pending = self
      .pending_presentations
      .front()
      .map(|pending| pending.presentation)
      .ok_or_else(|| ClientError::UnexpectedPresentationAcknowledgement {
        expected: "no pending presentation event".into(),
        actual: presentation_acknowledgement_name(acknowledgement).into(),
      })?;
    let (
      acknowledged_sequence,
      applied_checkpoint,
      incompatible_checkpoint,
      incompatible_geometry,
      delivery_progress,
    ) = match (pending, acknowledgement) {
      (
        PendingPresentation::Output {
          sequence_end: expected_sequence_end,
        },
        PresentationAck::Output { sequence_end },
      ) if sequence_end == expected_sequence_end => {
        (Some(sequence_end), false, false, false, Some(sequence_end))
      }
      (
        PendingPresentation::Checkpoint {
          sequence: expected_sequence,
        },
        PresentationAck::Checkpoint { sequence },
      ) if sequence == expected_sequence => (Some(sequence), true, false, false, Some(sequence)),
      (
        PendingPresentation::Checkpoint {
          sequence: expected_sequence,
        },
        PresentationAck::CheckpointIncompatible { sequence },
      ) if sequence == expected_sequence => (None, false, true, false, Some(sequence)),
      (
        PendingPresentation::Geometry {
          observed_sequence: expected_sequence,
        },
        PresentationAck::Geometry { observed_sequence },
      ) if observed_sequence == expected_sequence => {
        (self.state.resume_sequence(), false, false, false, None)
      }
      (
        PendingPresentation::Geometry {
          observed_sequence: expected_sequence,
        },
        PresentationAck::GeometryIncompatible { observed_sequence },
      ) if observed_sequence == expected_sequence => (None, false, false, true, None),
      _ => {
        return Err(ClientError::UnexpectedPresentationAcknowledgement {
          expected: pending_presentation_name(pending).into(),
          actual: presentation_acknowledgement_name(acknowledgement).into(),
        });
      }
    };
    if let Some(completed) = self.pending_presentations.pop_front()
      && !incompatible_checkpoint
      && !incompatible_geometry
    {
      completed.receipt.applied();
    }
    if applied_checkpoint {
      self.renderer_requires_checkpoint = false;
    }
    if incompatible_checkpoint {
      self.renderer_requires_checkpoint = true;
    }
    if incompatible_geometry {
      self.renderer_requires_checkpoint = true;
    }
    let checkpoint_is_pending = self
      .pending_presentations
      .iter()
      .any(|pending| matches!(pending.presentation, PendingPresentation::Checkpoint { .. }));
    self.state.set_resume_sequence(
      (!self.renderer_requires_checkpoint && !checkpoint_is_pending)
        .then_some(acknowledged_sequence)
        .flatten(),
    );
    Ok(delivery_progress)
  }

  fn accept_presentation_acknowledgement_request(
    &mut self,
    request: PresentationAcknowledgement,
  ) -> Result<Option<u64>, ClientError> {
    let result = self.accept_presentation_acknowledgement(request.acknowledgement);
    let completion = match &result {
      Ok(_) => Ok(()),
      Err(ClientError::UnexpectedPresentationAcknowledgement { expected, actual }) => {
        Err(AttachmentAcknowledgementError::Rejected {
          expected: expected.clone(),
          actual: actual.clone(),
        })
      }
      Err(_) => Err(AttachmentAcknowledgementError::Closed),
    };
    let _ignored = request.completion.send(completion);
    result
  }

  fn finish(&mut self, reason: AttachExitReason) -> AttachExit {
    let exit = AttachExit {
      reason,
      next_sequence: self.state.next_sequence(),
      received_sequence: self.state.received_sequence(),
    };
    let _ignored = self
      .events
      .try_send(AttachmentEvent::Exited { exit: exit.clone() });
    exit
  }
}

enum IncomingServerMessage {
  Message {
    message: Box<ServerMessage>,
    receipt: Option<metrics::PresentationReceipt>,
  },
  ConnectionClosed,
  Fatal(ClientError),
}

enum ControllerAction {
  Continue,
  Exit { reason: AttachExitReason },
}

enum WriterStatus {
  DetachSent,
  ConnectionClosed,
  Fatal(ClientError),
}

fn pending_presentation_name(pending: PendingPresentation) -> &'static str {
  match pending {
    PendingPresentation::Output { .. } => "output",
    PendingPresentation::Checkpoint { .. } => "checkpoint",
    PendingPresentation::Geometry { .. } => "pty geometry",
  }
}

fn presentation_acknowledgement_name(acknowledgement: PresentationAck) -> &'static str {
  match acknowledgement {
    PresentationAck::Output { .. } => "output acknowledgement",
    PresentationAck::Checkpoint { .. } => "checkpoint acknowledgement",
    PresentationAck::CheckpointIncompatible { .. } => "incompatible checkpoint acknowledgement",
    PresentationAck::Geometry { .. } => "pty geometry acknowledgement",
    PresentationAck::GeometryIncompatible { .. } => "incompatible pty geometry acknowledgement",
  }
}

struct AttachmentWriterChannels {
  commands: mpsc::Receiver<AttachmentCommand>,
  presentation_progress: watch::Receiver<Option<u64>>,
  history_requests: watch::Receiver<Option<ClientMessage>>,
  history_received: watch::Receiver<Option<ClientMessage>>,
  statuses: mpsc::UnboundedSender<WriterStatus>,
}

/// Read-side EOF and terminal messages remain authoritative after writes stop.
/// A closed status channel must stay pending rather than spin or discard a
/// presentation event that is waiting for its consumer.
async fn writer_failure(statuses: &mut mpsc::UnboundedReceiver<WriterStatus>) -> ClientError {
  loop {
    match statuses.recv().await {
      Some(WriterStatus::Fatal(error)) => return error,
      Some(WriterStatus::DetachSent) => {}
      Some(WriterStatus::ConnectionClosed) | None => return std::future::pending().await,
    }
  }
}

async fn next_history_message(
  channel: &mut watch::Receiver<Option<ClientMessage>>,
) -> ClientMessage {
  while channel.changed().await.is_ok() {
    if let Some(message) = channel.borrow_and_update().clone() {
      return message;
    }
  }
  std::future::pending().await
}

async fn drive_attachment_writer<W>(
  mut writer: W,
  state: AttachmentState,
  liveness: AttachmentLiveness,
  options: AttachmentControllerOptions,
  state_delivery_requested: &AtomicBool,
  mut channels: AttachmentWriterChannels,
) where
  W: AsyncWrite + Unpin,
{
  let now = Instant::now();
  let mut heartbeats = interval_at(
    now + liveness.heartbeat_interval,
    liveness.heartbeat_interval,
  );
  heartbeats.set_missed_tick_behavior(MissedTickBehavior::Delay);
  let mut heartbeat_nonce = 0_u64;
  let mut presentation_progress_open = true;
  let mut resize_after_layout_reacquire = options.reacquire_layout_lease
    && options.resize_after_layout_reacquire.is_some()
    && !state.lease_status(LeaseKind::Layout).owned_by_client;

  let status = loop {
    tokio::select! {
      // A busy local input producer must not indefinitely postpone the
      // negotiated liveness heartbeat. Once due, send it before another
      // queued command; between ticks, commands remain responsive.
      biased;
      _ = heartbeats.tick() => {
        match send_writer_heartbeat(
          &mut writer,
          &state,
          &options,
          &mut resize_after_layout_reacquire,
          &mut heartbeat_nonce,
        )
        .await
        {
          Ok(true) => {}
          Ok(false) => break WriterStatus::ConnectionClosed,
          Err(error) => break WriterStatus::Fatal(error),
        }
      }
      changed = channels.presentation_progress.changed(), if presentation_progress_open => {
        if changed.is_err() {
          presentation_progress_open = false;
          continue;
        }
        let Some(sequence) = *channels.presentation_progress.borrow_and_update() else {
          continue;
        };
        match send_attachment_message(
          &mut writer,
          &ClientMessage::PresentationApplied { sequence },
        )
        .await
        {
          Ok(true) => {}
          Ok(false) => break WriterStatus::ConnectionClosed,
          Err(error) => break WriterStatus::Fatal(error),
        }
      }
      // A checkpoint requested by the consumer of HistoryReady should
      // see the verified history as its baseline on the daemon.
      message = next_history_message(&mut channels.history_received) => {
        match send_attachment_message(&mut writer, &message).await {
          Ok(true) => {}
          Ok(false) => break WriterStatus::ConnectionClosed,
          Err(error) => break WriterStatus::Fatal(error),
        }
      }
      command = channels.commands.recv() => {
        match command {
          Some(AttachmentCommand::Detach) | None => {
            match send_attachment_message(&mut writer, &ClientMessage::Detach).await {
              Ok(true) => break WriterStatus::DetachSent,
              Ok(false) => break WriterStatus::ConnectionClosed,
              Err(error) => break WriterStatus::Fatal(error),
            }
          }
          Some(command) => {
            match send_attachment_command(&mut writer, command, state_delivery_requested).await {
              Ok(true) => {}
              Ok(false) => break WriterStatus::ConnectionClosed,
              Err(error) => break WriterStatus::Fatal(error),
            }
          }
        }
      }
      message = next_history_message(&mut channels.history_requests) => {
        match send_attachment_message(&mut writer, &message).await {
          Ok(true) => {}
          Ok(false) => break WriterStatus::ConnectionClosed,
          Err(error) => break WriterStatus::Fatal(error),
        }
      }
    }
  };
  let detach_sent = matches!(status, WriterStatus::DetachSent);
  let _ignored = channels.statuses.send(status);
  if detach_sent {
    // Keep the write task and status channel alive until the reader observes
    // the daemon's detach acknowledgement. The controller aborts this task
    // when it finishes.
    std::future::pending::<()>().await;
  }
}

fn last_peer_activity(peer_activity: &Mutex<Instant>) -> Instant {
  match peer_activity.lock() {
    Ok(activity) => *activity,
    Err(poisoned) => *poisoned.into_inner(),
  }
}

async fn wait_for_peer_silence(peer_activity: Arc<Mutex<Instant>>, peer_timeout: Duration) {
  loop {
    tokio::time::sleep_until(last_peer_activity(&peer_activity) + peer_timeout).await;
    if Instant::now().saturating_duration_since(last_peer_activity(&peer_activity)) >= peer_timeout
    {
      return;
    }
  }
}

async fn send_attachment_command<W>(
  writer: &mut W,
  command: AttachmentCommand,
  state_delivery_requested: &AtomicBool,
) -> Result<bool, ClientError>
where
  W: AsyncWrite + Unpin,
{
  let message = match command {
    AttachmentCommand::Input {
      data,
      revision: 0,
      terminal_reply: false,
    } => ClientMessage::Input { data },
    AttachmentCommand::Input {
      data,
      revision,
      terminal_reply,
    } => ClientMessage::InputForLease {
      data,
      revision,
      terminal_reply,
    },
    AttachmentCommand::SetDeliveryMode { mode } => {
      if mode == DeliveryMode::State {
        state_delivery_requested.store(true, Ordering::Release);
      }
      ClientMessage::SetDeliveryMode { mode }
    }
    AttachmentCommand::Resize { terminal_size } => ClientMessage::Resize { terminal_size },
    AttachmentCommand::SetViewZoom { terminal_id } => ClientMessage::SetViewZoom { terminal_id },
    AttachmentCommand::ResizePane {
      terminal_id,
      direction,
      amount,
      request_id,
    } => ClientMessage::ResizePane {
      terminal_id,
      direction,
      amount,
      request_id,
    },
    AttachmentCommand::ResizeDivider {
      divider,
      request_id,
    } => ClientMessage::ResizeDivider {
      divider,
      request_id,
    },
    AttachmentCommand::SwapPane {
      target,
      previous,
      request_id,
    } => ClientMessage::SwapPane {
      target,
      previous,
      request_id,
    },
    AttachmentCommand::BreakPane {
      target,
      name,
      request_id,
    } => ClientMessage::BreakPane {
      target,
      name,
      request_id,
    },
    AttachmentCommand::AcquireLease { lease } => ClientMessage::AcquireLease { lease },
    AttachmentCommand::RequestInput {
      request,
      expected_revision,
    } => ClientMessage::RequestInput {
      request,
      expected_revision,
    },
    AttachmentCommand::RespondInput {
      request_id,
      decision,
    } => ClientMessage::RespondInput {
      request_id,
      decision,
    },
    AttachmentCommand::ReleaseLease { lease } => ClientMessage::ReleaseLease { lease },
    AttachmentCommand::RequestCheckpoint { history_rows } => {
      ClientMessage::RequestCheckpoint { history_rows }
    }
    AttachmentCommand::Detach => unreachable!("detach exits before command conversion"),
  };
  send_attachment_message(writer, &message).await
}

async fn send_writer_heartbeat<W>(
  writer: &mut W,
  state: &AttachmentState,
  options: &AttachmentControllerOptions,
  resize_after_layout_reacquire: &mut bool,
  heartbeat_nonce: &mut u64,
) -> Result<bool, ClientError>
where
  W: AsyncWrite + Unpin,
{
  if options.reacquire_input_lease
    && !state.lease_status(LeaseKind::Input).owned_by_client
    && !send_attachment_message(
      writer,
      &ClientMessage::AcquireLease {
        lease: LeaseKind::Input,
      },
    )
    .await?
  {
    return Ok(false);
  }
  if options.reacquire_layout_lease
    && !state.lease_status(LeaseKind::Layout).owned_by_client
    && !send_attachment_message(
      writer,
      &ClientMessage::AcquireLease {
        lease: LeaseKind::Layout,
      },
    )
    .await?
  {
    return Ok(false);
  }
  if *resize_after_layout_reacquire
    && state.lease_status(LeaseKind::Layout).owned_by_client
    && let Some(terminal_size) = options.resize_after_layout_reacquire.clone()
  {
    if !send_attachment_message(writer, &ClientMessage::Resize { terminal_size }).await? {
      return Ok(false);
    }
    *resize_after_layout_reacquire = false;
  }

  *heartbeat_nonce = heartbeat_nonce.wrapping_add(1);
  state.metrics.heartbeat_sent(*heartbeat_nonce);
  send_attachment_message(
    writer,
    &ClientMessage::Heartbeat {
      nonce: *heartbeat_nonce,
    },
  )
  .await
}

async fn read_server_messages<R>(
  reader: R,
  sender: mpsc::Sender<IncomingServerMessage>,
  peer_activity: Arc<Mutex<Instant>>,
  metrics: metrics::Metrics,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  history_compression: HistoryCompression,
  state_delivery_requested: &AtomicBool,
) where
  R: AsyncRead + Unpin,
{
  let mut reader = FrameReader::new(reader);
  loop {
    let message = match reader
      .read_server_frame_with_compression(protocol_version, history_compression)
      .await
    {
      Ok(Some(message)) => {
        if matches!(message, ServerMessage::ScreenDelta { .. })
          && (!ctmux_proto::supports_state_delivery(protocol_version)
            || !state_delivery_requested.load(Ordering::Acquire))
        {
          let _sent = sender
            .send(IncomingServerMessage::Fatal(
              ClientError::UnexpectedResponse {
                expected: "a negotiated attachment with state delivery requested",
                actual: "unsolicited screen_delta".into(),
              },
            ))
            .await;
          return;
        }
        if let ServerMessage::HeartbeatAck {
          nonce,
          session_history,
        } = &message
        {
          if session_history.as_ref().is_some_and(|history| {
            !ctmux_proto::supports_session_statistics(protocol_version)
              || history.session_id.is_empty()
          }) {
            let _sent = sender
              .send(IncomingServerMessage::Fatal(unexpected(
                "heartbeat statistics supported by the selected contract with a session ID",
                &message,
              )))
              .await;
            return;
          }
          metrics.heartbeat_received(*nonce, session_history.as_ref());
        }
        let receipt = matches!(
          message,
          ServerMessage::Output { .. }
            | ServerMessage::ScreenDelta { .. }
            | ServerMessage::Checkpoint { .. }
            | ServerMessage::PtyGeometryChanged { .. }
        )
        .then(|| metrics.presentation_received());
        IncomingServerMessage::Message {
          message: Box::new(message),
          receipt,
        }
      }
      Ok(None) | Err(CodecError::Io(_)) => IncomingServerMessage::ConnectionClosed,
      Err(error) => IncomingServerMessage::Fatal(error.into()),
    };
    if matches!(&message, IncomingServerMessage::Message { .. }) {
      let mut last_activity = match peer_activity.lock() {
        Ok(activity) => activity,
        Err(poisoned) => poisoned.into_inner(),
      };
      *last_activity = Instant::now();
    }
    let terminal = !matches!(&message, IncomingServerMessage::Message { .. });
    if sender.send(message).await.is_err() || terminal {
      return;
    }
  }
}

fn validate_checkpoint(checkpoint: &TerminalCheckpoint) -> Result<(), ClientError> {
  if checkpoint.is_supported() {
    Ok(())
  } else {
    Err(ClientError::UnsupportedCheckpoint {
      format: checkpoint.format.clone(),
      format_version: checkpoint.format_version,
    })
  }
}

fn validate_checkpoint_bundle(
  checkpoint: &TerminalCheckpoint,
  history: &TerminalHistorySnapshot,
) -> Result<(), ClientError> {
  validate_checkpoint(checkpoint)?;
  if !history.is_supported() {
    return Err(ClientError::UnsupportedTerminalHistory {
      format: history.format.clone(),
      format_version: history.format_version,
    });
  }
  if history.sequence != checkpoint.sequence {
    return Err(ClientError::InvalidTerminalHistorySequence {
      checkpoint_sequence: checkpoint.sequence,
      history_sequence: history.sequence,
    });
  }
  Ok(())
}

/// Runs the standard terminal presentation for an attached session.
///
/// The function never resizes the remote PTY. That action requires an
/// explicit layout lease and an explicit `resize` protocol message.
///
/// # Errors
///
/// Returns an error when local terminal I/O fails, a checkpoint is
/// unsupported, or the daemon sends an unexpected or fatal message.
pub async fn attach_interactive<S>(
  stream: S,
  attached: &AttachedSession,
) -> Result<AttachExit, ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  attach_interactive_with_options(stream, attached, InteractiveAttachOptions::default()).await
}

/// Runs the standard terminal presentation with optional automatic lease
/// recovery after a reconnect.
///
/// The function sends heartbeats using the negotiated cadence and closes the
/// local attachment if the daemon becomes silent for the negotiated timeout.
/// It never takes a lease from another attachment.
///
/// # Errors
///
/// Returns an error when local terminal I/O fails, a checkpoint is
/// unsupported, or the daemon sends an unexpected or fatal message.
pub async fn attach_interactive_with_options<S>(
  stream: S,
  attached: &AttachedSession,
  options: InteractiveAttachOptions,
) -> Result<AttachExit, ClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  report_attachment(attached);
  let interactive = io::stdin().is_terminal();
  let _raw_mode = RawModeGuard::enable_if(interactive)?;
  let local_terminal_size = current_terminal_size();
  let controller_options = AttachmentControllerOptions {
    history_compression: options.history_compression,
    renderer_starts_compatible: terminal_grid_matches(
      &local_terminal_size,
      &attached.session.terminal_size,
    ),
    reacquire_input_lease: options.reacquire_input_lease,
    reacquire_layout_lease: options.reacquire_layout_lease,
    resize_after_layout_reacquire: options
      .resize_after_layout_reacquire
      .then_some(local_terminal_size.clone()),
    ..AttachmentControllerOptions::default()
  };
  let (controller, control, mut events) =
    AttachmentController::new(stream, attached, controller_options)?;
  // Keep the reader/writer/controller state machines out of the enclosing CLI
  // dispatch future. This attachment owns and cancels the same driver either way.
  let mut controller = Box::pin(controller.run());
  let input = forward_interactive_input(control.clone());
  let output = present_interactive_events(&mut events, &control);
  tokio::pin!(input);
  tokio::pin!(output);

  tokio::select! {
    result = &mut controller => result,
    result = &mut input => {
      result?;
      controller.await
    }
    result = &mut output => {
      result?;
      controller.await
    }
  }
}

/// Returns the current local terminal size, or a portable 80x24 fallback.
#[must_use]
pub fn current_terminal_size() -> TerminalSize {
  let (columns, rows) = size().unwrap_or((80, 24));
  TerminalSize {
    columns,
    rows,
    pixel_width: 0,
    pixel_height: 0,
  }
}

fn terminal_grid_matches(left: &TerminalSize, right: &TerminalSize) -> bool {
  left.columns == right.columns && left.rows == right.rows
}

/// Restores a compatible terminal checkpoint to an asynchronous output.
///
/// The raw presenter emits a terminal reset and full-screen clear before the
/// checkpoint stream so the `ctmux_vt_state` initialization program never
/// inherits stale local screen or parser state.
///
/// # Errors
///
/// Returns an error when the checkpoint format is unsupported or output fails.
pub async fn restore_checkpoint<W>(
  output: &mut W,
  checkpoint: &TerminalCheckpoint,
) -> Result<(), ClientError>
where
  W: AsyncWrite + Unpin,
{
  if !checkpoint.is_supported() {
    return Err(ClientError::UnsupportedCheckpoint {
      format: checkpoint.format.clone(),
      format_version: checkpoint.format_version,
    });
  }
  output.write_all(CHECKPOINT_RENDERER_RESET).await?;
  output.write_all(&checkpoint.payload).await?;
  output.write_all(&checkpoint.input_prefix).await?;
  output.flush().await?;
  Ok(())
}

async fn read_response<S>(stream: &mut S) -> Result<ServerMessage, ClientError>
where
  S: AsyncRead + Unpin,
{
  match read_frame(stream).await? {
    Some(ServerMessage::Error { code, message }) => Err(ClientError::Server { code, message }),
    Some(message) => Ok(message),
    None => Err(ClientError::UnexpectedEof),
  }
}

fn attachment_liveness(
  heartbeat_interval_ms: u64,
  attachment_liveness_timeout_ms: u64,
) -> Result<AttachmentLiveness, ClientError> {
  if heartbeat_interval_ms == 0
    || attachment_liveness_timeout_ms == 0
    || heartbeat_interval_ms >= attachment_liveness_timeout_ms
  {
    return Err(ClientError::InvalidAttachmentLiveness {
      heartbeat_interval_ms,
      attachment_liveness_timeout_ms,
    });
  }

  Ok(AttachmentLiveness {
    heartbeat_interval: Duration::from_millis(heartbeat_interval_ms),
    peer_timeout: Duration::from_millis(attachment_liveness_timeout_ms),
  })
}

fn report_attachment(attached: &AttachedSession) {
  if attached.history_gap && attached.checkpoint.is_none() {
    eprintln!(
      "ctmux: older scrollback is no longer retained; restoring sequence {}",
      attached.replay_from
    );
  }
  if attached.terminal_size_mismatch {
    let terminal_size = current_terminal_size();
    eprintln!(
      "ctmux: terminal is {}x{}, but this session is {}x{}; the PTY will not be resized",
      terminal_size.columns,
      terminal_size.rows,
      attached.session.terminal_size.columns,
      attached.session.terminal_size.rows,
    );
  }
  if !attached.input_lease.owned_by_client {
    let reason = if attached.input_lease.held {
      "another attachment owns input"
    } else {
      "input was not requested"
    };
    eprintln!("ctmux: view-only attachment ({reason})");
  }
  report_interactive_handoff(&attached.input_lease);
  if !attached.layout_lease.owned_by_client && attached.layout_lease.held {
    eprintln!("ctmux: another attachment owns PTY layout");
  }
  eprintln!(
    "[attached to {}; press Ctrl-] to detach]",
    attached.session.name
  );
}

fn report_interactive_handoff(status: &LeaseStatus) {
  let Some(state) = &status.input_control else {
    return;
  };
  if let Some(pending) = &state.pending
    && status.owned_by_client
  {
    let action = match pending.request {
      InputRequest::Acquire => "acquire",
      InputRequest::Borrow { .. } => "borrow",
    };
    eprintln!(
      "\r\n[{} requests to {action} input in {}s. Type or press Ctrl-G to decline.]",
      pending.requester,
      pending.remaining_ms.div_ceil(1000)
    );
  } else if state
    .borrowed
    .as_ref()
    .is_some_and(|loan| loan.lent_by_client)
  {
    eprintln!("\r\n[input lent. Press Ctrl-G to reclaim.]");
  }
}

async fn keep_interactive_input(
  control: &AttachmentControl,
) -> Result<bool, AttachmentCommandError> {
  let status = control.state.lease_status(LeaseKind::Input);
  if let Some(state) = &status.input_control {
    if let Some(pending) = &state.pending
      && status.owned_by_client
    {
      control
        .respond_input(pending.request_id, InputDecision::Decline)
        .await?;
      return Ok(true);
    }
    if state
      .borrowed
      .as_ref()
      .is_some_and(|loan| loan.lent_by_client)
    {
      control.acquire_input().await?;
      return Ok(true);
    }
  }
  Ok(false)
}

async fn forward_interactive_input(control: AttachmentControl) -> Result<(), ClientError> {
  let mut stdin = tokio::io::stdin();
  let interactive = io::stdin().is_terminal();
  let mut buffer = vec![0_u8; 4096];
  let mut reported_view_only = false;

  loop {
    let bytes_read = stdin.read(&mut buffer).await?;
    if bytes_read == 0 {
      return detach_interactive(&control).await;
    }
    let input = &buffer[..bytes_read];
    if interactive && input == [KEEP_INPUT_BYTE] && keep_interactive_input(&control).await? {
      continue;
    }
    if let Some(detach_at) = input.iter().position(|byte| *byte == DETACH_BYTE) {
      if detach_at > 0 {
        submit_interactive_input(
          &control,
          input[..detach_at].to_vec(),
          &mut reported_view_only,
        )
        .await?;
      }
      return detach_interactive(&control).await;
    }
    submit_interactive_input(&control, input.to_vec(), &mut reported_view_only).await?;
  }
}

async fn detach_interactive(control: &AttachmentControl) -> Result<(), ClientError> {
  match control.detach().await {
    Ok(()) | Err(AttachmentCommandError::Closed) => Ok(()),
    Err(error) => Err(error.into()),
  }
}

async fn submit_interactive_input(
  control: &AttachmentControl,
  input: Vec<u8>,
  reported_view_only: &mut bool,
) -> Result<(), ClientError> {
  match control.input(input).await {
    Ok(()) => {
      *reported_view_only = false;
      Ok(())
    }
    Err(AttachmentCommandError::InputLeaseRequired) => {
      if !*reported_view_only {
        eprintln!("\r\n[view-only attachment; press Ctrl-] to detach]");
        *reported_view_only = true;
      }
      Ok(())
    }
    Err(AttachmentCommandError::Closed) => Ok(()),
    Err(error) => Err(error.into()),
  }
}

async fn present_interactive_events(
  events: &mut AttachmentEvents,
  control: &AttachmentControl,
) -> Result<(), ClientError> {
  let mut stdout = tokio::io::stdout();
  while let Some(event) = events.recv().await {
    match event {
      AttachmentEvent::Replace {
        checkpoint,
        history: _,
        history_manifest: _,
        history_gap,
      } => {
        if history_gap {
          eprintln!("\r\n[older scrollback is no longer retained; terminal state restored]");
        }
        restore_checkpoint(&mut stdout, &checkpoint).await?;
        if terminal_grid_matches(&current_terminal_size(), &checkpoint.terminal_size) {
          let _ignored = control.acknowledge_checkpoint(checkpoint.sequence).await;
        } else {
          eprintln!(
            "\r\n[checkpoint grid is {}x{}, but this terminal differs; a reconnect will restore another checkpoint]",
            checkpoint.terminal_size.columns, checkpoint.terminal_size.rows
          );
          let _ignored = control
            .acknowledge_checkpoint_incompatible(checkpoint.sequence)
            .await;
        }
      }
      AttachmentEvent::Advance {
        sequence_end, data, ..
      } => {
        stdout.write_all(&data).await?;
        stdout.flush().await?;
        let _ignored = control.acknowledge_output(sequence_end).await;
      }
      AttachmentEvent::PtyGeometryChanged {
        terminal_size,
        observed_sequence,
      } => {
        eprintln!(
          "\r\n[PTY layout is now {}x{}; this local terminal was not resized, so a reconnect will restore a checkpoint]",
          terminal_size.columns, terminal_size.rows
        );
        let _ignored = control
          .acknowledge_geometry_incompatible(observed_sequence)
          .await;
      }
      AttachmentEvent::LeaseStatus { lease, status, .. } => {
        let owner = if status.owned_by_client {
          "owned by this attachment"
        } else if status.held {
          "owned by another attachment"
        } else {
          "available"
        };
        eprintln!("\r\n[{} lease is {owner}]", lease_name(lease));
        if lease == LeaseKind::Input {
          report_interactive_handoff(&status);
        }
      }
      AttachmentEvent::ShellStateChanged { .. }
      | AttachmentEvent::ViewChanged { .. }
      | AttachmentEvent::PaneResizeResult { .. }
      | AttachmentEvent::PaneMoveResult { .. }
      | AttachmentEvent::HistoryReady { .. }
      | AttachmentEvent::HeartbeatAck { .. }
      | AttachmentEvent::Exited { .. } => {}
      AttachmentEvent::ServerError { message, .. } => eprintln!("\r\n[ctmux: {message}]"),
      AttachmentEvent::SessionEnded { exit_code, .. } => {
        stdout.flush().await?;
        eprintln!("\r\n[session ended with exit code {exit_code:?}]");
      }
    }
  }
  Ok(())
}

async fn send_attachment_message<W>(
  writer: &mut W,
  message: &ClientMessage,
) -> Result<bool, ClientError>
where
  W: AsyncWrite + Unpin,
{
  match write_frame(writer, message).await {
    Ok(()) => Ok(true),
    Err(CodecError::Io(_)) => Ok(false),
    Err(error) => Err(error.into()),
  }
}

fn lease_name(lease: LeaseKind) -> &'static str {
  match lease {
    LeaseKind::Input => "input",
    LeaseKind::Layout => "layout",
  }
}

fn unexpected(expected: &'static str, response: &ServerMessage) -> ClientError {
  ClientError::UnexpectedResponse {
    expected,
    actual: format!("{response:?}"),
  }
}

struct RawModeGuard {
  enabled: bool,
}

impl RawModeGuard {
  fn enable_if(enabled: bool) -> Result<Self, ClientError> {
    if enabled {
      enable_raw_mode()?;
    }
    Ok(Self { enabled })
  }
}

impl Drop for RawModeGuard {
  fn drop(&mut self) {
    if self.enabled {
      let _ignored = disable_raw_mode();
    }
  }
}

#[derive(Debug, Error)]
pub enum ClientError {
  #[error(transparent)]
  Codec(#[from] CodecError),
  #[error("terminal I/O error: {0}")]
  Io(#[from] io::Error),
  #[error("daemon closed the connection before responding")]
  UnexpectedEof,
  #[error("pane edits require ctmux 1.5.32, daemon negotiated {0}")]
  UnsupportedPaneEdit(ctl_core::protocol::ProtocolVersion),
  #[error("pane input requires ctmux 1.5.34, daemon negotiated {0}")]
  UnsupportedPaneSend(ctl_core::protocol::ProtocolVersion),
  #[error(
    "pane input must contain 1 to {} UTF-8 bytes",
    ctmux_proto::MAX_PANE_INPUT_BYTES
  )]
  InvalidPaneInput,
  #[error("pane input acknowledgement did not match the request")]
  InvalidPaneReceipt,
  #[error("pane capture requires ctmux 1.5.33, daemon negotiated {0}")]
  UnsupportedPaneCapture(ctl_core::protocol::ProtocolVersion),
  #[error(
    "capture lines must be between 1 and {}",
    ctmux_proto::MAX_CAPTURE_LINES
  )]
  InvalidCaptureLimit,
  #[error("invalid pane capture response")]
  InvalidPaneCapture,
  #[error("event subscriptions require ctmux 1.5.31, daemon negotiated {0}")]
  UnsupportedEvents(ctl_core::protocol::ProtocolVersion),
  #[error("invalid event stream data or sequence")]
  InvalidEventStream,
  #[error(
    "server announced invalid attachment liveness settings: heartbeat {heartbeat_interval_ms}ms, timeout {attachment_liveness_timeout_ms}ms"
  )]
  InvalidAttachmentLiveness {
    heartbeat_interval_ms: u64,
    attachment_liveness_timeout_ms: u64,
  },
  #[error(
    "attachment controller queue capacities must both be non-zero (commands {command_queue_capacity}, events {event_queue_capacity})"
  )]
  InvalidAttachmentQueueCapacity {
    command_queue_capacity: usize,
    event_queue_capacity: usize,
  },
  #[error("attachment controller has already been started")]
  AttachmentControllerAlreadyRun,
  #[error("daemon error {code:?}: {message}")]
  Server { code: ErrorCode, message: String },
  #[error("{operation} requires ctmux 1.1.20; daemon negotiated {protocol_version}")]
  UnsupportedOperation {
    operation: &'static str,
    protocol_version: ctl_core::protocol::ProtocolVersion,
  },
  #[error(transparent)]
  AttachmentCommand(#[from] AttachmentCommandError),
  #[error("unsupported terminal checkpoint format {format} version {format_version}")]
  UnsupportedCheckpoint { format: String, format_version: u16 },
  #[error("a terminal checkpoint and its history snapshot must be delivered together")]
  CheckpointHistoryPresenceMismatch,
  #[error("unsupported terminal history format {format} version {format_version}")]
  UnsupportedTerminalHistory { format: String, format_version: u16 },
  #[error(
    "terminal history sequence {history_sequence} does not match checkpoint sequence {checkpoint_sequence}"
  )]
  InvalidTerminalHistorySequence {
    checkpoint_sequence: u64,
    history_sequence: u64,
  },
  #[error("invalid history snapshot: {0}")]
  InvalidHistorySnapshot(String),
  #[error(
    "initial checkpoint sequence {checkpoint_sequence} does not match replay start {replay_from}"
  )]
  InvalidInitialCheckpointSequence {
    checkpoint_sequence: u64,
    replay_from: u64,
  },
  #[error(
    "invalid output frame: expected start {expected_sequence}, got [{sequence_start}, {sequence_end}) for {data_len} bytes"
  )]
  InvalidOutputSequence {
    expected_sequence: u64,
    sequence_start: u64,
    sequence_end: u64,
    data_len: usize,
  },
  #[error(
    "invalid screen delta: expected start {expected_sequence}, got [{sequence_start}, {sequence_end}) with {data_len} replacement bytes"
  )]
  InvalidScreenDelta {
    expected_sequence: u64,
    sequence_start: u64,
    sequence_end: u64,
    data_len: usize,
  },
  #[error(
    "checkpoint sequence {checkpoint_sequence} regresses previously received sequence {previous_sequence}"
  )]
  StaleCheckpoint {
    checkpoint_sequence: u64,
    previous_sequence: u64,
  },
  #[error(
    "PTY geometry at raw sequence {observed_sequence} arrived before expected raw output through {expected_sequence}"
  )]
  GeometryAheadOfOutput {
    expected_sequence: u64,
    observed_sequence: u64,
  },
  #[error("unexpected presentation acknowledgement {actual}; expected {expected}")]
  UnexpectedPresentationAcknowledgement { expected: String, actual: String },
  #[error("expected {expected}, received {actual}")]
  UnexpectedResponse {
    expected: &'static str,
    actual: String,
  },
}

#[cfg(test)]
mod tests {
  mod state_delivery;

  use super::*;
  use ctmux_proto::PROTOCOL_VERSION;

  async fn protocol_reply(
    selected: ctl_core::protocol::ProtocolVersion,
    protocols: Vec<ctl_core::component::ProtocolInfo>,
  ) -> Result<HandshakeInfo, ClientError> {
    let (mut client, mut daemon) = tokio::io::duplex(4096);
    let server = tokio::spawn(async move {
      assert!(
        matches!(read_frame::<_, ClientMessage>(&mut daemon).await.unwrap(),
        Some(ClientMessage::Handshake { protocol, .. }) if protocol == ctmux_proto::protocol_offer())
      );
      write_frame(
        &mut daemon,
        &ServerMessage::HandshakeAccepted {
          protocol_version: selected,
          protocols,
          server_version: "newer-server".into(),
          build: None,
          heartbeat_interval_ms: 1_000,
          attachment_liveness_timeout_ms: 3_000,
        },
      )
      .await
      .unwrap();
    });
    let result = handshake(
      &mut client,
      &ClientIdentity {
        name: "protocol-test".into(),
        version: "test".into(),
      },
    )
    .await;
    server.await.unwrap();
    result
  }

  #[tokio::test]
  async fn handshake_preserves_latest_contract_separately_from_selection() {
    let latest = ctl_core::protocol::ProtocolVersion::new(
      PROTOCOL_VERSION.major,
      PROTOCOL_VERSION.minor,
      PROTOCOL_VERSION.build + 1,
    );
    let advertised = ctl_core::component::ProtocolInfo::new(
      "ctmux",
      latest.build,
      latest,
      &[ctmux_proto::CONTRACT_V1_0_13, PROTOCOL_VERSION, latest],
    );
    let info = protocol_reply(PROTOCOL_VERSION, vec![advertised.clone()])
      .await
      .unwrap();
    assert_eq!(info.protocol_version, PROTOCOL_VERSION);
    assert_eq!(info.protocols, vec![advertised]);
  }

  #[tokio::test]
  async fn an_older_daemon_selection_retains_legacy_keyboard_behavior() {
    let previous = ctmux_proto::CONTRACT_V1_1_17;
    let advertised = ctl_core::component::ProtocolInfo::new("ctmux", 17, previous, &[previous]);
    let info = protocol_reply(previous, vec![advertised]).await.unwrap();
    assert!(!ctmux_proto::supports_extended_keys(info.protocol_version));
    assert!(ctmux_proto::supports_divider_resize(info.protocol_version));
  }

  #[tokio::test]
  async fn handshake_rejects_unoffered_or_unadvertised_selection() {
    let unoffered = ctl_core::protocol::ProtocolVersion::new(1, 0, 14);
    let advertisement =
      ctl_core::component::ProtocolInfo::new("ctmux", 14, unoffered, &[unoffered]);
    assert!(matches!(
      protocol_reply(unoffered, vec![advertisement.clone()]).await,
      Err(ClientError::UnexpectedResponse { .. })
    ));
    assert!(matches!(
      protocol_reply(PROTOCOL_VERSION, vec![advertisement]).await,
      Err(ClientError::UnexpectedResponse { .. })
    ));
    assert!(matches!(
      protocol_reply(PROTOCOL_VERSION, Vec::new()).await,
      Err(ClientError::UnexpectedResponse { .. })
    ));
  }

  #[tokio::test]
  async fn older_contract_selects_inline_history_without_sending_new_recovery_commands() {
    let old = ctmux_proto::CONTRACT_V1_0_13;
    let advertisement = ctl_core::component::ProtocolInfo::new("ctmux", 13, old, &[old]);
    assert_eq!(
      protocol_reply(old, vec![advertisement])
        .await
        .unwrap()
        .protocol_version,
      old
    );
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.handshake_info.protocol_version = old;
    let (_controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    assert_eq!(
      control.request_checkpoint().await,
      Err(AttachmentCommandError::CheckpointRecoveryUnavailable)
    );
    assert!(
      tokio::time::timeout(
        Duration::from_millis(10),
        read_frame::<_, ClientMessage>(&mut peer)
      )
      .await
      .is_err()
    );
  }

  #[tokio::test]
  async fn legacy_input_is_passive_and_borrow_never_becomes_acquire() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.handshake_info.protocol_version = ctmux_proto::CONTRACT_V1_5_34;
    attached.input_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(!control.supports_input_handoff());
    assert_eq!(
      control.borrow_input(BorrowTimeout::IdleMs(100)).await,
      Err(AttachmentCommandError::InputHandoffUnavailable)
    );
    assert_eq!(
      control.respond_input(1, InputDecision::Allow).await,
      Err(AttachmentCommandError::InputHandoffUnavailable)
    );
    control.acquire_input().await.unwrap();
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::AcquireLease {
        lease: LeaseKind::Input
      }
    );
    control.terminal_reply(vec![7]).await.unwrap();
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::Input { data: vec![7] }
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  async fn send_input_status(
    peer: &mut tokio::io::DuplexStream,
    events: &mut AttachmentEvents,
    status: &LeaseStatus,
    notification: bool,
  ) {
    write_frame(
      peer,
      &ServerMessage::LeaseStatus {
        lease: LeaseKind::Input,
        status: status.clone(),
        notification,
      },
    )
    .await
    .unwrap();
    assert_eq!(
      next_attachment_event(events).await,
      AttachmentEvent::LeaseStatus {
        lease: LeaseKind::Input,
        status: status.clone(),
        notification,
      }
    );
  }

  #[tokio::test]
  async fn raw_keep_key_only_declines_an_incoming_request_or_reclaims_a_loan() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.input_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(!keep_interactive_input(&control).await.unwrap());
    let timeout = BorrowTimeout::IdleMs(1000);
    let mut status = attached.input_lease;
    status.input_control = Some(Box::new(InputControl {
      pending: Some(ctmux_proto::PendingInput {
        request_id: 12,
        request: InputRequest::Borrow { timeout },
        by_client: false,
        requester: "agent".into(),
        remaining_ms: 4000,
      }),
      ..Default::default()
    }));
    send_input_status(&mut peer, &mut events, &status, true).await;
    assert!(keep_interactive_input(&control).await.unwrap());
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::RespondInput {
        request_id: 12,
        decision: InputDecision::Decline
      }
    );
    status.owned_by_client = false;
    status.input_control = Some(Box::new(InputControl {
      revision: 15,
      borrowed: Some(ctmux_proto::BorrowedInput {
        timeout,
        lent_by_client: true,
        remaining_ms: 1000,
      }),
      ..Default::default()
    }));
    send_input_status(&mut peer, &mut events, &status, true).await;
    assert!(keep_interactive_input(&control).await.unwrap());
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::RequestInput {
        request: InputRequest::Acquire,
        expected_revision: 15
      }
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  #[tokio::test]
  async fn agent_input_waits_for_notified_grant_and_tags_the_writer_revision() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.input_lease.held = true;
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(control.supports_input_handoff());
    for timeout in [BorrowTimeout::IdleMs(0), BorrowTimeout::DurationMs(0)] {
      assert_eq!(
        control.borrow_input(timeout).await,
        Err(AttachmentCommandError::InvalidBorrowTimeout)
      );
    }
    let timeout = BorrowTimeout::DurationMs(12000);
    control.borrow_input(timeout).await.unwrap();
    let request = InputRequest::Borrow { timeout };
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::RequestInput {
        request,
        expected_revision: 0
      }
    );
    let pending = ctmux_proto::PendingInput {
      request_id: 1,
      requester: "agent".into(),
      request,
      by_client: true,
      remaining_ms: 5000,
    };
    let status = LeaseStatus {
      held: true,
      owned_by_client: false,
      input_control: Some(Box::new(InputControl {
        pending: Some(pending),
        ..Default::default()
      })),
    };
    send_input_status(&mut peer, &mut events, &status, false).await;
    assert_eq!(
      control.input(vec![1]).await,
      Err(AttachmentCommandError::InputLeaseRequired)
    );
    let status = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: Some(Box::new(InputControl {
        revision: 2,
        borrowed: Some(ctmux_proto::BorrowedInput {
          timeout,
          lent_by_client: false,
          remaining_ms: 12000,
        }),
        ..Default::default()
      })),
    };
    send_input_status(&mut peer, &mut events, &status, true).await;
    assert_eq!(control.state().leases().input, status);
    assert_eq!(
      control.input_for_lease(vec![1], 0, false).await,
      Err(AttachmentCommandError::InputLeaseRequired)
    );
    for terminal_reply in [true, false] {
      if terminal_reply {
        control.terminal_reply(vec![2]).await.unwrap();
      } else {
        control.input(vec![2]).await.unwrap();
      }
      assert_eq!(
        next_client_message(&mut peer).await,
        ClientMessage::InputForLease {
          data: vec![2],
          revision: 2,
          terminal_reply
        }
      );
    }
    control.release_lease(LeaseKind::Input).await.unwrap();
    assert_eq!(
      next_client_message(&mut peer).await,
      ClientMessage::ReleaseLease {
        lease: LeaseKind::Input
      }
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  #[tokio::test]
  async fn view_zoom_is_gated_by_contract_and_layout_ownership() {
    for contract in [ctmux_proto::CONTRACT_V1_0_13, ctmux_proto::CONTRACT_V1_1_14] {
      let (client, mut peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.handshake_info.protocol_version = contract;
      attached.layout_lease = LeaseStatus {
        held: true,
        owned_by_client: true,
        input_control: None,
      };
      let (_controller, control, _events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      assert!(!control.supports_view_zoom());
      assert_eq!(
        control.set_view_zoom(Some("terminal".into())).await,
        Err(AttachmentCommandError::ViewZoomUnavailable)
      );
      assert!(
        tokio::time::timeout(
          Duration::from_millis(10),
          read_frame::<_, ClientMessage>(&mut peer)
        )
        .await
        .is_err()
      );
    }
    let (client, _peer) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (_controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    assert!(control.supports_view_zoom());
    assert_eq!(
      control.set_view_zoom(None).await,
      Err(AttachmentCommandError::LayoutLeaseRequired)
    );
  }

  #[tokio::test]
  async fn view_zoom_acknowledgements_and_rejections_keep_attachment_running() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.layout_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(async move { controller.run().await });
    control
      .set_view_zoom(Some("terminal".into()))
      .await
      .unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
      Some(ClientMessage::SetViewZoom {
        terminal_id: Some("terminal".into())
      })
    );
    let view = ctmux_proto::ViewInfo {
      session_name: "work".into(),
      session_id: "session".into(),
      view_id: "view".into(),
      revision: 1,
      canvas_size: TerminalSize::default(),
      panes: Vec::new(),
      zoomed_terminal_id: Some("terminal".into()),
      layout: ctmux_proto::ViewLayout::Terminal {
        terminal_id: "terminal".into(),
      },
      terminals: Vec::new(),
    };
    write_frame(
      &mut peer,
      &ServerMessage::ViewSnapshot { view: view.clone() },
    )
    .await
    .unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::ViewChanged { view })
    );
    write_frame(
      &mut peer,
      &ServerMessage::Error {
        code: ErrorCode::InvalidRequest,
        message: "invalid zoom target".into(),
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::ServerError {
        code: ErrorCode::InvalidRequest,
        ..
      })
    ));
    control.set_view_zoom(None).await.unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
      Some(ClientMessage::SetViewZoom { terminal_id: None })
    );
    control.detach().await.unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
      Some(ClientMessage::Detach)
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  #[tokio::test]
  async fn pane_resize_is_gated_without_disabling_older_zoom() {
    for contract in [ctmux_proto::CONTRACT_V1_1_14, ctmux_proto::CONTRACT_V1_1_15] {
      let (client, _peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.handshake_info.protocol_version = contract;
      attached.layout_lease = LeaseStatus {
        held: true,
        owned_by_client: true,
        input_control: None,
      };
      let (_controller, control, _events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      assert!(!control.supports_pane_resize());
      assert_eq!(
        control.supports_view_zoom(),
        contract == ctmux_proto::CONTRACT_V1_1_15
      );
      assert_eq!(
        control
          .resize_pane(
            "terminal".into(),
            ResizeDirection::Right,
            1,
            "old-contract".into()
          )
          .await,
        Err(AttachmentCommandError::PaneResizeUnavailable)
      );
      assert_eq!(
        control
          .resize_divider(divider_request(), "old-divider".into())
          .await,
        Err(AttachmentCommandError::DividerResizeUnavailable)
      );
    }
    let (client, _peer) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (_controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    assert!(control.supports_pane_resize());
    assert!(control.supports_view_zoom());
    assert_eq!(
      control
        .resize_pane(
          "terminal".into(),
          ResizeDirection::Right,
          1,
          "no-lease".into()
        )
        .await,
      Err(AttachmentCommandError::LayoutLeaseRequired)
    );
    assert_eq!(
      control
        .resize_divider(divider_request(), "unowned-divider".into())
        .await,
      Err(AttachmentCommandError::LayoutLeaseRequired)
    );
  }

  fn divider_request() -> ctmux_proto::DividerResize {
    ctmux_proto::DividerResize {
      view_id: "view".into(),
      expected_revision: 9,
      split_path: vec![0],
      boundary: 1,
      position: 32,
    }
  }

  fn pane_move_target() -> ctmux_proto::PaneTarget {
    ctmux_proto::PaneTarget {
      session_id: "session-test".into(),
      view_id: "view-test".into(),
      expected_revision: 9,
      terminal_id: "terminal-test".into(),
    }
  }

  fn pane_move_view(session_id: &str, revision: u64) -> ctmux_proto::ViewInfo {
    let layout = ctmux_proto::ViewLayout::Terminal {
      terminal_id: "terminal-test".into(),
    };
    let canvas_size = TerminalSize {
      columns: 160,
      rows: 50,
      pixel_width: 0,
      pixel_height: 0,
    };
    ctmux_proto::ViewInfo {
      session_name: session_id.into(),
      session_id: session_id.into(),
      view_id: format!("{session_id}-view"),
      revision,
      panes: layout.pane_geometry(&canvas_size).unwrap(),
      canvas_size,
      zoomed_terminal_id: None,
      layout,
      terminals: Vec::new(),
    }
  }

  #[tokio::test]
  async fn pane_moves_are_refused_before_wire_on_contracts_without_support() {
    tokio::time::timeout(Duration::from_secs(3), async {
      for &contract in ctmux_proto::SUPPORTED_PROTOCOL_VERSIONS.iter().filter(|version| !ctmux_proto::supports_pane_moves(**version)) {
        let (client, mut peer) = tokio::io::duplex(4096);
        let mut attached = attached_session(0, None, ShellState::default());
        attached.handshake_info.protocol_version = contract;
        attached.layout_lease = LeaseStatus { held: true, owned_by_client: true, input_control: None };
        attached.input_lease = attached.layout_lease.clone();
        let (controller, control, _events) = AttachmentController::new(client, &attached, controller_options()).unwrap();
        let runner = tokio::spawn(controller.run());
        assert!(!control.supports_pane_moves());
        assert_eq!(control.swap_pane(pane_move_target(), true, "old-swap".into()).await, Err(AttachmentCommandError::PaneMoveUnavailable));
        assert_eq!(control.break_pane(pane_move_target(), None, "old-break".into()).await, Err(AttachmentCommandError::PaneMoveUnavailable));
        // A known command acts as a barrier: no unsupported move precedes it.
        control.input(b"key".to_vec()).await.unwrap();
        assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Input { data: b"key".to_vec() });
        if contract == ctmux_proto::CONTRACT_V1_1_18 {
          assert!(control.supports_extended_keys());
          assert!(control.supports_pane_resize());
          control.resize_pane("terminal-test".into(), ResizeDirection::Right, 1, "old-resize".into()).await.unwrap();
          assert!(matches!(read_non_heartbeat_request(&mut peer).await, ClientMessage::ResizePane { request_id, .. } if request_id == "old-resize"));
        }
        control.detach().await.unwrap();
        assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Detach);
        write_frame(&mut peer, &ServerMessage::Detached).await.unwrap();
        assert_eq!(runner.await.unwrap().unwrap().reason, AttachExitReason::Detached);
      }
    }).await.expect("older contracts must reject pane moves while input, resize, and detach stay responsive");
  }

  #[tokio::test]
  async fn pane_moves_require_current_layout_ownership_before_queueing() {
    for held in [false, true] {
      let (client, _peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.layout_lease = LeaseStatus {
        held,
        owned_by_client: false,
        input_control: None,
      };
      let (_controller, control, _events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      assert!(control.supports_pane_moves());
      let capacity = control.commands.capacity();
      assert_eq!(
        control
          .swap_pane(pane_move_target(), false, "unowned-swap".into())
          .await,
        Err(AttachmentCommandError::LayoutLeaseRequired)
      );
      assert_eq!(
        control
          .break_pane(
            pane_move_target(),
            Some("work".into()),
            "unowned-break".into()
          )
          .await,
        Err(AttachmentCommandError::LayoutLeaseRequired)
      );
      assert_eq!(control.commands.capacity(), capacity);
    }
  }

  #[tokio::test]
  async fn pane_move_commands_and_successes_are_correlated_without_adopting_geometry() {
    tokio::time::timeout(Duration::from_secs(3), async {
      let (client, mut peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.layout_lease = LeaseStatus { held: true, owned_by_client: true, input_control: None };
      attached.input_lease = attached.layout_lease.clone();
      let (controller, control, mut events) = AttachmentController::new(client, &attached, AttachmentControllerOptions { event_queue_capacity: 1, ..controller_options() }).unwrap();
      let runner = tokio::spawn(controller.run());
      assert!(control.supports_view_zoom() && control.supports_divider_resize() && control.supports_extended_keys());
      let initial_size = control.state().terminal_size();
      let target = pane_move_target();
      control.swap_pane(target.clone(), true, "swap".into()).await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::SwapPane { target: target.clone(), previous: true, request_id: "swap".into() });
      let outcome = ctmux_proto::PaneMoveOutcome::Swapped { view: Box::new(pane_move_view("session-test", 10)) };
      write_frame(&mut peer, &ServerMessage::PaneMoveResult { request_id: "swap".into(), outcome: outcome.clone() }).await.unwrap();
      assert_eq!(events.recv().await, Some(AttachmentEvent::PaneMoveResult { request_id: "swap".into(), outcome }));
      control.break_pane(target.clone(), Some("build logs".into()), "break".into()).await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::BreakPane { target, name: Some("build logs".into()), request_id: "break".into() });
      let outcome = ctmux_proto::PaneMoveOutcome::Promoted { view: Box::new(pane_move_view("promoted", 0)), source_view: Box::new(pane_move_view("session-test", 11)) };
      write_frame(&mut peer, &ServerMessage::PaneMoveResult { request_id: "break".into(), outcome: outcome.clone() }).await.unwrap();
      assert_eq!(events.recv().await, Some(AttachmentEvent::PaneMoveResult { request_id: "break".into(), outcome }));
      assert_eq!(control.state().terminal_size(), initial_size);
      assert_eq!(control.state().received_sequence(), 0);
      assert_eq!(control.state().resume_sequence(), Some(0));
      assert_eq!(events.try_recv(), Err(mpsc::error::TryRecvError::Empty));
      control.resize_pane("terminal-test".into(), ResizeDirection::Right, 1, "new-resize".into()).await.unwrap();
      assert!(matches!(read_non_heartbeat_request(&mut peer).await, ClientMessage::ResizePane { request_id, .. } if request_id == "new-resize"));
      control.input(b"key".to_vec()).await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Input { data: b"key".to_vec() });
      control.detach().await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Detach);
      write_frame(&mut peer, &ServerMessage::Detached).await.unwrap();
      assert_eq!(runner.await.unwrap().unwrap().reason, AttachExitReason::Detached);
    }).await.expect("correlated pane moves and ordinary controls must drain the bounded queue within three seconds");
  }

  #[tokio::test]
  async fn pane_move_rejections_preserve_liveness_and_refresh_stale_ownership() {
    tokio::time::timeout(Duration::from_secs(3), async {
      let (client, mut peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.layout_lease = LeaseStatus { held: true, owned_by_client: true, input_control: None };
      let (controller, control, mut events) = AttachmentController::new(client, &attached, controller_options()).unwrap();
      let runner = tokio::spawn(controller.run());
      for (request_id, code) in [("stale", ErrorCode::InvalidRequest), ("lease-lost", ErrorCode::LayoutLeaseRequired)] {
        control.swap_pane(pane_move_target(), false, request_id.into()).await.unwrap();
        assert!(matches!(read_non_heartbeat_request(&mut peer).await, ClientMessage::SwapPane { request_id: actual, .. } if actual == request_id));
        let keeps_layout = code != ErrorCode::LayoutLeaseRequired;
        let outcome = ctmux_proto::PaneMoveOutcome::Rejected { code, message: "move rejected".into() };
        write_frame(&mut peer, &ServerMessage::PaneMoveResult { request_id: request_id.into(), outcome: outcome.clone() }).await.unwrap();
        assert_eq!(events.recv().await, Some(AttachmentEvent::PaneMoveResult { request_id: request_id.into(), outcome }));
        assert_eq!(control.state().leases().layout.owned_by_client, keeps_layout);
      }
      assert_eq!(control.break_pane(pane_move_target(), None, "after-loss".into()).await, Err(AttachmentCommandError::LayoutLeaseRequired));
      write_frame(&mut peer, &ServerMessage::HeartbeatAck { nonce: 9, session_history: None }).await.unwrap();
      assert_eq!(events.recv().await, Some(AttachmentEvent::HeartbeatAck { nonce: 9 }));
      control.detach().await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Detach);
      write_frame(&mut peer, &ServerMessage::Detached).await.unwrap();
      assert_eq!(runner.await.unwrap().unwrap().reason, AttachExitReason::Detached);
    }).await.expect("rejected pane moves must keep the controller and detach responsive");
  }

  async fn read_non_heartbeat_request(peer: &mut tokio::io::DuplexStream) -> ClientMessage {
    loop {
      match read_frame::<_, ClientMessage>(peer)
        .await
        .unwrap()
        .expect("attachment must remain connected until the expected request")
      {
        ClientMessage::Heartbeat { .. } => {}
        request => return request,
      }
    }
  }

  #[tokio::test]
  async fn contract_16_blocks_divider_before_queue_and_preserves_keyboard_lease_and_heartbeat() {
    tokio::time::timeout(Duration::from_secs(3), async {
      let (client, mut peer) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.handshake_info.protocol_version = ctmux_proto::CONTRACT_V1_1_16;
      attached.layout_lease = LeaseStatus {
        held: true,
        owned_by_client: true,
        input_control: None,
      };
      attached.liveness.heartbeat_interval = Duration::from_millis(10);
      let (controller, control, mut events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      let runner = tokio::spawn(controller.run());
      assert!(control.supports_pane_resize());
      assert!(!control.supports_divider_resize());
      assert!(!control.supports_extended_keys());
      assert_eq!(
        control
          .resize_divider(divider_request(), "unsupported".into())
          .await,
        Err(AttachmentCommandError::DividerResizeUnavailable)
      );
      assert_eq!(control.state().leases().layout, attached.layout_lease);
      control
        .resize_pane(
          "terminal".into(),
          ResizeDirection::Right,
          1,
          "keyboard".into(),
        )
        .await
        .unwrap();
      let mut keyboard_sent = false;
      let mut heartbeat_seen = false;
      while !keyboard_sent || !heartbeat_seen {
        match read_frame::<_, ClientMessage>(&mut peer)
          .await
          .unwrap()
          .unwrap()
        {
          ClientMessage::ResizePane { request_id, .. } => {
            assert_eq!(request_id, "keyboard");
            assert!(!keyboard_sent);
            keyboard_sent = true;
          }
          ClientMessage::Heartbeat { nonce } => {
            write_frame(&mut peer, &ServerMessage::HeartbeatAck { nonce, session_history: None })
              .await
              .unwrap();
            assert_eq!(
              events.recv().await,
              Some(AttachmentEvent::HeartbeatAck { nonce })
            );
            heartbeat_seen = true;
          }
          unexpected => panic!("unsupported drag wrote an unexpected request: {unexpected:?}"),
        }
      }
      control.acquire_lease(LeaseKind::Layout).await.unwrap();
      assert_eq!(
        read_non_heartbeat_request(&mut peer).await,
        ClientMessage::AcquireLease {
          lease: LeaseKind::Layout,
        }
      );
      let status = attached.layout_lease;
      write_frame(
        &mut peer,
        &ServerMessage::LeaseStatus {
          lease: LeaseKind::Layout,
          status: status.clone(),
          notification: false,
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::LeaseStatus {
          lease: LeaseKind::Layout,
          status,
          notification: false
        })
      );
      control.detach().await.unwrap();
      assert_eq!(read_non_heartbeat_request(&mut peer).await, ClientMessage::Detach);
      write_frame(&mut peer, &ServerMessage::Detached)
        .await
        .unwrap();
      assert_eq!(
        runner.await.unwrap().unwrap().reason,
        AttachExitReason::Detached
      );
    })
    .await
    .expect("contract 16 divider rejection must preserve keyboard, heartbeat, lease reply, and detach within three seconds");
  }

  #[tokio::test]
  async fn divider_commands_preserve_exact_targets_and_correlate_nonfatal_errors() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.layout_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(async move { controller.run().await });
    for (id, code) in [
      ("stale", ErrorCode::InvalidRequest),
      ("lease-lost", ErrorCode::LayoutLeaseRequired),
    ] {
      let divider = divider_request();
      control
        .resize_divider(divider.clone(), id.into())
        .await
        .unwrap();
      assert_eq!(
        read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
        Some(ClientMessage::ResizeDivider {
          divider,
          request_id: id.into()
        })
      );
      let outcome = ctmux_proto::PaneResizeOutcome::Rejected {
        code,
        message: "divider changed".into(),
      };
      write_frame(
        &mut peer,
        &ServerMessage::PaneResizeResult {
          request_id: id.into(),
          outcome: outcome.clone(),
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::PaneResizeResult {
          request_id: id.into(),
          outcome
        })
      );
    }
    assert!(!control.state().leases().layout.owned_by_client);
    control.detach().await.unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
      Some(ClientMessage::Detach)
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  #[tokio::test]
  async fn layout_notifications_preserve_reply_identity_and_update_command_authority() {
    let (stream, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(stream, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    for notification in [false, true] {
      let status = LeaseStatus {
        held: !notification,
        owned_by_client: !notification,
        input_control: None,
      };
      write_frame(
        &mut daemon,
        &ServerMessage::LeaseStatus {
          lease: LeaseKind::Layout,
          status: status.clone(),
          notification,
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::LeaseStatus {
          lease: LeaseKind::Layout,
          status,
          notification,
        })
      );
    }
    assert_eq!(
      control
        .resize_pane(
          "terminal-test".into(),
          ctmux_proto::ResizeDirection::Right,
          1,
          "revoked".into()
        )
        .await,
      Err(AttachmentCommandError::LayoutLeaseRequired)
    );
    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  #[tokio::test]
  async fn pane_resize_results_are_correlated_and_rejections_keep_the_controller_running() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.layout_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(async move { controller.run().await });
    let view = ctmux_proto::ViewInfo {
      session_name: "work".into(),
      session_id: "session".into(),
      view_id: "view".into(),
      revision: 1,
      canvas_size: TerminalSize::default(),
      panes: Vec::new(),
      zoomed_terminal_id: None,
      layout: ctmux_proto::ViewLayout::Terminal {
        terminal_id: "terminal".into(),
      },
      terminals: Vec::new(),
    };
    for (request_id, outcome) in [
      (
        "changed",
        ctmux_proto::PaneResizeOutcome::Applied {
          view: Box::new(view.clone()),
        },
      ),
      (
        "no-op",
        ctmux_proto::PaneResizeOutcome::Applied {
          view: Box::new(view),
        },
      ),
      (
        "rejected",
        ctmux_proto::PaneResizeOutcome::Rejected {
          code: ErrorCode::InvalidRequest,
          message: "no matching divider".into(),
        },
      ),
      (
        "lease-lost",
        ctmux_proto::PaneResizeOutcome::Rejected {
          code: ErrorCode::LayoutLeaseRequired,
          message: "resize lease lost".into(),
        },
      ),
    ] {
      control
        .resize_pane(
          "terminal".into(),
          ResizeDirection::Right,
          5,
          request_id.into(),
        )
        .await
        .unwrap();
      assert_eq!(
        read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
        Some(ClientMessage::ResizePane {
          terminal_id: "terminal".into(),
          direction: ResizeDirection::Right,
          amount: 5,
          request_id: request_id.into(),
        })
      );
      write_frame(
        &mut peer,
        &ServerMessage::PaneResizeResult {
          request_id: request_id.into(),
          outcome: outcome.clone(),
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::PaneResizeResult {
          request_id: request_id.into(),
          outcome
        })
      );
    }
    assert!(!control.state().leases().layout.owned_by_client);
    control.detach().await.unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut peer).await.unwrap(),
      Some(ClientMessage::Detach)
    );
    write_frame(&mut peer, &ServerMessage::Detached)
      .await
      .unwrap();
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::Detached
    );
  }

  /// Hold readable final frames until a renderer acknowledgement encounters
  /// the peer's closed write side. This makes the half-close ordering exact.
  struct FinalFramesAfterWriteFailure {
    stream: tokio::io::DuplexStream,
    read_gate: Option<oneshot::Receiver<()>>,
    write_failed: Option<oneshot::Sender<()>>,
    force_write_failure: bool,
  }

  impl AsyncRead for FinalFramesAfterWriteFailure {
    fn poll_read(
      mut self: std::pin::Pin<&mut Self>,
      context: &mut std::task::Context<'_>,
      buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
      if let Some(gate) = &mut self.read_gate
        && std::future::Future::poll(std::pin::Pin::new(gate), context).is_pending()
      {
        return std::task::Poll::Pending;
      }
      self.read_gate = None;
      std::pin::Pin::new(&mut self.stream).poll_read(context, buffer)
    }
  }

  impl AsyncWrite for FinalFramesAfterWriteFailure {
    fn poll_write(
      mut self: std::pin::Pin<&mut Self>,
      context: &mut std::task::Context<'_>,
      buffer: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
      let result = if self.force_write_failure {
        std::task::Poll::Ready(Err(io::Error::from(io::ErrorKind::BrokenPipe)))
      } else {
        std::pin::Pin::new(&mut self.stream).poll_write(context, buffer)
      };
      if matches!(&result, std::task::Poll::Ready(Err(_)))
        && let Some(failed) = self.write_failed.take()
      {
        let _ = failed.send(());
      }
      result
    }

    fn poll_flush(
      mut self: std::pin::Pin<&mut Self>,
      context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
      std::pin::Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(
      mut self: std::pin::Pin<&mut Self>,
      context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
      std::pin::Pin::new(&mut self.stream).poll_shutdown(context)
    }
  }

  #[tokio::test]
  async fn final_output_and_session_exit_survive_a_failed_renderer_acknowledgement_write() {
    let (stream, mut daemon) = tokio::io::duplex(4096);
    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 5,
        sequence_end: 8,
        data: b"end".to_vec(),
      },
    )
    .await
    .unwrap();
    write_frame(
      &mut daemon,
      &ServerMessage::SessionEnded {
        session_id: "session-id".into(),
        exit_code: Some(7),
      },
    )
    .await
    .unwrap();
    drop(daemon);
    let (allow_read, read_gate) = oneshot::channel();
    let (write_failed, failed_write) = oneshot::channel();
    let stream = FinalFramesAfterWriteFailure {
      stream,
      read_gate: Some(read_gate),
      write_failed: Some(write_failed),
      force_write_failure: false,
    };
    let mut attached = attached_session(5, Some(checkpoint(5)), ShellState::default());
    attached.input_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    let options = AttachmentControllerOptions {
      event_queue_capacity: 1,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(stream, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    failed_write.await.unwrap();
    assert_eq!(
      control.input(b"ignored".to_vec()).await,
      Err(AttachmentCommandError::Closed)
    );
    let _ = allow_read.send(());
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 5,
        sequence_end: 8,
        data: b"end".to_vec(),
      })
    );
    control.acknowledge_output(8).await.unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::SessionEnded {
        session_id: "session-id".into(),
        exit_code: Some(7),
      })
    );
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(
      exit.reason,
      AttachExitReason::SessionEnded { exit_code: Some(7) }
    );
    assert_eq!(exit.next_sequence, Some(8));
    assert_eq!(exit.received_sequence, 8);
  }

  #[tokio::test(start_paused = true)]
  async fn failed_writer_drain_is_bounded_even_while_the_peer_keeps_sending() {
    let (stream, mut daemon) = tokio::io::duplex(4096);
    let (write_failed, failed_write) = oneshot::channel();
    let stream = FinalFramesAfterWriteFailure {
      stream,
      read_gate: None,
      write_failed: Some(write_failed),
      force_write_failure: true,
    };
    let mut attached = attached_session(5, None, ShellState::default());
    attached.input_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    attached.liveness = AttachmentLiveness {
      heartbeat_interval: Duration::from_millis(10),
      peer_timeout: Duration::from_millis(30),
    };
    let (controller, control, mut events) =
      AttachmentController::new(stream, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    control.input(b"failed write".to_vec()).await.unwrap();
    failed_write.await.unwrap();
    for nonce in 0..2 {
      tokio::time::advance(Duration::from_millis(10)).await;
      write_frame(
        &mut daemon,
        &ServerMessage::HeartbeatAck {
          nonce,
          session_history: None,
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::HeartbeatAck { nonce })
      );
      assert!(!runner.is_finished());
    }
    // Only ten milliseconds remain in the write-failure drain window; the
    // fresh incoming frame would postpone the ordinary silence timer by 30.
    let exit = tokio::time::timeout(Duration::from_millis(15), runner)
      .await
      .expect("incoming activity prolonged the failed-writer drain")
      .unwrap()
      .unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(5));
  }

  #[tokio::test]
  async fn begin_attach_works_over_a_generic_duplex_stream() {
    check_attach_depth(ctmux_proto::CONTRACT_V1_5_35, None).await;
    check_attach_depth(PROTOCOL_VERSION, Some(64)).await;
  }

  async fn check_attach_depth(
    protocol_version: ctl_core::protocol::ProtocolVersion,
    expected_depth: Option<u64>,
  ) {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let expected_shell_state = shell_state(4, "/workspace");
    let server_shell_state = expected_shell_state.clone();
    let server = tokio::spawn(async move {
      let handshake: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
      assert!(matches!(
        handshake,
        ClientMessage::Handshake { protocol, .. } if protocol == ctmux_proto::protocol_offer()
      ));
      write_frame(
        &mut daemon,
        &ServerMessage::HandshakeAccepted {
          protocol_version,
          protocols: vec![ctmux_proto::protocol_info()],
          server_version: "test".into(),
          build: None,
          heartbeat_interval_ms: 1_000,
          attachment_liveness_timeout_ms: 3_000,
        },
      )
      .await
      .unwrap();

      let attach: ctmux_proto::OpeningRequest = read_frame(&mut daemon).await.unwrap().unwrap();
      assert_eq!(attach.history_rows, expected_depth);
      assert!(matches!(
        attach.request,
        ClientMessage::AttachSession {
          request_input_lease: true,
          request_layout_lease: false,
          request_command_line: true,
          request_running_command: true,
          ..
        }
      ));
      write_frame(
        &mut daemon,
        &ServerMessage::Attached {
          attachment_token: "token".into(),
          session: session_info(),
          earliest_sequence: 0,
          next_sequence: 0,
          replay_from: 0,
          history_gap: false,
          history_manifest: None,
          checkpoint: None,
          history: None,
          terminal_size_mismatch: false,
          input_lease: LeaseStatus {
            held: true,
            owned_by_client: true,
            input_control: None,
          },
          layout_lease: LeaseStatus {
            held: false,
            owned_by_client: false,
            input_control: None,
          },
          shell_state: server_shell_state,
        },
      )
      .await
      .unwrap();
    });

    let (stream, attached) = begin_attach(
      client,
      &ClientIdentity {
        name: "test-client".into(),
        version: "test".into(),
      },
      AttachRequest {
        history_rows: Some(64),
        session: "work".into(),
        resume_from: Some(12),
        terminal_size: TerminalSize::default(),
        request_input_lease: true,
        request_layout_lease: false,
        request_command_line: true,
        request_running_command: true,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await
    .unwrap();

    assert_eq!(attached.session.name, "work");
    assert_eq!(attached.handshake_info.server_version, "test");
    assert_eq!(attached.handshake_info.protocol_version, protocol_version);
    assert!(attached.handshake_info.build.is_none());
    assert!(attached.input_lease.owned_by_client);
    assert_eq!(attached.shell_state, expected_shell_state);
    assert_eq!(
      attached.shell_state_cache().snapshot(),
      expected_shell_state
    );
    assert_eq!(attached.liveness.heartbeat_interval, Duration::from_secs(1));
    assert_eq!(attached.liveness.peer_timeout, Duration::from_secs(3));
    drop(stream);
    server.await.unwrap();
  }

  #[test]
  fn shell_state_cache_applies_only_newer_revisions() {
    let cache = ShellStateCache::new(shell_state(4, "/before"));

    assert!(!cache.apply_if_newer(shell_state(3, "/older")));
    assert!(!cache.apply_if_newer(shell_state(4, "/same")));
    assert_eq!(cache.snapshot(), shell_state(4, "/before"));

    assert!(cache.apply_if_newer(shell_state(5, "/after")));
    assert_eq!(cache.snapshot(), shell_state(5, "/after"));
  }

  #[test]
  fn controller_rejects_a_checkpoint_without_its_history_snapshot() {
    let (client, _daemon) = tokio::io::duplex(64);
    let mut attached = attached_session(7, Some(checkpoint(7)), ShellState::default());
    attached.history = None;

    assert!(matches!(
      AttachmentController::new(client, &attached, controller_options()),
      Err(ClientError::CheckpointHistoryPresenceMismatch)
    ));
  }

  #[test]
  fn controller_rejects_history_from_a_different_checkpoint_boundary() {
    let (client, _daemon) = tokio::io::duplex(64);
    let mut attached = attached_session(7, Some(checkpoint(7)), ShellState::default());
    attached
      .history
      .as_mut()
      .expect("checkpoint fixture includes history")
      .sequence = 6;

    assert!(matches!(
      AttachmentController::new(client, &attached, controller_options()),
      Err(ClientError::InvalidTerminalHistorySequence {
        checkpoint_sequence: 7,
        history_sequence: 6,
      })
    ));
  }

  #[test]
  fn shell_state_cache_is_shared_across_threads() {
    let cache = ShellStateCache::new(shell_state(4, "/before"));
    let worker_cache = cache.clone();

    let did_update =
      std::thread::spawn(move || worker_cache.apply_if_newer(shell_state(5, "/after")))
        .join()
        .unwrap();

    assert!(did_update);
    assert_eq!(cache.snapshot(), shell_state(5, "/after"));
  }

  #[tokio::test]
  async fn shell_state_updates_do_not_advance_renderer_resume_sequence() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(73, None, shell_state(4, "/before"));
    let (controller, _control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let updated_state = shell_state(5, "/after");
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::ShellStateChanged {
        state: updated_state.clone(),
      },
    )
    .await
    .unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::ShellStateChanged {
        state: updated_state.clone(),
      })
    );
    assert_eq!(state.received_sequence(), 73);
    assert_eq!(state.resume_sequence(), Some(73));
    assert_eq!(state.shell_state_cache().snapshot(), updated_state);

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(73));
    assert_eq!(exit.received_sequence, 73);
  }

  #[tokio::test]
  async fn controller_waits_for_detach_acknowledgement() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let mut runner = tokio::spawn(controller.run());

    control.detach().await.unwrap();
    assert_eq!(
      read_frame::<_, ClientMessage>(&mut daemon)
        .await
        .unwrap()
        .unwrap(),
      ClientMessage::Detach
    );
    assert!(
      tokio::time::timeout(Duration::from_millis(20), &mut runner)
        .await
        .is_err(),
      "controller exited before the daemon acknowledged detach"
    );

    write_frame(&mut daemon, &ServerMessage::Detached)
      .await
      .unwrap();
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::Detached);
  }

  #[tokio::test]
  async fn controller_uses_only_renderer_acknowledged_output_for_resume() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();

    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      })
    );
    assert_eq!(state.received_sequence(), 3);
    assert_eq!(state.resume_sequence(), Some(0));

    control.acknowledge_output(3).await.unwrap();
    assert_eq!(state.resume_sequence(), Some(3));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(3));
    assert_eq!(exit.received_sequence, 3);
  }

  #[tokio::test]
  async fn renderer_acknowledgement_waits_until_controller_applies_it() {
    let (client, daemon) = tokio::io::duplex(4096);
    let checkpoint = checkpoint(7);
    let attached = attached_session(7, Some(checkpoint.clone()), ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let acknowledgement =
      tokio::spawn(async move { control.acknowledge_checkpoint(checkpoint.sequence).await });

    tokio::task::yield_now().await;
    assert!(
      !acknowledgement.is_finished(),
      "acknowledgement completed before the controller was running"
    );

    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));
    acknowledgement.await.unwrap().unwrap();
    assert_eq!(state.resume_sequence(), Some(7));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(7));
  }

  #[tokio::test]
  async fn rejected_renderer_acknowledgement_is_returned_to_its_caller() {
    let (client, daemon) = tokio::io::duplex(4096);
    let checkpoint = checkpoint(7);
    let attached = attached_session(7, Some(checkpoint), ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));

    let error = control.acknowledge_output(7).await.unwrap_err();
    assert_eq!(
      error,
      AttachmentAcknowledgementError::Rejected {
        expected: "checkpoint".into(),
        actual: "output acknowledgement".into(),
      }
    );
    assert!(matches!(
      runner.await.unwrap(),
      Err(ClientError::UnexpectedPresentationAcknowledgement { .. })
    ));
    drop(daemon);
  }

  #[tokio::test]
  async fn recovery_checkpoint_invalidates_resume_until_renderer_acknowledges_it() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();
    let Some(AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_end,
      ..
    }) = events.recv().await
    else {
      panic!("expected output event");
    };
    control.acknowledge_output(sequence_end).await.unwrap();
    assert_eq!(state.resume_sequence(), Some(3));

    let checkpoint = checkpoint(10);
    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint: checkpoint.clone(),
        history: Box::new(terminal_history(checkpoint.sequence)),
        history_gap: true,
        history_manifest: None,
      },
    )
    .await
    .unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::Replace {
        checkpoint: checkpoint.clone(),
        history: terminal_history(checkpoint.sequence),
        history_gap: true,
        history_manifest: None,
      })
    );
    assert_eq!(state.received_sequence(), 10);
    assert_eq!(state.resume_sequence(), None);

    control
      .acknowledge_checkpoint(checkpoint.sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), Some(10));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(10));
  }

  #[tokio::test]
  async fn geometry_at_checkpoint_sequence_is_delivered_and_acknowledged() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());
    let checkpoint = checkpoint(10);
    let terminal_size = TerminalSize {
      columns: 132,
      rows: 48,
      pixel_width: 0,
      pixel_height: 0,
    };

    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint: checkpoint.clone(),
        history: Box::new(terminal_history(checkpoint.sequence)),
        history_gap: true,
        history_manifest: None,
      },
    )
    .await
    .unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::Replace {
        checkpoint: checkpoint.clone(),
        history: terminal_history(checkpoint.sequence),
        history_gap: true,
        history_manifest: None,
      })
    );
    control
      .acknowledge_checkpoint(checkpoint.sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), Some(checkpoint.sequence));

    write_frame(
      &mut daemon,
      &ServerMessage::PtyGeometryChanged {
        terminal_size: terminal_size.clone(),
        observed_sequence: checkpoint.sequence,
      },
    )
    .await
    .unwrap();
    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::PtyGeometryChanged {
        terminal_size: terminal_size.clone(),
        observed_sequence: checkpoint.sequence,
      })
    );
    assert_eq!(state.terminal_size(), terminal_size);
    control
      .acknowledge_geometry(checkpoint.sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), Some(checkpoint.sequence));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(checkpoint.sequence));
  }

  #[tokio::test]
  async fn geometry_acknowledgement_preserves_order_without_advancing_raw_resume() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());
    let terminal_size = TerminalSize {
      columns: 132,
      rows: 48,
      pixel_width: 0,
      pixel_height: 0,
    };

    write_frame(
      &mut daemon,
      &ServerMessage::PtyGeometryChanged {
        terminal_size: terminal_size.clone(),
        observed_sequence: 0,
      },
    )
    .await
    .unwrap();
    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();

    assert_eq!(
      events.recv().await,
      Some(AttachmentEvent::PtyGeometryChanged {
        terminal_size: terminal_size.clone(),
        observed_sequence: 0,
      })
    );
    assert_eq!(state.terminal_size(), terminal_size);
    control.acknowledge_geometry(0).await.unwrap();
    assert_eq!(state.resume_sequence(), Some(0));

    let Some(AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_end,
      ..
    }) = events.recv().await
    else {
      panic!("expected output after geometry event");
    };
    control.acknowledge_output(sequence_end).await.unwrap();
    assert_eq!(state.resume_sequence(), Some(3));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(3));
  }

  #[tokio::test]
  async fn incompatible_geometry_keeps_resume_empty_after_later_output() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::PtyGeometryChanged {
        terminal_size: TerminalSize {
          columns: 132,
          rows: 48,
          pixel_width: 0,
          pixel_height: 0,
        },
        observed_sequence: 0,
      },
    )
    .await
    .unwrap();
    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();

    let Some(AttachmentEvent::PtyGeometryChanged {
      observed_sequence, ..
    }) = events.recv().await
    else {
      panic!("expected geometry event");
    };
    control
      .acknowledge_geometry_incompatible(observed_sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), None);

    let Some(AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_end,
      ..
    }) = events.recv().await
    else {
      panic!("expected output after incompatible geometry");
    };
    control.acknowledge_output(sequence_end).await.unwrap();
    assert_eq!(state.resume_sequence(), None);

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, None);
    assert_eq!(exit.received_sequence, 3);
  }

  #[tokio::test]
  async fn incompatible_initial_grid_requires_a_compatible_checkpoint_before_resume() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let options = AttachmentControllerOptions {
      renderer_starts_compatible: false,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let state = controller.state();
    assert_eq!(state.resume_sequence(), None);
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();
    let Some(AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_end,
      ..
    }) = events.recv().await
    else {
      panic!("expected output");
    };
    control.acknowledge_output(sequence_end).await.unwrap();
    assert_eq!(state.resume_sequence(), None);
    loop {
      let message: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
      if matches!(message, ClientMessage::PresentationApplied { sequence: 3 }) {
        break;
      }
    }

    let checkpoint = checkpoint(3);
    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint: checkpoint.clone(),
        history: Box::new(terminal_history(checkpoint.sequence)),
        history_gap: false,
        history_manifest: None,
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));
    control
      .acknowledge_checkpoint_incompatible(checkpoint.sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), None);
    let repeated_progress = tokio::time::timeout(Duration::from_secs(1), async {
      loop {
        let message: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
        if matches!(message, ClientMessage::PresentationApplied { sequence: 3 }) {
          return;
        }
      }
    })
    .await;
    assert!(
      repeated_progress.is_ok(),
      "an incompatible checkpoint still replenishes delivery credit"
    );

    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint: checkpoint.clone(),
        history: Box::new(terminal_history(checkpoint.sequence)),
        history_gap: false,
        history_manifest: None,
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));
    control
      .acknowledge_checkpoint(checkpoint.sequence)
      .await
      .unwrap();
    assert_eq!(state.resume_sequence(), Some(checkpoint.sequence));

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.next_sequence, Some(checkpoint.sequence));
  }

  fn paged_attachment(
    sequence: u64,
    snapshot_id: &str,
    rows: &[TerminalHistoryRow],
  ) -> (AttachedSession, Vec<u8>) {
    let (manifest, checkpoint, history, bytes) =
      history_sync::tests::fixture(sequence, snapshot_id, rows);
    let mut attached = attached_session(sequence, Some(checkpoint), ShellState::default());
    attached.history = Some(history);
    attached.history_manifest = Some(manifest);
    (attached, bytes)
  }

  async fn next_client_message(stream: &mut tokio::io::DuplexStream) -> ClientMessage {
    tokio::time::timeout(Duration::from_secs(1), read_frame(stream))
      .await
      .expect("controller did not send its next message")
      .unwrap()
      .unwrap()
  }

  async fn next_attachment_event(events: &mut AttachmentEvents) -> AttachmentEvent {
    tokio::time::timeout(Duration::from_secs(1), events.recv())
      .await
      .expect("controller did not deliver its next event")
      .unwrap()
  }

  async fn expect_history_request(
    stream: &mut tokio::io::DuplexStream,
    snapshot_id: &str,
    sequence: u64,
  ) {
    assert_eq!(
      next_client_message(stream).await,
      ClientMessage::PresentationApplied { sequence }
    );
    assert!(matches!(next_client_message(stream).await,
      ClientMessage::HistoryRequest { snapshot_id: actual, offset: 0, .. } if actual == snapshot_id));
  }

  #[tokio::test]
  async fn history_waits_for_checkpoint_ack_and_never_advances_the_live_cursor() {
    let rows = vec![
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "retained".repeat(10),
        wrapped: false,
      };
      200
    ];
    for (version, page_bytes) in [
      (ctmux_proto::CONTRACT_V1_3_23, 16 * 1024),
      (ctmux_proto::CONTRACT_V1_4_24, 64 * 1024),
    ] {
      let (mut attached, bytes) = paged_attachment(5, "initial", &rows);
      assert!((16 * 1024..64 * 1024).contains(&bytes.len()));
      attached.handshake_info.protocol_version = version;
      let (client, mut daemon) = tokio::io::duplex(4096);
      let (controller, control, mut events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      let runner = tokio::spawn(controller.run());
      assert!(matches!(
        next_attachment_event(&mut events).await,
        AttachmentEvent::Replace { .. }
      ));
      assert!(
        tokio::time::timeout(
          Duration::from_millis(10),
          read_frame::<_, ClientMessage>(&mut daemon)
        )
        .await
        .is_err()
      );
      control.acknowledge_checkpoint(5).await.unwrap();
      assert_eq!(
        next_client_message(&mut daemon).await,
        ClientMessage::PresentationApplied { sequence: 5 }
      );

      ctmux_proto::write_server_frame(
        &mut daemon,
        &ServerMessage::Output {
          sequence_start: 5,
          sequence_end: 8,
          data: vec![0, 128, 255],
        },
        version,
      )
      .await
      .unwrap();
      assert!(matches!(
        next_attachment_event(&mut events).await,
        AttachmentEvent::Advance { kind: crate::AdvanceKind::Raw, sequence_start: 5, sequence_end: 8, data }
          if data == [0, 128, 255]
      ));

      for (index, page) in bytes.chunks(page_bytes).enumerate() {
        let offset = index * page_bytes;
        let end = offset + page.len();
        assert_eq!(
          next_client_message(&mut daemon).await,
          ClientMessage::HistoryRequest {
            snapshot_id: "initial".into(),
            offset: offset as u64,
            max_bytes: page_bytes as u64,
          }
        );
        ctmux_proto::write_server_frame(
          &mut daemon,
          &ServerMessage::HistoryPage {
            snapshot_id: "initial".into(),
            offset: offset as u64,
            data: page.to_vec(),
            next_offset: (end < bytes.len()).then_some(end as u64),
          },
          version,
        )
        .await
        .unwrap();
      }
      assert!(matches!(next_attachment_event(&mut events).await,
        AttachmentEvent::HistoryReady { rows: actual, .. } if actual.as_ref() == rows));
      assert_eq!(control.state().received_sequence(), 8);
      assert_eq!(control.state().resume_sequence(), Some(5));
      control.acknowledge_output(8).await.unwrap();
      assert_eq!(control.state().resume_sequence(), Some(8));
      drop(daemon);
      assert_eq!(runner.await.unwrap().unwrap().next_sequence, Some(8));
    }
  }

  #[tokio::test]
  async fn late_pages_and_expiration_cannot_cancel_a_replacing_history_snapshot() {
    let old_rows = [TerminalHistoryRow {
      styles: Vec::new(),
      text: "old".into(),
      wrapped: false,
    }];
    let new_rows = [TerminalHistoryRow {
      styles: Vec::new(),
      text: "new".into(),
      wrapped: false,
    }];
    let (attached, _) = paged_attachment(5, "old", &old_rows);
    let (client, mut daemon) = tokio::io::duplex(4096);
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { .. }
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    expect_history_request(&mut daemon, "old", 5).await;

    let (manifest, checkpoint, history, bytes) = history_sync::tests::fixture(5, "new", &new_rows);
    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint,
        history: Box::new(history),
        history_manifest: Some(Box::new(manifest)),
        history_gap: false,
      },
    )
    .await
    .unwrap();
    assert!(matches!(next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { history_manifest: Some(manifest), .. } if manifest.snapshot_id == "new"));
    control.acknowledge_checkpoint(5).await.unwrap();
    expect_history_request(&mut daemon, "new", 5).await;
    // A malformed obsolete page must be ignored by identity before decoding.
    write_frame(
      &mut daemon,
      &ServerMessage::HistoryPage {
        snapshot_id: "old".into(),
        offset: 99,
        data: vec![0xff],
        next_offset: None,
      },
    )
    .await
    .unwrap();
    write_frame(
      &mut daemon,
      &ServerMessage::HistorySnapshotExpired {
        snapshot_id: "old".into(),
      },
    )
    .await
    .unwrap();
    write_frame(
      &mut daemon,
      &ServerMessage::HistoryPage {
        snapshot_id: "new".into(),
        offset: 0,
        data: bytes,
        next_offset: None,
      },
    )
    .await
    .unwrap();
    assert!(matches!(next_attachment_event(&mut events).await,
      AttachmentEvent::HistoryReady { snapshot_id, rows, .. } if snapshot_id == "new" && rows.as_ref() == new_rows));
    assert!(matches!(next_client_message(&mut daemon).await,
      ClientMessage::HistoryReceived { snapshot_id, .. } if snapshot_id == "new"));
    assert!(
      tokio::time::timeout(
        Duration::from_millis(10),
        read_frame::<_, ClientMessage>(&mut daemon)
      )
      .await
      .is_err(),
      "obsolete expiration requested another checkpoint"
    );
    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  async fn send_history_page(
    stream: &mut tokio::io::DuplexStream,
    snapshot_id: &str,
    data: Vec<u8>,
  ) {
    write_frame(
      stream,
      &ServerMessage::HistoryPage {
        snapshot_id: snapshot_id.into(),
        offset: 0,
        data,
        next_offset: None,
      },
    )
    .await
    .unwrap();
  }

  async fn offer_history_checkpoint(
    stream: &mut tokio::io::DuplexStream,
    control: &AttachmentControl,
    events: &mut AttachmentEvents,
    snapshot_id: &str,
    rows: &[TerminalHistoryRow],
    baseline: Option<(&str, usize)>,
  ) -> (String, Vec<u8>) {
    let (mut manifest, checkpoint, history, bytes) =
      history_sync::tests::fixture(5, snapshot_id, rows);
    let content_hash = manifest.content_hash.clone();
    manifest.delta =
      baseline.map(
        |(baseline_hash, baseline_length)| ctmux_proto::HistoryDeltaManifest {
          baseline_hash: baseline_hash.into(),
          literal_bytes: (bytes.len() - baseline_length) as u64,
          copies: vec![ctmux_proto::HistoryDeltaCopy {
            baseline_offset: 0,
            target_offset: 0,
            bytes: baseline_length as u64,
          }],
        },
      );
    write_frame(
      stream,
      &ServerMessage::Checkpoint {
        checkpoint,
        history: Box::new(history),
        history_manifest: Some(Box::new(manifest)),
        history_gap: false,
      },
    )
    .await
    .unwrap();
    assert!(matches!(next_attachment_event(events).await,
      AttachmentEvent::Replace { history_manifest: Some(manifest), .. }
        if manifest.snapshot_id == snapshot_id && manifest.delta.is_none()));
    control.acknowledge_checkpoint(5).await.unwrap();
    assert_eq!(
      next_client_message(stream).await,
      ClientMessage::PresentationApplied { sequence: 5 },
    );
    (content_hash, bytes)
  }

  async fn expect_delta_request(
    daemon: &mut tokio::io::DuplexStream,
    expected_id: &str,
    expected_hash: &str,
  ) {
    assert!(matches!(next_client_message(daemon).await,
      ClientMessage::HistoryDeltaRequest { snapshot_id, baseline_hash, offset: 0, .. }
        if snapshot_id == expected_id && baseline_hash == expected_hash));
  }

  async fn expect_received_history(
    daemon: &mut tokio::io::DuplexStream,
    events: &mut AttachmentEvents,
    expected_id: &str,
    expected_hash: &str,
    expected_rows: &[TerminalHistoryRow],
  ) {
    assert!(matches!(next_attachment_event(events).await,
      AttachmentEvent::HistoryReady { snapshot_id, rows, .. }
        if snapshot_id == expected_id && rows.as_ref() == expected_rows));
    assert_eq!(
      next_client_message(daemon).await,
      ClientMessage::HistoryReceived {
        snapshot_id: expected_id.into(),
        content_hash: expected_hash.into()
      },
    );
  }

  #[tokio::test]
  async fn remote_history_negotiates_compression_for_full_and_incremental_pages() {
    use ctmux_proto::{
      CONTRACT_V1_5_29, CONTRACT_V1_5_30, write_sized_server_frame_with_compression,
    };

    for version in [CONTRACT_V1_5_29, CONTRACT_V1_5_30] {
      let row = TerminalHistoryRow {
        text: "界  ".repeat(24),
        wrapped: false,
        styles: Vec::new(),
      };
      let mut rows = vec![row.clone(); 12];
      let (mut attached, initial) = paged_attachment(5, "initial", &rows);
      attached.handshake_info.protocol_version = version;
      let initial_hash = attached
        .history_manifest
        .as_ref()
        .unwrap()
        .content_hash
        .clone();
      let (client, mut daemon) = tokio::io::duplex(8192);
      let options = AttachmentControllerOptions {
        history_compression: HistoryCompression::Zstd,
        ..controller_options()
      };
      let (controller, control, mut events) =
        AttachmentController::new(client, &attached, options).unwrap();
      let runner = tokio::spawn(controller.run());
      assert!(matches!(
        next_attachment_event(&mut events).await,
        AttachmentEvent::Replace { .. }
      ));
      control.acknowledge_checkpoint(5).await.unwrap();
      assert_eq!(
        next_client_message(&mut daemon).await,
        ClientMessage::PresentationApplied { sequence: 5 }
      );

      let initial_size = initial.len();
      let mut page = initial;
      let mut hash = initial_hash.clone();
      for id in ["initial", "appended"] {
        let delta = id == "appended";
        if delta {
          rows.extend(vec![row.clone(); 12]);
          let (next_hash, bytes) = offer_history_checkpoint(
            &mut daemon,
            &control,
            &mut events,
            id,
            &rows,
            Some((&initial_hash, initial_size)),
          )
          .await;
          hash = next_hash;
          page = bytes[initial_size..].to_vec();
        }
        let request = next_client_message(&mut daemon).await;
        let compression = if version == CONTRACT_V1_5_30 {
          assert_eq!(
            request,
            ClientMessage::HistoryZstdRequest {
              snapshot_id: id.into(),
              baseline_hash: delta.then(|| initial_hash.clone()),
              offset: 0,
              max_bytes: 65_536,
            }
          );
          HistoryCompression::Zstd
        } else {
          assert!(matches!(
            (delta, request),
            (false, ClientMessage::HistoryRequest { .. })
              | (true, ClientMessage::HistoryDeltaRequest { .. })
          ));
          HistoryCompression::None
        };
        let sent = write_sized_server_frame_with_compression(
          &mut daemon,
          &ServerMessage::HistoryPage {
            snapshot_id: id.into(),
            offset: 0,
            data: page.clone(),
            next_offset: None,
          },
          version,
          compression,
        )
        .await
        .unwrap();
        assert_eq!(sent < page.len() / 2, version == CONTRACT_V1_5_30);
        expect_received_history(&mut daemon, &mut events, id, &hash, &rows).await;
      }
      drop(daemon);
      runner.await.unwrap().unwrap();
    }
  }

  #[tokio::test]
  async fn incremental_history_retains_verified_baselines_and_falls_back_to_full_pages() {
    let mut rows = vec![TerminalHistoryRow {
      styles: vec![ctmux_proto::TerminalHistoryStyleSpan {
        start: 0,
        length: 1,
        style: ctmux_proto::TerminalStyle {
          bold: true,
          ..ctmux_proto::TerminalStyle::default()
        },
      }],
      text: "界".into(),
      wrapped: false,
    }];
    let (attached, old_bytes) = paged_attachment(5, "initial", &rows);
    let initial_hash = attached
      .history_manifest
      .as_ref()
      .unwrap()
      .content_hash
      .clone();
    let (client, mut daemon) = tokio::io::duplex(4096);
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { .. }
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    expect_history_request(&mut daemon, "initial", 5).await;
    send_history_page(&mut daemon, "initial", old_bytes.clone()).await;
    assert!(matches!(next_attachment_event(&mut events).await,
      AttachmentEvent::HistoryReady { rows: actual, .. } if actual.as_ref() == rows));
    control.request_checkpoint().await.unwrap();
    assert_eq!(
      next_client_message(&mut daemon).await,
      ClientMessage::HistoryReceived {
        snapshot_id: "initial".into(),
        content_hash: initial_hash.clone()
      }
    );
    assert_eq!(
      next_client_message(&mut daemon).await,
      ClientMessage::RequestCheckpoint { history_rows: None }
    );

    let mut history_hash = initial_hash;
    let mut history_len = old_bytes.len();
    for name in ["delta", "unavailable", "corrupt"] {
      rows.push(TerminalHistoryRow {
        styles: Vec::new(),
        text: name.into(),
        wrapped: false,
      });
      let (hash, body) = offer_history_checkpoint(
        &mut daemon,
        &control,
        &mut events,
        name,
        &rows,
        Some((&history_hash, history_len)),
      )
      .await;
      expect_delta_request(&mut daemon, name, &history_hash).await;
      let literal = &body[history_len..];
      history_len = body.len();
      history_hash = hash;
      match name {
        "delta" => send_history_page(&mut daemon, name, literal.to_vec()).await,
        "unavailable" => write_frame(
          &mut daemon,
          &ServerMessage::HistoryDeltaUnavailable {
            snapshot_id: name.into(),
          },
        )
        .await
        .unwrap(),
        "corrupt" => send_history_page(&mut daemon, name, vec![b'x'; literal.len()]).await,
        _ => unreachable!(),
      }
      if name != "delta" {
        assert!(matches!(next_client_message(&mut daemon).await,
          ClientMessage::HistoryRequest { snapshot_id, offset: 0, .. } if snapshot_id == name));
        assert!(events.try_recv().is_err());
        send_history_page(&mut daemon, name, body).await;
      }
      expect_received_history(&mut daemon, &mut events, name, &history_hash, &rows).await;
    }
    offer_history_checkpoint(&mut daemon, &control, &mut events, "unchanged", &rows, None).await;
    expect_received_history(&mut daemon, &mut events, "unchanged", &history_hash, &rows).await;

    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  #[tokio::test]
  async fn current_history_expiration_requests_a_fresh_checkpoint_without_a_lease() {
    let rows = [TerminalHistoryRow {
      styles: Vec::new(),
      text: "retained".into(),
      wrapped: false,
    }];
    let (attached, _) = paged_attachment(5, "expired", &rows);
    let (client, mut daemon) = tokio::io::duplex(4096);
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { .. }
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    expect_history_request(&mut daemon, "expired", 5).await;
    write_frame(
      &mut daemon,
      &ServerMessage::HistorySnapshotExpired {
        snapshot_id: "expired".into(),
      },
    )
    .await
    .unwrap();
    assert_eq!(
      next_client_message(&mut daemon).await,
      ClientMessage::RequestCheckpoint { history_rows: None }
    );
    assert!(!control.state().leases().input.owned_by_client);
    assert!(!control.state().leases().layout.owned_by_client);

    let (manifest, checkpoint, history, bytes) = history_sync::tests::fixture(5, "fresh", &rows);
    write_frame(
      &mut daemon,
      &ServerMessage::Checkpoint {
        checkpoint,
        history: Box::new(history),
        history_manifest: Some(Box::new(manifest)),
        history_gap: false,
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { .. }
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    expect_history_request(&mut daemon, "fresh", 5).await;
    write_frame(
      &mut daemon,
      &ServerMessage::HistoryPage {
        snapshot_id: "fresh".into(),
        offset: 0,
        data: bytes,
        next_offset: None,
      },
    )
    .await
    .unwrap();
    assert!(matches!(next_attachment_event(&mut events).await,
      AttachmentEvent::HistoryReady { snapshot_id, .. } if snapshot_id == "fresh"));
    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  #[tokio::test]
  async fn a_full_advisory_queue_keeps_checkpoint_ack_live_and_history_precedes_exit() {
    let (attached, _) = paged_attachment(5, "empty", &[]);
    let (client, mut daemon) = tokio::io::duplex(4096);
    let options = AttachmentControllerOptions {
      event_queue_capacity: 2,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::Replace { .. }
    ));
    for nonce in 1..=2 {
      write_frame(
        &mut daemon,
        &ServerMessage::HeartbeatAck {
          nonce,
          session_history: None,
        },
      )
      .await
      .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(1), async {
      while events.receiver.len() != 2 {
        tokio::task::yield_now().await;
      }
    })
    .await
    .expect("advisory events did not fill the bounded queue");
    tokio::time::timeout(Duration::from_secs(1), control.acknowledge_checkpoint(5))
      .await
      .expect("full advisory queue blocked the checkpoint acknowledgement")
      .unwrap();
    // A final stream event is already readable while completed empty history
    // waits for the same full channel. Completion must survive normal exit.
    write_frame(
      &mut daemon,
      &ServerMessage::SessionEnded {
        session_id: "session-id".into(),
        exit_code: Some(0),
      },
    )
    .await
    .unwrap();
    for nonce in 1..=2 {
      assert_eq!(
        next_attachment_event(&mut events).await,
        AttachmentEvent::HeartbeatAck { nonce }
      );
    }
    assert!(matches!(next_attachment_event(&mut events).await,
      AttachmentEvent::HistoryReady { snapshot_id, rows, .. } if snapshot_id == "empty" && rows.is_empty()));
    assert!(matches!(
      next_attachment_event(&mut events).await,
      AttachmentEvent::SessionEnded { .. }
    ));
    assert_eq!(
      runner.await.unwrap().unwrap().reason,
      AttachExitReason::SessionEnded { exit_code: Some(0) }
    );
  }

  #[tokio::test]
  async fn acknowledgement_ledger_backpressures_until_the_renderer_advances() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let attached = attached_session(0, None, ShellState::default());
    let options = AttachmentControllerOptions {
      event_queue_capacity: 1,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());

    for (sequence_start, sequence_end, data) in [(0, 1, b"a".as_slice()), (1, 2, b"b".as_slice())] {
      write_frame(
        &mut daemon,
        &ServerMessage::Output {
          sequence_start,
          sequence_end,
          data: data.to_vec(),
        },
      )
      .await
      .unwrap();
    }

    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 1,
        ..
      })
    ));
    assert!(events.try_recv().is_err());
    assert!(!runner.is_finished());

    tokio::time::timeout(Duration::from_secs(1), async {
      while control.state().statistics().pending_events != 2 {
        tokio::task::yield_now().await;
      }
    })
    .await
    .expect("receipt behind the presentation ledger was not counted");
    let before = control.state().statistics().event_lag_ms.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(control.state().statistics().event_lag_ms.unwrap() > before);

    control.acknowledge_output(1).await.unwrap();
    assert_eq!(control.state().statistics().pending_events, 1);
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 2,
        ..
      })
    ));
    control.acknowledge_output(2).await.unwrap();
    assert_eq!(control.state().statistics().pending_events, 0);
    assert!(control.state().statistics().event_lag_ms.is_some());

    tokio::time::timeout(Duration::from_secs(1), async {
      loop {
        let message: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
        if let ClientMessage::PresentationApplied { sequence } = message
          && sequence == 2
        {
          return;
        }
      }
    })
    .await
    .expect("renderer progress was not sent to the daemon");

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(2));
  }

  #[tokio::test(start_paused = true)]
  async fn initial_checkpoint_receipt_includes_time_before_controller_run() {
    let (client, daemon) = tokio::io::duplex(4096);
    let attached = attached_session(5, Some(checkpoint(5)), ShellState::default());
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    assert_eq!(control.state().statistics().pending_events, 1);
    tokio::time::advance(Duration::from_millis(25)).await;
    let runner = tokio::spawn(controller.run());
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Replace { .. })
    ));
    control.acknowledge_checkpoint(5).await.unwrap();
    let statistics = control.state().statistics();
    assert_eq!(statistics.pending_events, 0);
    assert_eq!(statistics.event_lag_ms, Some(25.0));
    assert_eq!(statistics.downloaded_bytes, 0);
    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  #[tokio::test(start_paused = true)]
  async fn heartbeat_statistics_update_before_a_full_presentation_queue_drains() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.liveness.heartbeat_interval = Duration::from_millis(100);
    let options = AttachmentControllerOptions {
      event_queue_capacity: 1,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());
    let nonce = match read_frame::<_, ClientMessage>(&mut daemon)
      .await
      .unwrap()
      .unwrap()
    {
      ClientMessage::Heartbeat { nonce } => nonce,
      other => panic!("expected heartbeat, got {other:?}"),
    };
    for sequence_start in 0..2 {
      write_frame(
        &mut daemon,
        &ServerMessage::Output {
          sequence_start,
          sequence_end: sequence_start + 1,
          data: vec![b'a'],
        },
      )
      .await
      .unwrap();
    }
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 1,
        ..
      })
    ));
    tokio::time::advance(Duration::from_millis(20)).await;
    let history = ctmux_proto::SessionHistoryStatistics {
      session_id: "session-id".into(),
      retained_bytes: 42,
    };
    write_frame(
      &mut daemon,
      &ServerMessage::HeartbeatAck {
        nonce,
        session_history: Some(history.clone()),
      },
    )
    .await
    .unwrap();
    // The reader can observe the ACK while output still blocks presentation
    // and the second output fills the incoming queue.
    for _ in 0..20 {
      if control.state().statistics().round_trip_ms.is_some() {
        break;
      }
      tokio::task::yield_now().await;
    }
    let statistics = control.state().statistics();
    assert_eq!(statistics.round_trip_ms, Some(20.0));
    assert_eq!(statistics.session_history, Some(history));
    assert_eq!(statistics.pending_events, 2);
    assert!(events.try_recv().is_err());
    control.acknowledge_output(1).await.unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 2,
        ..
      })
    ));
    control.acknowledge_output(2).await.unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::HeartbeatAck { .. })
    ));
    drop(daemon);
    runner.await.unwrap().unwrap();
  }

  #[tokio::test]
  async fn heartbeat_history_requires_the_negotiated_contract_and_session_identity() {
    for (version, history, accepted) in [
      (ctmux_proto::CONTRACT_V1_2_21, None, true),
      (
        ctmux_proto::CONTRACT_V1_2_21,
        Some(("session-id", 10)),
        false,
      ),
      (ctmux_proto::CONTRACT_V1_2_22, Some(("", 10)), false),
      (
        ctmux_proto::CONTRACT_V1_2_22,
        Some(("session-id", 10)),
        true,
      ),
    ] {
      let (client, mut daemon) = tokio::io::duplex(4096);
      let mut attached = attached_session(0, None, ShellState::default());
      attached.handshake_info.protocol_version = version;
      let (controller, control, mut events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      let runner = tokio::spawn(controller.run());
      let history =
        history.map(
          |(session_id, retained_bytes)| ctmux_proto::SessionHistoryStatistics {
            session_id: session_id.into(),
            retained_bytes,
          },
        );
      write_frame(
        &mut daemon,
        &ServerMessage::HeartbeatAck {
          nonce: 1,
          session_history: history.clone(),
        },
      )
      .await
      .unwrap();
      if accepted {
        assert!(matches!(
          events.recv().await,
          Some(AttachmentEvent::HeartbeatAck { .. })
        ));
        assert_eq!(control.state().statistics().session_history, history);
        assert_eq!(control.state().statistics().round_trip_ms, None);
        drop(daemon);
        runner.await.unwrap().unwrap();
      } else {
        assert!(runner.await.unwrap().is_err());
        assert_eq!(control.state().statistics().session_history, None);
      }
    }
  }

  #[tokio::test]
  async fn restore_checkpoint_resets_the_raw_renderer_before_its_state_stream() {
    let mut checkpoint = checkpoint(12);
    checkpoint.payload = b"state".to_vec();
    checkpoint.input_prefix = vec![0xe6];
    let mut expected = CHECKPOINT_RENDERER_RESET.to_vec();
    expected.extend_from_slice(&checkpoint.payload);
    expected.extend_from_slice(&checkpoint.input_prefix);

    let (mut writer, mut reader) = tokio::io::duplex(128);
    let restore = tokio::spawn(async move { restore_checkpoint(&mut writer, &checkpoint).await });
    let mut actual = vec![0; expected.len()];
    reader.read_exact(&mut actual).await.unwrap();
    restore.await.unwrap().unwrap();

    assert_eq!(actual, expected);
  }

  #[tokio::test]
  async fn full_presentation_queue_keeps_heartbeats_live_and_drains_after_progress() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.liveness = AttachmentLiveness {
      heartbeat_interval: Duration::from_millis(10),
      peer_timeout: Duration::from_millis(100),
    };
    let options = AttachmentControllerOptions {
      event_queue_capacity: 1,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());

    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 0,
        sequence_end: 3,
        data: b"abc".to_vec(),
      },
    )
    .await
    .unwrap();

    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 3,
        ..
      })
    ));
    write_frame(
      &mut daemon,
      &ServerMessage::Output {
        sequence_start: 3,
        sequence_end: 6,
        data: b"def".to_vec(),
      },
    )
    .await
    .unwrap();

    let heartbeat = tokio::time::timeout(Duration::from_millis(100), async {
      loop {
        let message: ClientMessage = read_frame(&mut daemon)
          .await
          .unwrap()
          .expect("controller closed before heartbeat");
        if matches!(message, ClientMessage::Heartbeat { .. }) {
          return message;
        }
      }
    })
    .await
    .expect("controller stopped heartbeating while presentation queue was full");
    assert!(matches!(heartbeat, ClientMessage::Heartbeat { .. }));

    assert!(!runner.is_finished());
    control.acknowledge_output(3).await.unwrap();
    assert!(matches!(
      events.recv().await,
      Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end: 6,
        ..
      })
    ));
    control.acknowledge_output(6).await.unwrap();

    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(6));
    assert_eq!(exit.received_sequence, 6);
  }

  #[tokio::test(start_paused = true)]
  async fn silent_peer_disconnects_even_when_input_or_heartbeat_writes_are_blocked() {
    for send_input in [true, false] {
      // One byte of capacity guarantees every protocol frame backpressures
      // until the peer reads it. Keep the peer alive, but stop reading after
      // confirming that the writer entered either its input or heartbeat path.
      let (client, mut daemon) = tokio::io::duplex(1);
      let mut attached = attached_session(5, None, ShellState::default());
      attached.input_lease = LeaseStatus {
        held: true,
        owned_by_client: true,
        input_control: None,
      };
      attached.liveness = AttachmentLiveness {
        heartbeat_interval: Duration::from_millis(10),
        peer_timeout: Duration::from_millis(30),
      };
      let (controller, control, _events) =
        AttachmentController::new(client, &attached, controller_options()).unwrap();
      let mut runner = tokio::spawn(controller.run());
      if send_input {
        control.input(b"blocked input".to_vec()).await.unwrap();
      }
      daemon.read_u8().await.unwrap();

      let result = tokio::time::timeout(Duration::from_millis(100), &mut runner).await;
      if result.is_err() {
        runner.abort();
      }
      let exit = result
        .expect("a blocked write prevented peer-silence detection")
        .unwrap()
        .unwrap();
      assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
      assert_eq!(exit.next_sequence, Some(5));
      assert_eq!(exit.received_sequence, 5);
    }
  }

  #[tokio::test(start_paused = true)]
  async fn incoming_activity_keeps_a_backpressured_connection_alive() {
    let (client, mut daemon) = tokio::io::duplex(1);
    let mut attached = attached_session(5, None, ShellState::default());
    attached.input_lease = LeaseStatus {
      held: true,
      owned_by_client: true,
      input_control: None,
    };
    attached.liveness = AttachmentLiveness {
      heartbeat_interval: Duration::from_millis(10),
      peer_timeout: Duration::from_millis(30),
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    control.input(b"blocked input".to_vec()).await.unwrap();
    daemon.read_u8().await.unwrap();

    for nonce in 0..10 {
      tokio::time::advance(Duration::from_millis(15)).await;
      write_frame(
        &mut daemon,
        &ServerMessage::HeartbeatAck {
          nonce,
          session_history: None,
        },
      )
      .await
      .unwrap();
      assert_eq!(
        events.recv().await,
        Some(AttachmentEvent::HeartbeatAck { nonce })
      );
      assert!(!runner.is_finished());
    }
    drop(daemon);
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(5));
  }

  #[tokio::test]
  async fn fragmented_replay_larger_than_the_event_queue_drains_without_reconnect() {
    const OUTPUT_COUNT: u64 = 256;

    let (client, mut daemon) = tokio::io::duplex(64 * 1024);
    let attached = attached_session(0, None, ShellState::default());
    let options = AttachmentControllerOptions {
      event_queue_capacity: 4,
      ..controller_options()
    };
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, options).unwrap();
    let runner = tokio::spawn(controller.run());
    let daemon_task = tokio::spawn(async move {
      for sequence_start in 0..OUTPUT_COUNT {
        write_frame(
          &mut daemon,
          &ServerMessage::Output {
            sequence_start,
            sequence_end: sequence_start + 1,
            data: b"x".to_vec(),
          },
        )
        .await
        .unwrap();
      }

      loop {
        let message: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
        if matches!(
          message,
          ClientMessage::PresentationApplied {
            sequence: OUTPUT_COUNT
          }
        ) {
          return;
        }
      }
    });

    for expected_sequence in 1..=OUTPUT_COUNT {
      let Some(AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_end,
        ..
      }) = events.recv().await
      else {
        panic!("fragmented replay ended before sequence {expected_sequence}");
      };
      assert_eq!(sequence_end, expected_sequence);
      control.acknowledge_output(sequence_end).await.unwrap();
      if expected_sequence % 16 == 0 {
        tokio::task::yield_now().await;
      }
    }

    daemon_task.await.unwrap();
    let exit = runner.await.unwrap().unwrap();
    assert_eq!(exit.reason, AttachExitReason::ConnectionClosed);
    assert_eq!(exit.next_sequence, Some(OUTPUT_COUNT));
    assert_eq!(exit.received_sequence, OUTPUT_COUNT);
  }

  #[tokio::test]
  async fn get_shell_state_uses_a_one_shot_request() {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let expected_shell_state = shell_state(7, "/project");
    let server_shell_state = expected_shell_state.clone();
    let server = tokio::spawn(async move {
      let handshake: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
      assert!(matches!(
        handshake,
        ClientMessage::Handshake { protocol, .. } if protocol == ctmux_proto::protocol_offer()
      ));
      write_frame(
        &mut daemon,
        &ServerMessage::HandshakeAccepted {
          protocol_version: PROTOCOL_VERSION,
          protocols: vec![ctmux_proto::protocol_info()],
          server_version: "test".into(),
          build: None,
          heartbeat_interval_ms: 1_000,
          attachment_liveness_timeout_ms: 3_000,
        },
      )
      .await
      .unwrap();

      let request: ClientMessage = read_frame(&mut daemon).await.unwrap().unwrap();
      assert!(matches!(
        request,
        ClientMessage::GetShellState { ref session } if session == "work"
      ));
      write_frame(
        &mut daemon,
        &ServerMessage::ShellStateResponse {
          session: session_info(),
          shell_state: server_shell_state,
        },
      )
      .await
      .unwrap();
    });

    let snapshot = get_shell_state(
      client,
      &ClientIdentity {
        name: "test-client".into(),
        version: "test".into(),
      },
      "work",
    )
    .await
    .unwrap();

    assert_eq!(snapshot.session.name, "work");
    assert_eq!(snapshot.shell_state, expected_shell_state);
    server.await.unwrap();
  }

  fn controller_options() -> AttachmentControllerOptions {
    AttachmentControllerOptions::default()
  }

  fn attached_session(
    replay_from: u64,
    checkpoint: Option<TerminalCheckpoint>,
    shell_state: ShellState,
  ) -> AttachedSession {
    let history = checkpoint
      .as_ref()
      .map(|checkpoint| terminal_history(checkpoint.sequence));
    AttachedSession {
      handshake_info: HandshakeInfo {
        server_version: "test".into(),
        protocol_version: PROTOCOL_VERSION,
        protocols: vec![ctmux_proto::protocol_info()],
        build: None,
        attachment_liveness: AttachmentLiveness {
          heartbeat_interval: Duration::from_mins(1),
          peer_timeout: Duration::from_mins(3),
        },
      },
      attachment_token: "token".into(),
      session: session_info(),
      replay_from,
      history_gap: false,
      history_manifest: None,
      checkpoint,
      history,
      terminal_size_mismatch: false,
      input_lease: LeaseStatus {
        held: false,
        owned_by_client: false,
        input_control: None,
      },
      layout_lease: LeaseStatus {
        held: false,
        owned_by_client: false,
        input_control: None,
      },
      shell_state_cache: ShellStateCache::new(shell_state.clone()),
      shell_state,
      liveness: AttachmentLiveness {
        heartbeat_interval: Duration::from_mins(1),
        peer_timeout: Duration::from_mins(3),
      },
    }
  }

  fn checkpoint(sequence: u64) -> TerminalCheckpoint {
    TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence,
      terminal_size: TerminalSize::default(),
      payload: Vec::new(),
      input_prefix: Vec::new(),
    }
  }

  fn terminal_history(sequence: u64) -> TerminalHistorySnapshot {
    TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
      sequence,
      generation: 0,
      revision: 0,
      retained_bytes: 0,
      truncated: false,
      lines: Vec::new(),
    }
  }

  fn session_info() -> SessionInfo {
    SessionInfo {
      view_id: "view-test".into(),
      terminal_id: "terminal-test".into(),
      session_id: "session-id".into(),
      name: "work".into(),
      status: ctmux_proto::SessionStatus::Running,
      created_at_ms: 0,
      next_sequence: 0,
      terminal_size: TerminalSize::default(),
    }
  }

  fn shell_state(revision: u64, cwd: &str) -> ShellState {
    ShellState {
      revision,
      cwd: Some(cwd.into()),
      ..ShellState::default()
    }
  }
}
