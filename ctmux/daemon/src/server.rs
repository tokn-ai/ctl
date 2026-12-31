use crate::history_snapshot::PhysicalHistory;
use crate::session::{
  AttachSnapshot, AttachmentRegistration, InputAction, LiveDelivery, PaneMoveError,
  SessionControlError, SessionEvent, SessionManager, SessionManagerError, Terminal,
};
use crate::workspace_runtime::Workspace;
use ctmux_core::JournalError;
use ctmux_ipc::{
  HotreloadOutcome, LOCAL_CONTROL_CONTRACT_V1_1_2, LOCAL_CONTROL_CONTRACT_V1_1_3,
  LOCAL_CONTROL_CONTRACT_V1_1_4, LOCAL_CONTROL_SUPPORTED_PROTOCOL_VERSIONS,
  LocalControlClientMessage, LocalControlErrorCode, LocalControlServerMessage,
  read_local_control_frame, write_local_control_frame,
};
use ctmux_proto::{
  ARCHIVE_CHUNK_BYTES, ClientMessage, CodecError, ErrorCode, FrameReader, HistoryCompression,
  LeaseKind, MAX_ARCHIVE_TRANSFER_BYTES, PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS,
  ServerMessage, ShellState, TerminalHistoryManifest, TerminalHistorySnapshot, history_page_bytes,
  read_sized_frame, supports_incremental_history,
};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use thiserror::Error;
type OwnedReadHalf = tokio::io::ReadHalf<Stream>;
type OwnedWriteHalf = tokio::io::WriteHalf<Stream>;
use ctmux_ipc::Stream;
#[cfg(windows)]
use ctmux_ipc::windows::Listener;
#[cfg(unix)]
use tokio::net::UnixListener as Listener;
use tokio::sync::{Notify, broadcast, watch};
use tokio::time::{Instant, sleep_until, timeout_at};
#[cfg(all(test, unix))]
use uuid::Uuid;

mod hotreload;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use hotreload::run_inherited;

mod admission;
use admission::{MutationKind, MutationPermit, RestartCoordinator, RestartCoordinatorError};

mod events;
mod history_delta;
mod history_write;
mod state_delivery;
use state_delivery::StateDelivery;
mod traffic;
use traffic::{CheckpointReason, write_data_frame, write_negotiated_frame};

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod handoff_tests;

const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MIN_ATTACHMENT_LIVENESS_TIMEOUT: Duration = Duration::from_millis(100);
pub const MAX_ATTACHMENT_LIVENESS_TIMEOUT: Duration = Duration::from_mins(5);
pub const DEFAULT_ATTACHMENT_LIVENESS_TIMEOUT: Duration = Duration::from_secs(30);
// An attachment cannot prove liveness before receiving `attached`, because
// that response carries its token, checkpoint, leases, and heartbeat cadence.
// Bound this admission write separately from post-attach liveness.
const INITIAL_ATTACHMENT_DELIVERY_TIMEOUT: Duration = Duration::from_mins(5);
const MAX_PRESENTATION_WINDOW_BYTES: u64 = 8 * 1024 * 1024;
const MIN_OUTPUT_FRAME_CHARGE_BYTES: u64 = 4 * 1024;
const MAX_OUTPUT_FRAME_BYTES: usize = 64 * 1024;
const SMALL_OUTPUT_INTERVAL: Duration = Duration::from_millis(16);
const HISTORY_SNAPSHOT_IDLE_TTL: Duration = Duration::from_mins(2);
const MAX_RECENT_HISTORY_BYTES: usize = 16 * 1024;
// The checkpoint's JSON preview is uncompressed even on remote attachments.
// Leave the bulk of a bounded window to the negotiated page encoding.
const MAX_WINDOW_PREVIEW_BYTES: usize = 1024;
const MAX_RECENT_HISTORY_LINES: usize = 64;
const LOCAL_CONTROL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
// A GUI retains an already-handshaken control stream while it waits for its
// active attachment to detach (currently up to five seconds). Keep that
// armed operation alive long enough for a serialized window transition, but
// still bound it. Once any restart is accepted, all other control handlers
// are canceled so this longer pre-restart window cannot delay draining.
const LOCAL_CONTROL_ARMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_DRAINING_MESSAGE: &str = "ctmuxd is draining for a cooperative restart";
const HOTRELOAD_CONFIRMATION_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
#[cfg_attr(
  any(target_os = "linux", target_os = "macos", windows),
  derive(serde::Deserialize, serde::Serialize)
)]
pub struct DaemonConfig {
  pub socket_path: PathBuf,
  pub journal_capacity_bytes: usize,
  pub checkpoint_interval_bytes: usize,
  pub startup_idle_timeout: Duration,
  /// Maximum silence before a transport expires, and the reconnect grace used
  /// after an unexpected transport loss.
  pub attachment_liveness_timeout: Duration,
}

impl Default for DaemonConfig {
  fn default() -> Self {
    Self {
      socket_path: ctmux_ipc::socket_path(),
      journal_capacity_bytes: 4 * 1024 * 1024,
      checkpoint_interval_bytes: 256 * 1024,
      startup_idle_timeout: Duration::from_secs(10),
      attachment_liveness_timeout: DEFAULT_ATTACHMENT_LIVENESS_TIMEOUT,
    }
  }
}

#[derive(Debug, Error)]
pub enum DaemonError {
  #[error("could not prepare the runtime directory: {0}")]
  RuntimeDirectory(#[source] io::Error),
  #[error("another ctmuxd is already listening at {0}")]
  AlreadyRunning(PathBuf),
  #[error("could not bind local socket {path}: {source}")]
  Bind { path: PathBuf, source: io::Error },
  #[error("could not derive local-control socket from {path}: {source}")]
  ControlSocketPath { path: PathBuf, source: io::Error },
  #[error("daemon I/O error: {0}")]
  Io(#[from] io::Error),
  #[error("attachment liveness timeout {actual:?} must be between {minimum:?} and {maximum:?}")]
  InvalidAttachmentLivenessTimeout {
    actual: Duration,
    minimum: Duration,
    maximum: Duration,
  },
  #[error("could not lock local endpoint startup at {path}: {source}")]
  EndpointStartupLock { path: PathBuf, source: io::Error },
  #[error("could not open or save the terminal workspace: {0}")]
  Workspace(#[source] io::Error),
}

impl DaemonError {
  /// Classify startup/runtime failure without exposing endpoint paths or raw errors.
  #[must_use]
  pub fn diagnostic(&self) -> (&'static str, Option<i32>) {
    match self {
      Self::RuntimeDirectory(error) => ("daemon_runtime_directory_failed", error.raw_os_error()),
      Self::AlreadyRunning(_) => ("daemon_already_running", None),
      Self::Bind { source, .. } => ("daemon_bind_failed", source.raw_os_error()),
      Self::ControlSocketPath { source, .. } => {
        ("daemon_control_endpoint_failed", source.raw_os_error())
      }
      Self::Io(error) => ("daemon_io_failed", error.raw_os_error()),
      Self::InvalidAttachmentLivenessTimeout { .. } => ("attachment_timeout_invalid", None),
      Self::EndpointStartupLock { source, .. } => {
        ("daemon_startup_lock_failed", source.raw_os_error())
      }
      Self::Workspace(error) => ("daemon_workspace_failed", error.raw_os_error()),
    }
  }
}

#[derive(Debug, Clone, Copy)]
struct AttachmentLiveness {
  timeout: Duration,
  timeout_ms: u64,
  heartbeat_interval_ms: u64,
}

fn attachment_liveness(timeout: Duration) -> Result<AttachmentLiveness, DaemonError> {
  if !(MIN_ATTACHMENT_LIVENESS_TIMEOUT..=MAX_ATTACHMENT_LIVENESS_TIMEOUT).contains(&timeout) {
    return Err(DaemonError::InvalidAttachmentLivenessTimeout {
      actual: timeout,
      minimum: MIN_ATTACHMENT_LIVENESS_TIMEOUT,
      maximum: MAX_ATTACHMENT_LIVENESS_TIMEOUT,
    });
  }

  let timeout_ms = u64::try_from(timeout.as_millis()).expect("bounded timeout fits in u64");
  Ok(AttachmentLiveness {
    timeout,
    timeout_ms,
    heartbeat_interval_ms: (timeout_ms / 3).max(1),
  })
}

/// Runs the daemon until its final session exits or an interrupt is received.
///
/// # Errors
///
/// Returns an error when the runtime directory or socket cannot be prepared,
/// the endpoint is already served, or the accept loop fails.
pub async fn run(config: DaemonConfig) -> Result<(), DaemonError> {
  run_with_profile(config, Profile::Embedded).await
}

/// Runs the daemon with automatic recovery for the selected local endpoint.
///
/// # Errors
/// Returns an error if the workspace or local endpoints cannot be opened.
pub async fn run_with_workspace(config: DaemonConfig) -> Result<(), DaemonError> {
  run_with_profile(config, Profile::Workspace).await
}

/// Runs without workspace persistence inside a process that handles the
/// private Windows host entry point and can be replaced on hotreload.
///
/// # Errors
/// Returns an error if the endpoints cannot be opened or the server fails.
#[cfg(windows)]
#[doc(hidden)]
pub async fn run_standalone(config: DaemonConfig) -> Result<(), DaemonError> {
  run_with_profile(config, Profile::Standalone).await
}

enum Profile {
  Embedded,
  Workspace,
  #[cfg(windows)]
  Standalone,
}

async fn run_with_profile(config: DaemonConfig, profile: Profile) -> Result<(), DaemonError> {
  let attachment_liveness = attachment_liveness(config.attachment_liveness_timeout)?;
  let (endpoints, sessions) = prepare_daemon(&config).await?;
  #[cfg(windows)]
  if !matches!(profile, Profile::Embedded) {
    sessions.enable_windows_handoff();
  }
  let (connections, restart) = if matches!(profile, Profile::Workspace) {
    let workspace = Workspace::for_endpoint(&config.socket_path).map_err(DaemonError::Workspace)?;
    workspace
      .restore(&sessions)
      .await
      .map_err(DaemonError::Workspace)?;
    (
      Arc::new(ConnectionTracker::default()),
      Arc::new(RestartCoordinator::with_workspace(Some(workspace))),
    )
  } else {
    daemon_runtime()
  };
  serve_with_workspace(
    &config,
    &endpoints,
    &sessions,
    &connections,
    &restart,
    attachment_liveness,
    None,
  )
  .await
}

async fn serve_with_workspace(
  config: &DaemonConfig,
  endpoints: &DaemonEndpoints,
  sessions: &SessionManager,
  connections: &Arc<ConnectionTracker>,
  restart: &Arc<RestartCoordinator>,
  attachment_liveness: AttachmentLiveness,
  restored: Option<(u64, HotreloadOutcome)>,
) -> Result<(), DaemonError> {
  // A new controller has no saved revision yet. Commit the restored
  // workspace once before admitting clients, then resume periodic saves.
  if restored.is_some()
    && let Some(workspace) = &restart.workspace
  {
    if workspace.flush_async(sessions).await.is_ok() {
      workspace.retire_inline_checkpoint();
    } else {
      crate::workspace_runtime::report_unavailable("daemon_workspace_save_failed");
    }
  }
  let serving = serve_prepared(
    config,
    endpoints,
    sessions,
    connections,
    restart,
    attachment_liveness,
    restored,
  );
  let Some(workspace) = &restart.workspace else {
    return serving.await;
  };
  tokio::select! {
    result = serving => {
      let saved = workspace.flush_async(sessions).await.map_err(DaemonError::Workspace);
      result.and(saved)
    }
    () = workspace.maintain(sessions) => unreachable!("workspace maintenance runs until the server shuts down"),
  }
}

async fn shutdown_signal() -> io::Result<()> {
  #[cfg(unix)]
  {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
      result = tokio::signal::ctrl_c() => result,
      _ = terminate.recv() => Ok(()),
    }
  }
  #[cfg(windows)]
  tokio::signal::ctrl_c().await
}

async fn serve_prepared(
  config: &DaemonConfig,
  endpoints: &DaemonEndpoints,
  sessions: &SessionManager,
  connections: &Arc<ConnectionTracker>,
  restart: &Arc<RestartCoordinator>,
  attachment_liveness: AttachmentLiveness,
  restored: Option<(u64, HotreloadOutcome)>,
) -> Result<(), DaemonError> {
  // The last shell can exit during handoff. Keep the restored control endpoint
  // available long enough for the requester to observe the result in that case.
  let mut confirming_hotreload = restored.is_some();
  let (hotreload, mut activations) = hotreload::Control::channel(sessions, restored);
  let initial_idle_timeout = if confirming_hotreload {
    HOTRELOAD_CONFIRMATION_GRACE
  } else {
    config.startup_idle_timeout
  };
  let startup_deadline = sleep_until(Instant::now() + initial_idle_timeout);
  tokio::pin!(startup_deadline);
  let shutdown = shutdown_signal();
  tokio::pin!(shutdown);

  let no_live_work =
    || connections.count() == 0 && !restart.has_active_mutations() && sessions.session_count() == 0;
  loop {
    let draining = restart.is_draining();
    // A control handler queues the job before releasing its connection guard.
    // Read the queue only after checking the connection count.
    if (draining || (sessions.ever_had_session() && !confirming_hotreload))
      && no_live_work()
      && activations.is_empty()
    {
      return Ok(());
    }

    tokio::select! {
      Some(job) = activations.recv() => {
        hotreload::activate(job, &hotreload, config, endpoints, sessions, connections, restart).await;
      }
      accepted = endpoints.listener.accept() => {
        let stream = accepted?.0;
        let sessions = sessions.clone();
        let restart = Arc::clone(restart);
        let data_connection_shutdown = restart.data_connection_shutdown_receiver();
        let connection_guard = connections.open_data();
        tokio::spawn(traffic::COUNTERS.scope(Arc::clone(&connections.traffic), async move {
          let _recorded_result = handle_connection(
            stream,
            sessions,
            restart,
            data_connection_shutdown,
            attachment_liveness,
          )
          .await;
          drop(connection_guard);
        }));
      }
      accepted = endpoints.control_listener.accept() => {
        let stream = accepted?.0;
        let sessions = sessions.clone();
        let restart = Arc::clone(restart);
        let hotreload = hotreload.clone();
        let tracker = Arc::clone(connections);
        let control_connection_shutdown = restart.control_connection_shutdown_receiver();
        let connection_guard = connections.open();
        tokio::spawn(async move {
          let _recorded_result = handle_local_control_connection(
            stream,
            sessions,
            restart,
            control_connection_shutdown,
            hotreload,
            tracker,
          )
          .await;
          drop(connection_guard);
        });
      }
      () = sessions.changed() => {}
      () = connections.changed() => {}
      () = restart.changed() => {}
      () = &mut startup_deadline, if !draining && (confirming_hotreload || !sessions.ever_had_session()) => {
        if no_live_work() && activations.is_empty() {
          return Ok(());
        }
        confirming_hotreload = false;
        startup_deadline.as_mut().reset(Instant::now() + config.startup_idle_timeout);
      }
      result = &mut shutdown => {
        result?;
        return Ok(());
      }
    }
  }
}

#[cfg_attr(
  windows,
  allow(
    clippy::unused_async,
    reason = "Unix endpoint startup probes existing listeners asynchronously"
  )
)]
async fn prepare_daemon(
  config: &DaemonConfig,
) -> Result<(DaemonEndpoints, SessionManager), DaemonError> {
  #[cfg(unix)]
  ctmux_ipc::prepare_runtime_directory(&config.socket_path)
    .map_err(DaemonError::RuntimeDirectory)?;
  let control_socket_path =
    ctmux_ipc::control_socket_path(&config.socket_path).map_err(|source| {
      DaemonError::ControlSocketPath {
        path: config.socket_path.clone(),
        source,
      }
    })?;
  #[cfg(unix)]
  let runtime_directory = config
    .socket_path
    .parent()
    .map(Path::to_path_buf)
    .ok_or_else(|| {
      DaemonError::RuntimeDirectory(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
          "socket path {} has no runtime directory",
          config.socket_path.display()
        ),
      ))
    })?;
  let endpoints = {
    #[cfg(unix)]
    {
      bind_daemon_endpoints(&config.socket_path, &control_socket_path).await?
    }
    #[cfg(windows)]
    {
      bind_daemon_endpoints(&config.socket_path, &control_socket_path)?
    }
  };
  #[cfg(windows)]
  let runtime_directory = config.socket_path.clone();
  let sessions = SessionManager::new(
    runtime_directory,
    config.journal_capacity_bytes,
    config.checkpoint_interval_bytes,
  );
  Ok((endpoints, sessions))
}

fn daemon_runtime() -> (Arc<ConnectionTracker>, Arc<RestartCoordinator>) {
  (
    Arc::new(ConnectionTracker::default()),
    Arc::new(RestartCoordinator::new()),
  )
}

struct DaemonEndpoints {
  listener: Listener,
  control_listener: Listener,
  #[cfg(unix)]
  data_socket_guard: SocketGuard,
  #[cfg(unix)]
  control_socket_guard: SocketGuard,
}

/// Binds both paired daemon endpoints under one startup lock.
///
/// Keeping the lock until both listeners are live prevents a concurrent
/// launcher from observing only the data endpoint and treating the daemon as
/// a legacy instance without local-control support.
#[cfg(unix)]
async fn bind_daemon_endpoints(
  data_socket_path: &Path,
  control_socket_path: &Path,
) -> Result<DaemonEndpoints, DaemonError> {
  let endpoint_startup_lock = EndpointStartupLock::acquire(data_socket_path).map_err(|source| {
    DaemonError::EndpointStartupLock {
      path: endpoint_startup_lock_path(data_socket_path),
      source,
    }
  })?;
  let control_listener = bind_listener(control_socket_path).await?;
  let control_socket_guard = SocketGuard::new(control_socket_path.to_path_buf())?;
  // Publish the primary data endpoint last. `connect_or_start_daemon` waits
  // for this listener, so a successful data connection also proves that the
  // paired local-control endpoint is already bound.
  let listener = bind_listener(data_socket_path).await?;
  let data_socket_guard = SocketGuard::new(data_socket_path.to_path_buf())?;
  drop(endpoint_startup_lock);

  Ok(DaemonEndpoints {
    listener,
    control_listener,
    data_socket_guard,
    control_socket_guard,
  })
}

#[cfg(unix)]
async fn bind_listener(path: &Path) -> Result<Listener, DaemonError> {
  let listener = match Listener::bind(path) {
    Ok(listener) => listener,
    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
      if Stream::connect(path).await.is_ok() {
        return Err(DaemonError::AlreadyRunning(path.to_path_buf()));
      }
      std::fs::remove_file(path).map_err(|source| DaemonError::Bind {
        path: path.to_path_buf(),
        source,
      })?;
      Listener::bind(path).map_err(|source| DaemonError::Bind {
        path: path.to_path_buf(),
        source,
      })?
    }
    Err(source) => Err(DaemonError::Bind {
      path: path.to_path_buf(),
      source,
    })?,
  };
  secure_socket_endpoint(path).map_err(|source| DaemonError::Bind {
    path: path.to_path_buf(),
    source,
  })?;
  Ok(listener)
}

#[cfg(unix)]
fn secure_socket_endpoint(path: &Path) -> io::Result<()> {
  use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

  let metadata = std::fs::symlink_metadata(path)?;
  if metadata.file_type().is_symlink() || !metadata.file_type().is_socket() {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      format!("local endpoint {} is not a Unix socket", path.display()),
    ));
  }
  let expected_uid = rustix::process::getuid().as_raw();
  if metadata.uid() != expected_uid {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      format!("local endpoint {} is owned by another user", path.display()),
    ));
  }

  std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
  let permissions = std::fs::metadata(path)?.permissions().mode();
  if permissions & 0o077 != 0 {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      format!(
        "local endpoint {} is accessible by other users",
        path.display()
      ),
    ));
  }
  Ok(())
}

async fn handle_local_control_connection(
  stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  mut control_connection_shutdown: watch::Receiver<bool>,
  hotreload: hotreload::Control,
  connections: Arc<ConnectionTracker>,
) -> Result<(), ConnectionError> {
  if *control_connection_shutdown.borrow() {
    return Ok(());
  }

  let operation = ctl_core::observability::Operation::diagnostic_at(
    "eb1f5e28-2b1b-442e-8b6a-121e5d4d46b8",
    ctl_core::observability::Event::ControlTransport,
    ctl_core::observability::Level::Trace,
    ctl_core::observability::Context::default(),
  );
  let result = tokio::select! {
    biased;
    _changed = control_connection_shutdown.changed() => Ok(()),
    result = handle_active_local_control_connection(stream, sessions, restart, hotreload, connections) => result,
  };
  operation.finish_at(
    if result.is_ok() {
      ctl_core::observability::Outcome::Succeeded
    } else {
      ctl_core::observability::Outcome::Failed
    },
    if result.is_ok() {
      ctl_core::observability::Level::Trace
    } else {
      ctl_core::observability::Level::Warn
    },
    result.as_ref().err().map(ConnectionError::diagnostic_code),
    None,
  );
  result
}

async fn accept_local_control_handshake(
  stream: &mut Stream,
) -> Result<Option<ctl_core::protocol::ProtocolVersion>, ConnectionError> {
  let Some(handshake) = read_local_control_request(stream, LOCAL_CONTROL_HANDSHAKE_TIMEOUT).await?
  else {
    return Ok(None);
  };
  let LocalControlClientMessage::Handshake { protocol } = handshake else {
    send_local_control_error(
      stream,
      LocalControlErrorCode::InvalidRequest,
      "the first local-control message must be a handshake",
    )
    .await?;
    return Ok(None);
  };
  let Some(protocol_version) = protocol.negotiate(LOCAL_CONTROL_SUPPORTED_PROTOCOL_VERSIONS) else {
    send_local_control_error(
      stream,
      LocalControlErrorCode::ProtocolVersionMismatch,
      &format!(
        "local-control client offered {:?}; this daemon supports {LOCAL_CONTROL_SUPPORTED_PROTOCOL_VERSIONS:?}",
        protocol.supported_versions,
      ),
    )
    .await?;
    return Ok(None);
  };

  write_local_control_frame(
    stream,
    &LocalControlServerMessage::HandshakeAccepted {
      protocol_version,
      protocols: vec![
        ctmux_proto::protocol_info(),
        ctmux_ipc::local_control_protocol_info(),
      ],
      restart_supported: true,
      build: Some(ctl_core::component::build_info()),
      data_protocol_version: Some(PROTOCOL_VERSION),
      managed_sessions_supported: true,
    },
  )
  .await?;

  Ok(Some(protocol_version))
}

async fn handle_active_local_control_connection(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  hotreload: hotreload::Control,
  connections: Arc<ConnectionTracker>,
) -> Result<(), ConnectionError> {
  let Some(protocol_version) = accept_local_control_handshake(&mut stream).await? else {
    return Ok(());
  };
  let Some(request) =
    read_local_control_request(&mut stream, LOCAL_CONTROL_ARMED_REQUEST_TIMEOUT).await?
  else {
    return Ok(());
  };
  match request {
    request @ (LocalControlClientMessage::InspectHotreload
    | LocalControlClientMessage::ActivateHotreload { .. }) => {
      handle_hotreload_request(stream, protocol_version, request, &hotreload).await?;
    }
    LocalControlClientMessage::ManageSession {
      expected_instance,
      task_id,
      run_id,
      operation,
    } => {
      handle_managed_session_request(
        &mut stream,
        sessions,
        &restart,
        expected_instance,
        task_id,
        run_id,
        operation,
      )
      .await?;
    }
    LocalControlClientMessage::RestartDaemon => {
      handle_cooperative_restart_request(&mut stream, &sessions, &restart, &connections).await?;
    }
    LocalControlClientMessage::GetFrameStatistics => {
      if protocol_version >= LOCAL_CONTROL_CONTRACT_V1_1_4 {
        write_local_control_frame(
          &mut stream,
          &LocalControlServerMessage::FrameStatistics {
            statistics: connections.traffic.snapshot(),
          },
        )
        .await?;
      } else {
        send_local_control_error(
          &mut stream,
          LocalControlErrorCode::InvalidRequest,
          "ctmuxd frame statistics require local-control contract 1.1.4",
        )
        .await?;
      }
    }
    LocalControlClientMessage::RestartForRecovery {
      expected_pid,
      expected_instance,
      expected_generation,
      expected_reload_id,
      expected_data_directory,
      expected_default_workspace,
    } => {
      let matching_workspace = restart.workspace.as_ref().is_some_and(|workspace| {
        workspace.matches_profile(&expected_data_directory, expected_default_workspace)
      });
      if protocol_version >= LOCAL_CONTROL_CONTRACT_V1_1_3
        && matching_workspace
        && hotreload.permits_recovery(
          expected_pid,
          &expected_instance,
          expected_generation,
          &expected_reload_id,
        )
      {
        handle_cooperative_restart_request(&mut stream, &sessions, &restart, &connections).await?;
      } else {
        send_local_control_error(
          &mut stream,
          LocalControlErrorCode::InvalidRequest,
          "the ctmuxd owner, failed reload, or workspace profile no longer matches",
        )
        .await?;
      }
    }
    LocalControlClientMessage::Handshake { .. } => {
      send_local_control_error(
        &mut stream,
        LocalControlErrorCode::InvalidRequest,
        "expected a local-control operation after handshake",
      )
      .await?;
    }
  }
  Ok(())
}

async fn handle_hotreload_request(
  mut stream: Stream,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  request: LocalControlClientMessage,
  hotreload: &hotreload::Control,
) -> Result<(), ConnectionError> {
  if protocol_version < LOCAL_CONTROL_CONTRACT_V1_1_2 {
    send_local_control_error(
      &mut stream,
      LocalControlErrorCode::InvalidRequest,
      "ctmuxd hotreload requires local-control contract 1.1.2",
    )
    .await?;
    return Ok(());
  }
  let mut status = hotreload.status();
  #[cfg(windows)]
  if protocol_version < ctmux_ipc::LOCAL_CONTROL_CONTRACT_V1_2_5 {
    // Older controllers require a same-PID exec and cannot verify a successor.
    status.supported = false;
    status.last_outcome = None;
    status.recovery_allowed = false;
  }
  if let LocalControlClientMessage::ActivateHotreload { request } = request {
    if !status.supported {
      send_local_control_error(
        &mut stream,
        LocalControlErrorCode::InvalidRequest,
        "ctmuxd hotreload is unsupported on this platform",
      )
      .await?;
    } else if let Err(error) = hotreload.jobs.try_send(hotreload::Job { request, stream }) {
      let mut stream = error.into_inner().stream;
      send_local_control_error(
        &mut stream,
        LocalControlErrorCode::RestartInProgress,
        "ctmuxd is already preparing a hotreload",
      )
      .await?;
    }
  } else {
    status.recovery_allowed &= protocol_version >= LOCAL_CONTROL_CONTRACT_V1_1_3;
    write_local_control_frame(
      &mut stream,
      &LocalControlServerMessage::HotreloadStatus { status },
    )
    .await?;
  }
  Ok(())
}

async fn handle_managed_session_request(
  stream: &mut Stream,
  sessions: SessionManager,
  restart: &RestartCoordinator,
  expected_instance: Option<String>,
  task_id: String,
  run_id: String,
  operation: ctmux_ipc::ManagedOperation,
) -> Result<(), ConnectionError> {
  let kind = if matches!(operation, ctmux_ipc::ManagedOperation::Start { .. }) {
    MutationKind::SessionCreation
  } else {
    MutationKind::Other
  };
  let result = restart
    .run_blocking_while_accepting(kind, move || {
      sessions.manage(expected_instance.as_deref(), &task_id, &run_id, operation)
    })
    .await?;
  match result {
    Some(Ok(response)) => write_local_control_frame(stream, &response).await?,
    Some(Err(message)) => {
      send_local_control_error(stream, LocalControlErrorCode::InvalidRequest, &message).await?;
    }
    None => {
      send_local_control_error(
        stream,
        LocalControlErrorCode::RestartInProgress,
        DAEMON_DRAINING_MESSAGE,
      )
      .await?;
    }
  }
  Ok(())
}

async fn handle_cooperative_restart_request(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  connections: &ConnectionTracker,
) -> Result<(), ConnectionError> {
  match restart
    .begin_cooperative_restart(sessions, connections)
    .await
  {
    Ok(terminated_sessions) => {
      let acknowledgement = write_local_control_frame(
        stream,
        &LocalControlServerMessage::RestartAccepted {
          terminated_sessions,
        },
      )
      .await;

      // Cancel other transports only after attempting the acknowledgement,
      // even if the requester disconnects before receiving it.
      restart.cancel_other_connections();
      acknowledgement?;
    }
    Err(RestartCoordinatorError::AlreadyDraining) => {
      send_local_control_error(
        stream,
        LocalControlErrorCode::RestartInProgress,
        "ctmuxd is already draining for a cooperative restart",
      )
      .await?;
    }
    Err(
      error @ (RestartCoordinatorError::Workspace(_) | RestartCoordinatorError::DataDrainTimeout),
    ) => {
      send_local_control_error(
        stream,
        LocalControlErrorCode::InvalidRequest,
        &error.to_string(),
      )
      .await?;
    }
    Err(error) => {
      send_local_control_error(stream, LocalControlErrorCode::Internal, &error.to_string()).await?;
    }
  }
  Ok(())
}

async fn read_local_control_request(
  stream: &mut Stream,
  request_timeout: Duration,
) -> Result<Option<LocalControlClientMessage>, ConnectionError> {
  timeout_at(
    Instant::now() + request_timeout,
    read_local_control_frame(stream),
  )
  .await
  .map_err(|_| ConnectionError::LocalControlTimeout)?
  .map_err(ConnectionError::LocalControl)
}

async fn send_local_control_error(
  stream: &mut Stream,
  code: LocalControlErrorCode,
  message: &str,
) -> Result<(), ConnectionError> {
  write_local_control_frame(
    stream,
    &LocalControlServerMessage::Error {
      code,
      message: message.into(),
    },
  )
  .await
  .map_err(ConnectionError::LocalControl)
}

async fn handle_connection(
  stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  mut data_connection_shutdown: watch::Receiver<bool>,
  attachment_liveness: AttachmentLiveness,
) -> Result<(), ConnectionError> {
  if *data_connection_shutdown.borrow() {
    return Ok(());
  }

  // A cooperative restart treats transport connections as disposable. Keep
  // the cancellation at the outermost level so it can interrupt not only
  // attachment liveness reads, but also a stalled raw handshake or a
  // backpressured response write.
  let operation = ctl_core::observability::Operation::diagnostic_at(
    "5d106397-abcc-4dde-9b69-98bc63ac752e",
    ctl_core::observability::Event::SessionTransport,
    ctl_core::observability::Level::Trace,
    ctl_core::observability::Context::default(),
  );
  let result = tokio::select! {
    biased;
    _changed = data_connection_shutdown.changed() => Ok(()),
    result = handle_active_connection(stream, sessions, restart, attachment_liveness) => result,
  };
  operation.finish_at(
    if result.is_ok() {
      ctl_core::observability::Outcome::Succeeded
    } else {
      ctl_core::observability::Outcome::Failed
    },
    if result.is_ok() {
      ctl_core::observability::Level::Trace
    } else {
      ctl_core::observability::Level::Warn
    },
    result.as_ref().err().map(ConnectionError::diagnostic_code),
    None,
  );
  result
}

async fn handle_active_connection(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  attachment_liveness: AttachmentLiveness,
) -> Result<(), ConnectionError> {
  let Some((handshake, bytes)) = read_sized_frame::<_, ClientMessage>(&mut stream).await? else {
    return Ok(());
  };
  traffic::record_received(&handshake, bytes);

  let ClientMessage::Handshake {
    protocol,
    client_name,
    client_version,
  } = handshake
  else {
    send_error(
      &mut stream,
      ErrorCode::InvalidRequest,
      "the first message must be a handshake",
    )
    .await?;
    return Ok(());
  };

  let Some(protocol_version) = protocol.negotiate(SUPPORTED_PROTOCOL_VERSIONS) else {
    send_error(
      &mut stream,
      ErrorCode::ProtocolVersionMismatch,
      &format!(
        "client offered protocol contracts {:?}; this daemon supports {SUPPORTED_PROTOCOL_VERSIONS:?}",
        protocol.supported_versions,
      ),
    )
    .await?;
    return Ok(());
  };

  write_data_frame(
    &mut stream,
    &ServerMessage::HandshakeAccepted {
      protocol_version,
      protocols: vec![
        ctmux_proto::protocol_info(),
        ctmux_ipc::local_control_protocol_info(),
      ],
      server_version: SERVER_VERSION.into(),
      build: Some(ctl_core::component::build_info()),
      heartbeat_interval_ms: attachment_liveness.heartbeat_interval_ms,
      attachment_liveness_timeout_ms: attachment_liveness.timeout_ms,
    },
  )
  .await?;

  handle_request(
    stream,
    sessions,
    restart,
    attachment_liveness.timeout,
    protocol_version,
    crate::session::presence::AttachmentPeer::legacy(&client_name, &client_version),
  )
  .await
}

struct ValidatedOpening {
  request: ClientMessage,
  peer: crate::session::presence::AttachmentPeer,
  history_rows: Option<u64>,
}

async fn read_opening_request(
  stream: &mut Stream,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  legacy_peer: crate::session::presence::AttachmentPeer,
) -> Result<Option<ValidatedOpening>, ConnectionError> {
  let Some((opening, bytes)) = read_sized_frame::<_, ctmux_proto::OpeningRequest>(stream).await?
  else {
    return Ok(None);
  };
  let request = opening.request;
  traffic::record_received(&request, bytes);
  let is_attachment = matches!(
    request,
    ClientMessage::AttachSession { .. } | ClientMessage::ResumeAttachment { .. }
  );
  if opening.history_rows.is_some_and(|rows| {
    !is_attachment || !ctmux_proto::valid_history_window(protocol_version, rows)
  }) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "invalid or unsupported attachment history window",
    )
    .await?;
    return Ok(None);
  }
  let peer = if let Some(identity) = opening.client_identity {
    if !ctmux_proto::supports_client_presence(protocol_version)
      || !is_attachment
      || !identity.validate()
    {
      send_error(
        stream,
        ErrorCode::InvalidRequest,
        "invalid or unsupported attachment client identity",
      )
      .await?;
      return Ok(None);
    }
    crate::session::presence::AttachmentPeer::Process(identity)
  } else {
    legacy_peer
  };

  Ok(Some(ValidatedOpening {
    request,
    peer,
    history_rows: opening.history_rows,
  }))
}

async fn handle_request(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  attachment_liveness_timeout: Duration,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  legacy_peer: crate::session::presence::AttachmentPeer,
) -> Result<(), ConnectionError> {
  let Some(ValidatedOpening {
    request,
    peer,
    history_rows,
  }) = read_opening_request(&mut stream, protocol_version, legacy_peer).await?
  else {
    return Ok(());
  };
  match request {
    ClientMessage::CreateSession {
      name,
      command,
      working_directory,
      terminal_size,
    } => {
      handle_create_session_request(
        &mut stream,
        sessions,
        restart,
        CreateSessionParameters {
          name,
          command,
          working_directory,
          terminal_size,
        },
      )
      .await?;
    }
    ClientMessage::AttachSession {
      session,
      resume_from,
      terminal_size,
      request_input_lease,
      request_layout_lease,
      request_command_line,
      request_running_command,
      presentation_window_bytes,
    } => {
      let request = AttachParameters {
        history_rows,
        protocol_version,
        peer,
        resume_from,
        client_terminal_size: terminal_size,
        request_input_lease,
        request_layout_lease,
        request_command_line,
        request_running_command,
        presentation_window_bytes,
        attachment_liveness_timeout,
      };
      return handle_new_attachment_request(stream, sessions, restart, session, request).await;
    }
    ClientMessage::ResumeAttachment {
      session,
      attachment_token,
      resume_from,
      terminal_size,
      request_command_line,
      request_running_command,
      presentation_window_bytes,
    } => {
      let request = AttachParameters {
        history_rows,
        protocol_version,
        peer,
        resume_from,
        client_terminal_size: terminal_size,
        request_input_lease: false,
        request_layout_lease: false,
        request_command_line,
        request_running_command,
        presentation_window_bytes,
        attachment_liveness_timeout,
      };
      return handle_resume_attachment_request(
        stream,
        sessions,
        restart,
        session,
        attachment_token,
        request,
      )
      .await;
    }
    ClientMessage::KillSession { session } => {
      handle_kill_session_request(&mut stream, &sessions, &restart, &session).await?;
    }
    request => {
      return handle_session_request(stream, sessions, restart, request, protocol_version).await;
    }
  }

  Ok(())
}

async fn handle_session_request(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  request: ClientMessage,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  match request {
    ClientMessage::ArchiveSession { session } => {
      tokio::time::timeout(
        Duration::from_secs(30),
        send_session_archive(&mut stream, &sessions, &restart, &session, protocol_version),
      )
      .await
      .map_err(io::Error::from)??;
    }
    ClientMessage::ListSessionClients => {
      if ctmux_proto::supports_client_presence(protocol_version) {
        write_data_frame(
          &mut stream,
          &ServerMessage::SessionClients {
            sessions: sessions.list_with_clients(),
          },
        )
        .await?;
      } else {
        send_error(
          &mut stream,
          ErrorCode::InvalidRequest,
          "client presence requires contract 1.3.23",
        )
        .await?;
      }
    }
    ClientMessage::ListSessions => {
      write_data_frame(
        &mut stream,
        &ServerMessage::SessionList {
          sessions: sessions.list(),
        },
      )
      .await?;
    }
    ClientMessage::RenameSession { session, name } => {
      handle_rename_session_request(
        &mut stream,
        &sessions,
        &restart,
        &session,
        name,
        protocol_version,
      )
      .await?;
    }
    ClientMessage::SubscribeEvents { scope, topics } => {
      return events::serve(stream, &sessions, protocol_version, scope, topics).await;
    }
    ClientMessage::SendPane {
      terminal_id,
      data,
      if_idle,
    } => {
      handle_pane_send(
        &mut stream,
        sessions,
        &restart,
        terminal_id,
        data,
        if_idle,
        protocol_version,
      )
      .await?;
    }
    ClientMessage::CapturePane {
      session,
      lines,
      join_wrapped,
    } => {
      handle_capture_pane(
        &mut stream,
        sessions,
        session,
        lines,
        join_wrapped,
        protocol_version,
      )
      .await?;
    }
    ClientMessage::GetShellState { session } => {
      handle_shell_state_request(&mut stream, &sessions, session, protocol_version).await?;
    }
    request => {
      return handle_view_request(stream, sessions, restart, request, protocol_version).await;
    }
  }
  Ok(())
}

async fn send_session_archive(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  session: &str,
  version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_session_archive(version) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "session archive requires contract 1.4.25",
    )
    .await?;
    return Ok(());
  }
  let Some(workspace) = &restart.workspace else {
    write_data_frame(stream, &ServerMessage::ArchiveUnavailable).await?;
    return Ok(());
  };
  let id = match sessions.view(session) {
    Ok(view) => view.session_id,
    Err(error) => {
      send_error(
        stream,
        session_manager_error_code(&error),
        &error.to_string(),
      )
      .await?;
      return Ok(());
    }
  };
  let data = match workspace
    .archive(sessions, id, ctmux_proto::supports_pane_lifecycle(version))
    .await
  {
    Ok(data) if data.len() <= MAX_ARCHIVE_TRANSFER_BYTES => data,
    Ok(_) => {
      send_error(
        stream,
        ErrorCode::Internal,
        "session archive exceeds its size limit",
      )
      .await?;
      return Ok(());
    }
    Err(error) if error.kind() == io::ErrorKind::NotFound => {
      send_error(
        stream,
        ErrorCode::SessionNotFound,
        "session ended before archiving",
      )
      .await?;
      return Ok(());
    }
    Err(_) => {
      send_error(
        stream,
        ErrorCode::Internal,
        "session history could not be archived",
      )
      .await?;
      return Ok(());
    }
  };
  write_data_frame(
    stream,
    &ServerMessage::ArchiveReady {
      compressed_bytes: data.len() as u64,
    },
  )
  .await?;
  for chunk in data.chunks(ARCHIVE_CHUNK_BYTES) {
    write_negotiated_frame(
      stream,
      &ServerMessage::ArchiveChunk {
        data: chunk.to_vec(),
      },
      version,
      HistoryCompression::None,
    )
    .await?;
  }
  Ok(())
}

async fn handle_rename_session_request(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  session: &str,
  name: String,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_session_rename(protocol_version) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "session rename requires contract 1.1.20",
    )
    .await?;
    return Ok(());
  }
  match restart.run_while_accepting(|| sessions.rename(session, name)) {
    Some(Ok(session)) => {
      write_data_frame(stream, &ServerMessage::SessionRenamed { session }).await?;
    }
    Some(Err(error)) => send_session_manager_error(stream, &error).await?,
    None => send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?,
  }
  Ok(())
}

async fn handle_pane_send(
  stream: &mut Stream,
  sessions: SessionManager,
  restart: &RestartCoordinator,
  terminal_id: String,
  data: ctmux_proto::PaneInput,
  if_idle: bool,
  version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_pane_send(version) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "pane input requires contract 1.5.34",
    )
    .await?;
  } else if !data.is_valid() {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      &format!(
        "pane input must contain 1 to {} UTF-8 bytes",
        ctmux_proto::MAX_PANE_INPUT_BYTES
      ),
    )
    .await?;
  } else {
    match restart
      .run_blocking_while_accepting(MutationKind::Other, move || {
        sessions.send_pane(&terminal_id, data.0.as_bytes(), if_idle)?;
        Ok(ctmux_proto::PaneSent {
          terminal_id,
          bytes_written: data.0.len(),
        })
      })
      .await?
    {
      Some(Ok(receipt)) => write_data_frame(stream, &ServerMessage::PaneSent { receipt }).await?,
      Some(Err(error)) => send_session_manager_error(stream, &error).await?,
      None => send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?,
    }
  }
  Ok(())
}

async fn handle_capture_pane(
  stream: &mut Stream,
  sessions: SessionManager,
  session: String,
  lines: Option<u16>,
  join_wrapped: bool,
  version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_pane_capture(version) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "pane capture requires contract 1.5.33",
    )
    .await?;
  } else if lines.is_some_and(|n| !(1..=ctmux_proto::MAX_CAPTURE_LINES).contains(&n)) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "capture lines must be between 1 and 10000",
    )
    .await?;
  } else {
    let result = tokio::task::spawn_blocking(move || {
      sessions
        .resolve(&session)
        .map(|terminal| terminal.capture_pane(lines, join_wrapped))
    })
    .await?;
    match result {
      Ok(capture) => tokio::time::timeout(
        Duration::from_secs(30),
        write_data_frame(stream, &ServerMessage::PaneCaptured { capture }),
      )
      .await
      .map_err(io::Error::from)??,
      Err(error) => send_session_manager_error(stream, &error).await?,
    }
  }
  Ok(())
}

async fn handle_pane_edit(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  edit: ctmux_proto::PaneEdit,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_pane_lifecycle(protocol_version) {
    send_error(
      stream,
      ErrorCode::InvalidRequest,
      "pane edits require contract 1.5.32",
    )
    .await?;
    return Ok(());
  }
  let manager = sessions.clone();
  let workspace = restart.workspace.clone();
  match restart
    .run_blocking_while_accepting(MutationKind::Other, move || {
      manager.edit_pane_and_save(edit, || {
        workspace.map_or(Ok(()), |store| store.flush(&manager))
      })
    })
    .await?
  {
    Some(Ok(receipt)) => {
      write_data_frame(stream, &ServerMessage::PaneEdited { receipt }).await?;
    }
    Some(Err(PaneMoveError::Control(error))) => send_control_error(stream, &error).await?,
    Some(Err(PaneMoveError::Manager(error))) => send_session_manager_error(stream, &error).await?,
    None => send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?,
  }

  Ok(())
}

async fn handle_view_request(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  request: ClientMessage,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  match request {
    ClientMessage::GetView { session } => {
      write_view_result(&mut stream, sessions.view(&session), protocol_version).await?;
    }
    ClientMessage::UpdateView {
      session,
      expected_revision,
      layout,
    } => {
      if !ctmux_proto::supports_pane_resize(protocol_version) && layout.has_weights() {
        send_error(
          &mut stream,
          ErrorCode::InvalidRequest,
          "split weights require contract 1.1.16",
        )
        .await?;
        return Ok(());
      }
      let result = restart
        .run_blocking_while_accepting(MutationKind::Other, move || {
          sessions.update_view(&session, expected_revision, layout)
        })
        .await?
        .unwrap_or_else(|| Err(draining_view_error()));
      write_view_result(&mut stream, result, protocol_version).await?;
    }
    ClientMessage::EditPane { edit } => {
      handle_pane_edit(&mut stream, &sessions, &restart, *edit, protocol_version).await?;
    }
    ClientMessage::PromoteTerminal { terminal_id, name } => {
      let result = restart
        .run_blocking_while_accepting(MutationKind::Other, move || {
          sessions.promote_terminal(&terminal_id, name)
        })
        .await?
        .unwrap_or_else(|| Err(draining_view_error()));
      write_view_result(&mut stream, result, protocol_version).await?;
    }
    ClientMessage::MergeSessions {
      source,
      destination,
    } => {
      let result = restart
        .run_blocking_while_accepting(MutationKind::Other, move || {
          sessions.merge_sessions(&source, &destination)
        })
        .await?
        .unwrap_or_else(|| Err(draining_view_error()));
      write_view_result(&mut stream, result, protocol_version).await?;
    }
    ClientMessage::SplitTerminal {
      terminal_id,
      axis,
      command,
      working_directory,
      terminal_size,
    } => {
      let result = restart
        .run_blocking_while_accepting(MutationKind::SessionCreation, move || {
          let terminal = sessions.split_terminal(
            terminal_id,
            axis,
            command,
            working_directory,
            terminal_size,
          )?;
          sessions.view(&terminal.info().session_id)
        })
        .await?
        .unwrap_or_else(|| Err(draining_view_error()));
      write_view_result(&mut stream, result, protocol_version).await?;
    }
    ClientMessage::KillTerminal { terminal_id } => {
      handle_kill_terminal_request(&mut stream, &sessions, &restart, &terminal_id).await?;
    }
    _ => {
      send_error(
        &mut stream,
        ErrorCode::InvalidRequest,
        "this message is valid only after attaching to a session",
      )
      .await?;
    }
  }
  Ok(())
}

async fn write_view_result(
  stream: &mut Stream,
  result: Result<ctmux_proto::ViewInfo, SessionManagerError>,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), CodecError> {
  match result {
    Ok(view) => {
      let view = view_for_contract(view, protocol_version);
      write_data_frame(stream, &ServerMessage::ViewSnapshot { view }).await
    }
    Err(error) => send_session_manager_error(stream, &error).await,
  }
}

fn view_for_contract(
  mut view: ctmux_proto::ViewInfo,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> ctmux_proto::ViewInfo {
  if !ctmux_proto::supports_pane_lifecycle(protocol_version)
    && let ctmux_proto::ViewLayout::Layers { tiled, .. } = &view.layout
  {
    // Older clients know only a nonempty split tree. Show the grid, or
    // one full-size member if the session has no grid.
    view.layout = tiled
      .as_deref()
      .cloned()
      .unwrap_or_else(|| ctmux_proto::ViewLayout::Terminal {
        terminal_id: view
          .zoomed_terminal_id
          .clone()
          .unwrap_or_else(|| view.terminals[0].terminal_id.clone()),
      });
    view
      .terminals
      .retain(|terminal| view.layout.contains_terminal(&terminal.terminal_id));
    view.panes = view
      .layout
      .pane_geometry(&view.canvas_size)
      .unwrap_or_default();
    view.zoomed_terminal_id = view
      .zoomed_terminal_id
      .filter(|id| view.layout.contains_terminal(id));
  }
  if !ctmux_proto::supports_view_zoom(protocol_version) {
    view.zoomed_terminal_id = None;
  }
  if !ctmux_proto::supports_pane_resize(protocol_version) {
    view.layout.clear_weights();
  }
  view
}

async fn handle_kill_session_request(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  session: &str,
) -> Result<(), ConnectionError> {
  match restart.run_while_accepting(|| {
    sessions
      .begin_termination(session)
      .map(|terminals| terminals.iter().try_for_each(|terminal| terminal.kill()))
  }) {
    Some(Ok(Ok(()))) => {
      if flush_workspace_change(stream, sessions, restart).await? {
        write_data_frame(stream, &ServerMessage::Success).await?;
      }
    }
    Some(Ok(Err(error))) => send_control_error(stream, &error).await?,
    Some(Err(error)) => send_session_manager_error(stream, &error).await?,
    None => send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?,
  }
  Ok(())
}

async fn handle_kill_terminal_request(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
  terminal_id: &str,
) -> Result<(), ConnectionError> {
  match restart.run_while_accepting(|| {
    let terminal = sessions.resolve_for_kill(terminal_id)?;
    if terminal.info().terminal_id != terminal_id {
      return Ok(None);
    }
    let result = terminal.kill();
    if result.is_ok() {
      terminal.exclude_from_workspace();
    }
    Ok(Some(result))
  }) {
    Some(Ok(Some(Ok(())))) => {
      if flush_workspace_change(stream, sessions, restart).await? {
        write_data_frame(stream, &ServerMessage::Success).await?;
      }
    }
    Some(Ok(Some(Err(error)))) => send_control_error(stream, &error).await?,
    Some(Ok(None)) => {
      send_error(stream, ErrorCode::InvalidRequest, "expected a terminal ID").await?;
    }
    Some(Err(error)) => send_session_manager_error(stream, &error).await?,
    None => send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?,
  }
  Ok(())
}

async fn flush_workspace_change(
  stream: &mut Stream,
  sessions: &SessionManager,
  restart: &RestartCoordinator,
) -> Result<bool, CodecError> {
  if let Some(workspace) = &restart.workspace
    && let Err(error) = workspace.flush_async(sessions).await
  {
    send_error(
      stream,
      ErrorCode::Internal,
      &format!("terminal workspace could not be saved: {error}"),
    )
    .await?;
    return Ok(false);
  }
  Ok(true)
}

fn draining_view_error() -> SessionManagerError {
  SessionManagerError::InvalidView(DAEMON_DRAINING_MESSAGE.into())
}

async fn handle_new_attachment_request(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  session: String,
  mut request: AttachParameters,
) -> Result<(), ConnectionError> {
  if reject_invalid_presentation_window(&mut stream, &request).await? {
    return Ok(());
  }
  let deadline = initial_attachment_delivery_deadline();
  let Some(permit) = restart.admit_attached(deadline).await else {
    send_error(
      &mut stream,
      ErrorCode::InvalidRequest,
      DAEMON_DRAINING_MESSAGE,
    )
    .await?;
    return Ok(());
  };
  let prepared = sessions.resolve(&session).map(|terminal| {
    if terminal.requires_fresh_workspace_attach() {
      request.resume_from = None;
    }
    prepare_attachment(terminal, &request).map(|attachment| (attachment, permit))
  });
  match prepared {
    Ok(Ok((attachment, permit))) => {
      handle_attach(stream, attachment, request, restart, permit, deadline).await
    }
    Ok(Err(exit_code)) => {
      send_error(
        &mut stream,
        ErrorCode::SessionNotFound,
        &format!("session '{session}' has already ended (exit code {exit_code:?})"),
      )
      .await?;
      Ok(())
    }
    Err(error) => {
      send_session_manager_error(&mut stream, &error).await?;
      Ok(())
    }
  }
}

async fn handle_resume_attachment_request(
  mut stream: Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  session: String,
  attachment_token: String,
  request: AttachParameters,
) -> Result<(), ConnectionError> {
  if reject_invalid_presentation_window(&mut stream, &request).await? {
    return Ok(());
  }
  let deadline = initial_attachment_delivery_deadline();
  let Some(permit) = restart.admit_attached(deadline).await else {
    send_error(
      &mut stream,
      ErrorCode::InvalidRequest,
      DAEMON_DRAINING_MESSAGE,
    )
    .await?;
    return Ok(());
  };
  let prepared = sessions.resolve(&session).map(|terminal| {
    prepare_resumed_attachment(terminal, &attachment_token, &request.peer)
      .map(|attachment| (attachment, permit))
  });
  match prepared {
    Ok(Ok((attachment, permit))) => {
      handle_attach(stream, attachment, request, restart, permit, deadline).await
    }
    Ok(Err(ResumePreparationError::SessionEnded(exit_code))) => {
      send_error(
        &mut stream,
        ErrorCode::SessionNotFound,
        &format!("session '{session}' has already ended (exit code {exit_code:?})"),
      )
      .await?;
      Ok(())
    }
    Ok(Err(ResumePreparationError::Rejected)) => {
      send_error(
        &mut stream,
        ErrorCode::AttachmentResumeRejected,
        "the attachment reconnect token is invalid or expired",
      )
      .await?;
      Ok(())
    }
    Err(error) => {
      send_session_manager_error(&mut stream, &error).await?;
      Ok(())
    }
  }
}

struct CreateSessionParameters {
  name: Option<String>,
  command: Option<ctmux_proto::CommandSpec>,
  working_directory: Option<String>,
  terminal_size: ctmux_proto::TerminalSize,
}

async fn handle_create_session_request(
  stream: &mut Stream,
  sessions: SessionManager,
  restart: Arc<RestartCoordinator>,
  request: CreateSessionParameters,
) -> Result<(), ConnectionError> {
  let CreateSessionParameters {
    name,
    command,
    working_directory,
    terminal_size,
  } = request;
  let session_manager = sessions.clone();
  match restart
    .run_blocking_while_accepting(MutationKind::SessionCreation, move || {
      sessions.create(name, command, working_directory, terminal_size)
    })
    .await?
  {
    Some(Ok(session)) => {
      if !flush_workspace_change(stream, &session_manager, &restart).await? {
        return Ok(());
      }
      write_data_frame(
        stream,
        &ServerMessage::SessionCreated {
          session: session.info(),
        },
      )
      .await?;
    }
    Some(Err(error)) => send_session_manager_error(stream, &error).await?,
    None => {
      send_error(stream, ErrorCode::InvalidRequest, DAEMON_DRAINING_MESSAGE).await?;
    }
  }
  Ok(())
}

fn shell_state_for_contract(
  mut state: ShellState,
  version: ctl_core::protocol::ProtocolVersion,
) -> ShellState {
  if ctmux_proto::supports_program_status(version) {
    // An empty set tells clients the daemon is the source of native reports.
    state.program_status.get_or_insert_default();
  } else {
    state.program_status = None;
  }
  state
}

async fn handle_shell_state_request(
  stream: &mut Stream,
  sessions: &SessionManager,
  session: String,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) -> Result<(), ConnectionError> {
  match sessions.resolve(&session) {
    Ok(session) => {
      write_data_frame(
        stream,
        &ServerMessage::ShellStateResponse {
          session: session.info(),
          shell_state: shell_state_for_contract(
            session.shell_state_for_inspection(),
            protocol_version,
          ),
        },
      )
      .await?;
    }
    Err(error) => send_session_manager_error(stream, &error).await?,
  }
  Ok(())
}

#[allow(
  clippy::struct_excessive_bools,
  reason = "each field is an independent attachment behavior negotiated by the protocol"
)]
struct AttachParameters {
  history_rows: Option<u64>,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  peer: crate::session::presence::AttachmentPeer,
  resume_from: Option<u64>,
  client_terminal_size: ctmux_proto::TerminalSize,
  request_input_lease: bool,
  request_layout_lease: bool,
  request_command_line: bool,
  request_running_command: bool,
  presentation_window_bytes: u64,
  attachment_liveness_timeout: Duration,
}

fn valid_presentation_window(window_bytes: u64) -> bool {
  (1..=MAX_PRESENTATION_WINDOW_BYTES).contains(&window_bytes)
}

async fn reject_invalid_presentation_window(
  stream: &mut Stream,
  request: &AttachParameters,
) -> Result<bool, ConnectionError> {
  if valid_presentation_window(request.presentation_window_bytes) {
    return Ok(false);
  }
  send_error(
    stream,
    ErrorCode::InvalidRequest,
    "presentation_window_bytes must be between 1 and 8388608",
  )
  .await?;
  Ok(true)
}

/// Synchronous attachment admission established under the daemon restart gate.
///
/// `events` is subscribed before the gate is released, so a subsequent
/// cooperative restart cannot publish `SessionEnded` before this attachment is
/// ready to receive it.
struct PreparedAttachment {
  session: Arc<Terminal>,
  attachment_id: String,
  attachment_token: String,
  attachment_generation: u64,
  attachment_leases: ctmux_core::AttachmentLeases,
  superseded: watch::Receiver<u64>,
  resumed: bool,
  events: broadcast::Receiver<SessionEvent>,
  shell_state_updates: watch::Receiver<ShellState>,
  view_updates: watch::Receiver<Option<ctmux_proto::ViewInfo>>,
  layout_lease_updates: watch::Receiver<()>,
}

impl PreparedAttachment {
  fn initial_shell_state(&self, state: ShellState, request: &AttachParameters) -> ShellState {
    shell_state_for_attachment(
      shell_state_for_contract(state, request.protocol_version),
      request.request_command_line && self.attachment_leases.input.owned_by_client,
      request.request_running_command && self.attachment_leases.input.owned_by_client,
    )
  }

  fn watch_input(&mut self, handoff: bool) -> watch::Receiver<()> {
    // A handoff can finish while the initial PTY snapshot is being built.
    // Subscribe before re-reading the lease to avoid a lost update.
    let updates = self.session.subscribe_input_leases();
    self.attachment_leases.input = self.session.take_input_update(&self.attachment_id);
    if !handoff {
      self.attachment_leases.input.input_control = None;
    }
    updates
  }

  fn guard(&self, reconnect_grace: Duration) -> AttachmentGuard {
    AttachmentGuard {
      session: Arc::clone(&self.session),
      attachment_token: self.attachment_token.clone(),
      generation: self.attachment_generation,
      reconnect_grace,
      preserve_on_drop: self.resumed,
      active: true,
    }
  }
}

fn prepare_attachment(
  session: Arc<Terminal>,
  request: &AttachParameters,
) -> Result<PreparedAttachment, Option<u32>> {
  // Subscribe before acquiring leases. If the child exits at any later point,
  // the receiver already holds its terminal event; if it exited beforehand,
  // `subscribe_events` reports that fact instead of returning a permanently
  // silent receiver.
  let events = session.subscribe_events()?;
  let registration = session
    .create_peer_attachment(
      request.request_input_lease,
      request.request_layout_lease,
      request.peer.clone(),
    )
    .ok_or(None)?;
  let shell_state_updates = session.subscribe_shell_state();
  Ok(prepared_attachment(
    session,
    registration,
    false,
    events,
    shell_state_updates,
  ))
}

enum ResumePreparationError {
  SessionEnded(Option<u32>),
  Rejected,
}

fn prepare_resumed_attachment(
  session: Arc<Terminal>,
  attachment_token: &str,
  peer: &crate::session::presence::AttachmentPeer,
) -> Result<PreparedAttachment, ResumePreparationError> {
  let events = session
    .subscribe_events()
    .map_err(ResumePreparationError::SessionEnded)?;
  let registration = session
    .resume_peer_attachment(attachment_token, Some(peer.clone()))
    .ok_or(ResumePreparationError::Rejected)?;
  let shell_state_updates = session.subscribe_shell_state();
  Ok(prepared_attachment(
    session,
    registration,
    true,
    events,
    shell_state_updates,
  ))
}

fn prepared_attachment(
  session: Arc<Terminal>,
  registration: AttachmentRegistration,
  resumed: bool,
  events: broadcast::Receiver<SessionEvent>,
  shell_state_updates: watch::Receiver<ShellState>,
) -> PreparedAttachment {
  let mut view_updates = session.subscribe_view();
  let mut layout_lease_updates = session.subscribe_layout_leases();
  // Deliver the current view even when this attachment does not resize it.
  // Subscription precedes initial PTY work, so later mutations cannot be lost.
  view_updates.mark_changed();
  // Admission can race a lease change before the initial attached reply.
  layout_lease_updates.mark_changed();
  PreparedAttachment {
    session,
    attachment_id: registration.attachment_id,
    attachment_token: registration.attachment_token,
    attachment_generation: registration.generation,
    attachment_leases: registration.leases,
    superseded: registration.superseded,
    resumed,
    events,
    shell_state_updates,
    view_updates,
    layout_lease_updates,
  }
}

async fn handle_attach(
  mut stream: Stream,
  mut attachment: PreparedAttachment,
  request: AttachParameters,
  restart: Arc<RestartCoordinator>,
  permit: MutationPermit,
  initial_delivery_deadline: Instant,
) -> Result<(), ConnectionError> {
  let mut attachment_guard = attachment.guard(request.attachment_liveness_timeout);

  if attachment.attachment_leases.layout.owned_by_client
    && !apply_initial_resize(
      &mut stream,
      Arc::clone(&attachment.session),
      attachment.attachment_id.clone(),
      request.client_terminal_size.clone(),
      initial_delivery_deadline,
      permit.clone(),
    )
    .await?
  {
    return Ok(());
  }

  let Some(mut snapshot) = take_initial_snapshot(
    &mut stream,
    Arc::clone(&attachment.session),
    request.resume_from,
    initial_delivery_deadline,
    permit,
  )
  .await?
  else {
    return Ok(());
  };
  let input_handoff = ctmux_proto::supports_input_handoff(request.protocol_version);
  let input_lease_updates = attachment.watch_input(input_handoff);
  let initial_shell_state = attachment.initial_shell_state(snapshot.shell_state.clone(), &request);
  let checkpoint_geometry_revision = snapshot.checkpoint_geometry_revision;
  let sent_sequence = snapshot.journal.replay_from;
  let applied_sequence = snapshot.checkpoint.is_none().then_some(sent_sequence);
  let pinned_history = pin_snapshot_history(
    &mut snapshot,
    request.protocol_version,
    request.history_rows,
  )?;
  let (reader, mut writer) = tokio::io::split(stream);
  if !send_initial_attachment(
    &mut writer,
    snapshot,
    &request,
    &attachment,
    initial_shell_state.clone(),
    pinned_history
      .as_ref()
      .map(|history| history.manifest.clone()),
    initial_delivery_deadline,
  )
  .await?
  {
    return Ok(());
  }
  attachment_guard.preserve_on_drop = true;
  attachment.session.mark_attached(
    &attachment.attachment_token,
    attachment.attachment_generation,
  );

  let io = AttachmentIo {
    reader: FrameReader::new(reader),
    writer,
    superseded: attachment.superseded,
  };
  let live_attachment = LiveAttachment {
    history_rows: request.history_rows,
    events: attachment.events,
    shell_state_updates: attachment.shell_state_updates,
    view_updates: attachment.view_updates,
    layout_lease_updates: attachment.layout_lease_updates,
    layout_lease_status: attachment.attachment_leases.layout,
    input_lease_updates,
    input_lease_status: attachment.attachment_leases.input,
    sent_sequence,
    checkpoint_geometry_revision,
    shell_state_revision: initial_shell_state.revision,
    presentation_window_bytes: request.presentation_window_bytes,
    applied_sequence,
    in_flight_output: VecDeque::new(),
    in_flight_charge_bytes: 0,
    request_command_line: request.request_command_line,
    request_running_command: request.request_running_command,
    pinned_history,
    history_baseline: None,
    pending_history: None,
    pending_checkpoint: false,
    protocol_version: request.protocol_version,
  };
  let _exit = drive_attachment(
    live_attachment,
    attachment.session,
    attachment.attachment_id,
    request.attachment_liveness_timeout,
    io,
    restart,
    attachment_guard,
  )
  .await?;
  Ok(())
}

async fn send_initial_attachment(
  writer: &mut OwnedWriteHalf,
  snapshot: AttachSnapshot,
  request: &AttachParameters,
  attachment: &PreparedAttachment,
  shell_state: ShellState,
  history_manifest: Option<TerminalHistoryManifest>,
  deadline: Instant,
) -> Result<bool, ConnectionError> {
  match timeout_at(
    deadline,
    send_attached(
      writer,
      snapshot,
      request.client_terminal_size.clone(),
      attachment.attachment_leases.clone(),
      attachment.attachment_token.clone(),
      shell_state,
      history_manifest,
    ),
  )
  .await
  {
    Ok(result) => result.map(|()| true),
    Err(_) => Ok(false),
  }
}

async fn apply_initial_resize(
  stream: &mut Stream,
  session: Arc<Terminal>,
  attachment_id: String,
  terminal_size: ctmux_proto::TerminalSize,
  deadline: Instant,
  permit: MutationPermit,
) -> Result<bool, ConnectionError> {
  let resize = permit.run_blocking(move || session.resize(&attachment_id, terminal_size));
  match timeout_at(deadline, resize).await {
    Err(_) => Ok(false),
    Ok(result) => match result? {
      Ok(()) => Ok(true),
      Err(error) => match timeout_at(deadline, send_control_error(stream, &error)).await {
        Ok(result) => {
          result?;
          Ok(false)
        }
        Err(_) => Ok(false),
      },
    },
  }
}

async fn take_initial_snapshot(
  stream: &mut Stream,
  session: Arc<Terminal>,
  resume_from: Option<u64>,
  deadline: Instant,
  permit: MutationPermit,
) -> Result<Option<AttachSnapshot>, ConnectionError> {
  let snapshot = permit.run_blocking(move || session.snapshot_for_attach(resume_from));
  match timeout_at(deadline, snapshot).await {
    Err(_) => Ok(None),
    Ok(result) => match result? {
      Ok(snapshot) => Ok(Some(snapshot)),
      Err(error) => match timeout_at(deadline, send_journal_error(stream, &error)).await {
        Ok(result) => {
          result?;
          Ok(None)
        }
        Err(_) => Ok(None),
      },
    },
  }
}

struct AttachmentIo<R, W> {
  reader: FrameReader<R>,
  writer: W,
  superseded: watch::Receiver<u64>,
}

struct LiveAttachment {
  history_rows: Option<u64>,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  events: broadcast::Receiver<SessionEvent>,
  shell_state_updates: watch::Receiver<ShellState>,
  view_updates: watch::Receiver<Option<ctmux_proto::ViewInfo>>,
  layout_lease_updates: watch::Receiver<()>,
  layout_lease_status: ctmux_proto::LeaseStatus,
  input_lease_updates: watch::Receiver<()>,
  input_lease_status: ctmux_proto::LeaseStatus,
  sent_sequence: u64,
  /// Internal ordering for geometry changes represented by the last checkpoint.
  checkpoint_geometry_revision: Option<u64>,
  shell_state_revision: u64,
  presentation_window_bytes: u64,
  applied_sequence: Option<u64>,
  in_flight_output: VecDeque<OutputDelivery>,
  in_flight_charge_bytes: u64,
  request_command_line: bool,
  request_running_command: bool,
  pinned_history: Option<PinnedHistory>,
  history_baseline: Option<HistoryBaseline>,
  pending_history: Option<HistoryRequest>,
  pending_checkpoint: bool,
}

struct HistoryRequest {
  snapshot_id: String,
  baseline_hash: Option<String>,
  compression: HistoryCompression,
  offset: u64,
  max_bytes: u64,
}

/// The newest complete snapshot the client has verified on this connection.
struct HistoryBaseline {
  content_hash: String,
  data: Arc<Vec<u8>>,
}

/// One bounded immutable transfer snapshot, not a persistent history log.
struct PinnedHistory {
  manifest: TerminalHistoryManifest,
  data: Arc<Vec<u8>>,
  delta_literals: Vec<u8>,
  last_access: Instant,
  served_end: usize,
  acknowledged: bool,
  // Contiguous prefix already sent under consecutive manifests with this hash.
  previously_served_end: usize,
}

impl PinnedHistory {
  fn new(
    history: &TerminalHistorySnapshot,
    rows: &PhysicalHistory,
    scrollback_limit: u64,
    styled: bool,
    history_rows: Option<u64>,
  ) -> Result<(Self, TerminalHistorySnapshot), ConnectionError> {
    let full = rows.encoded(styled)?;
    let (encoded, deferred_rows) = full.window(rows.len(), history_rows);
    let data = encoded.data;
    let retained = &rows[encoded.first_row..];
    let bounded_lines;
    let lines = if encoded.first_row == 0 {
      rows.lines()
    } else {
      bounded_lines = ctmux_proto::normalize_history_rows(retained);
      &bounded_lines
    };
    let truncated = history.truncated || full.first_row != 0;
    let mut first_line = lines.len();
    let preview_bytes = if history_rows.is_some() {
      // A JSON array has one extra delimiter beyond each string and comma.
      MAX_WINDOW_PREVIEW_BYTES - 1
    } else {
      MAX_RECENT_HISTORY_BYTES
    };
    let mut recent_bytes = 0;
    while first_line > 0 && lines.len() - first_line < MAX_RECENT_HISTORY_LINES {
      let bytes = serde_json::to_vec(&lines[first_line - 1])
        .map_err(io::Error::other)?
        .len()
        + 1;
      if recent_bytes + bytes > preview_bytes {
        break;
      }
      recent_bytes += bytes;
      first_line -= 1;
    }
    let manifest = TerminalHistoryManifest {
      snapshot_id: uuid::Uuid::new_v4().to_string(),
      sequence: history.sequence,
      generation: history.generation,
      revision: history.revision,
      total_rows: retained.len() as u64,
      deferred_rows,
      total_bytes: data.len() as u64,
      total_lines: lines.len() as u64,
      first_line: first_line as u64,
      truncated,
      content_hash: encoded.content_hash,
      scrollback_limit,
      delta: None,
    };
    let recent = TerminalHistorySnapshot {
      format: history.format.clone(),
      format_version: history.format_version,
      sequence: history.sequence,
      generation: history.generation,
      revision: history.revision,
      retained_bytes: if encoded.first_row == 0 {
        history.retained_bytes
      } else {
        lines.iter().map(|line| line.len() as u64 + 1).sum()
      },
      truncated,
      lines: lines[first_line..].to_vec(),
    };
    Ok((
      Self {
        manifest,
        data,
        delta_literals: Vec::new(),
        last_access: Instant::now(),
        served_end: 0,
        acknowledged: false,
        previously_served_end: 0,
      },
      recent,
    ))
  }

  fn expired(&self) -> bool {
    self.last_access.elapsed() >= HISTORY_SNAPSHOT_IDLE_TTL
  }

  fn accepts(&self, snapshot_id: &str) -> bool {
    self.manifest.snapshot_id == snapshot_id && !self.expired()
  }

  fn complete(&self) -> bool {
    self.acknowledged || self.served_end == self.data.len()
  }

  fn served_prefix(&self) -> usize {
    self.served_end.max(self.previously_served_end)
  }

  fn offer_delta(&mut self, baseline: &HistoryBaseline) {
    if let Some((manifest, literals)) =
      history_delta::build(&baseline.content_hash, &baseline.data, &self.data)
    {
      self.manifest.delta = Some(manifest);
      self.delta_literals = literals;
    }
  }

  fn acknowledge(&mut self, snapshot_id: &str, content_hash: &str) -> Option<HistoryBaseline> {
    if !self.accepts(snapshot_id) || self.manifest.content_hash != content_hash {
      return None;
    }
    self.acknowledged = true;
    self.last_access = Instant::now();
    Some(HistoryBaseline {
      content_hash: self.manifest.content_hash.clone(),
      data: Arc::clone(&self.data),
    })
  }

  fn page(
    &mut self,
    request: &HistoryRequest,
    page_limit: usize,
  ) -> Result<ServerMessage, ErrorCode> {
    if !self.accepts(&request.snapshot_id) {
      return Ok(ServerMessage::HistorySnapshotExpired {
        snapshot_id: request.snapshot_id.clone(),
      });
    }
    let data = if let Some(hash) = &request.baseline_hash {
      if self
        .manifest
        .delta
        .as_ref()
        .is_none_or(|delta| &delta.baseline_hash != hash)
      {
        return Ok(ServerMessage::HistoryDeltaUnavailable {
          snapshot_id: request.snapshot_id.clone(),
        });
      }
      self.delta_literals.as_slice()
    } else {
      self.data.as_slice()
    };
    let offset = usize::try_from(request.offset).map_err(|_| ErrorCode::InvalidRequest)?;
    if offset > data.len() || request.max_bytes == 0 {
      return Err(ErrorCode::InvalidRequest);
    }
    let max_bytes = usize::try_from(request.max_bytes)
      .unwrap_or(usize::MAX)
      .min(page_limit);
    let end = offset.saturating_add(max_bytes).min(data.len());
    if request.baseline_hash.is_none() && offset <= self.served_end {
      self.served_end = self.served_end.max(end);
    }
    self.last_access = Instant::now();
    Ok(ServerMessage::HistoryPage {
      snapshot_id: self.manifest.snapshot_id.clone(),
      offset: request.offset,
      data: data[offset..end].to_vec(),
      next_offset: (end < data.len()).then_some(end as u64),
    })
  }
}

fn pin_snapshot_history(
  snapshot: &mut AttachSnapshot,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  history_rows: Option<u64>,
) -> Result<Option<PinnedHistory>, ConnectionError> {
  project_checkpoint_for_contract(snapshot, protocol_version);
  if protocol_version == ctmux_proto::CONTRACT_V1_0_13 {
    // Preserve the complete inline history for the first published contract.
    return Ok(None);
  }
  let Some(history) = snapshot.history.as_ref() else {
    return Ok(None);
  };
  let empty = PhysicalHistory::default();
  let rows = snapshot.history_rows.as_deref().unwrap_or(&empty);
  let (pinned, recent) = PinnedHistory::new(
    history,
    rows,
    snapshot.scrollback_limit,
    ctmux_proto::supports_styled_history(protocol_version),
    history_rows,
  )?;
  snapshot.history = Some(recent);
  Ok(Some(pinned))
}

fn project_checkpoint_for_contract(
  snapshot: &mut AttachSnapshot,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) {
  if ctmux_proto::supports_extended_keys(protocol_version) {
    return;
  }
  // Remove only the captured keyboard preamble. Identical bytes in application
  // strings and the emulator's incomplete parser state must remain untouched.
  let prefix_bytes = std::mem::take(&mut snapshot.checkpoint_keyboard_prefix_bytes);
  if let Some(checkpoint) = snapshot.checkpoint.as_mut() {
    checkpoint.payload.drain(..prefix_bytes);
  }
}

#[derive(Debug, Clone, Copy)]
struct OutputDelivery {
  sequence_end: u64,
  charge_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachmentExit {
  Detached,
  Disconnected,
  Superseded,
}

async fn drive_attachment(
  attachment: LiveAttachment,
  session: Arc<Terminal>,
  attachment_id: String,
  attachment_liveness_timeout: Duration,
  mut io: AttachmentIo<OwnedReadHalf, OwnedWriteHalf>,
  restart: Arc<RestartCoordinator>,
  guard: AttachmentGuard,
) -> Result<AttachmentExit, ConnectionError> {
  let mut driver = AttachmentDriver {
    attachment,
    guard,
    session,
    attachment_id,
    attachment_liveness_timeout,
    deadline: Instant::now() + attachment_liveness_timeout,
    restart,
    pending_session_end: None,
    next_small_output_at: Instant::now(),
    output_flush_at: None,
    state_delivery: None,
  };
  if !driver.send_available_output(&mut io.writer).await? {
    return Ok(AttachmentExit::Disconnected);
  }
  loop {
    if driver
      .attachment
      .pinned_history
      .as_ref()
      .is_some_and(PinnedHistory::expired)
    {
      driver.attachment.pinned_history = None;
    }
    // Give the terminal event queue bounded progress even when incoming
    // heartbeats are continuously ready. Process only one queued event here
    // so presentation acknowledgements still get a turn during heavy output.
    if let Some(event) = driver.queued_event()
      && !driver.process_session_event(&mut io.writer, event).await?
    {
      return Ok(AttachmentExit::Disconnected);
    }
    // Like terminal events, shared view metadata gets one bounded turn even
    // while presentation acknowledgements or history requests stay ready.
    if !driver.send_pending_metadata(&mut io.writer).await?
      || driver.send_session_end_if_drained(&mut io.writer).await?
    {
      return Ok(AttachmentExit::Disconnected);
    }
    let output_flush_at = driver.output_flush_at.unwrap_or(driver.deadline);
    tokio::select! {
      biased;
      () = sleep_until(driver.deadline) => return Ok(AttachmentExit::Disconnected),
      changed = io.superseded.changed() => {
        // Dropping the registration permanently revokes this transport.
        // An ordinary generation change leaves its replacement in charge.
        if changed.is_err() {
          let _ = write_before_deadline(&mut io.writer, &ServerMessage::Detached, driver.deadline).await;
        }
        return Ok(AttachmentExit::Superseded);
      }
      () = sleep_until(output_flush_at), if driver.output_flush_at.is_some() => {
        if !driver.send_available_output(&mut io.writer).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
      incoming = io.reader.read_sized_frame::<ClientMessage>() => {
        let Some((message, bytes)) = incoming? else {
          return Ok(AttachmentExit::Disconnected);
        };
        traffic::record_received(&message, bytes);
        let effect = driver.process_client_message(message).await?;
        if let Some(exit) = driver.finish_control(&mut io.writer, effect).await? {
          return Ok(exit);
        }
      }
      // Output gets a bounded turn above; control always precedes this small
      // page. A continuous PTY producer must not starve history indefinitely.
      () = std::future::ready(()), if driver.attachment.pending_history.is_some() => {
        if !driver.send_available_output(&mut io.writer).await? {
          return Ok(AttachmentExit::Disconnected);
        }
        if let Some(exit) = driver.send_history_page(&mut io).await? {
          return Ok(exit);
        }
      }
      event = driver.attachment.events.recv() => {
        if !driver.process_session_event(&mut io.writer, event).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
      // Raw PTY output is canonical and must take precedence over advisory
      // metadata. A watch receiver coalesces state updates, so delaying one
      // here never loses the latest snapshot. During final output draining,
      // the final snapshot is delivered immediately before SessionEnded.
      changed = driver.attachment.shell_state_updates.changed(), if driver.pending_session_end.is_none() => {
        if !driver.process_shell_state_update(&mut io.writer, changed).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
      changed = driver.attachment.view_updates.changed(), if ctmux_proto::supports_view_zoom(driver.attachment.protocol_version) && driver.pending_session_end.is_none() => {
        if changed.is_err() || !driver.send_view_update(&mut io.writer).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
      changed = driver.attachment.layout_lease_updates.changed(), if ctmux_proto::supports_layout_lease_notifications(driver.attachment.protocol_version) && driver.pending_session_end.is_none() => {
        if changed.is_err() || !driver.send_layout_lease_update(&mut io.writer).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
      changed = driver.attachment.input_lease_updates.changed(), if ctmux_proto::supports_input_handoff(driver.attachment.protocol_version) && driver.pending_session_end.is_none() => {
        if changed.is_err() || !driver.send_input_lease_update(&mut io.writer).await? {
          return Ok(AttachmentExit::Disconnected);
        }
      }
    }
  }
}

struct AttachmentDriver {
  attachment: LiveAttachment,
  guard: AttachmentGuard,
  session: Arc<Terminal>,
  attachment_id: String,
  attachment_liveness_timeout: Duration,
  deadline: Instant,
  restart: Arc<RestartCoordinator>,
  pending_session_end: Option<PendingSessionEnd>,
  next_small_output_at: Instant,
  output_flush_at: Option<Instant>,
  state_delivery: Option<StateDelivery>,
}

#[derive(Clone, Copy)]
struct PendingSessionEnd {
  exit_code: Option<u32>,
  final_sequence: u64,
}

// Applying a client command is independent of writing its reply. In particular,
// a history page may still occupy the write half while a resize changes the PTY.
enum ControlEffect {
  Continue,
  Output,
  Reply(Box<ServerMessage>),
  Exit(AttachmentExit),
}

impl ControlEffect {
  fn reply(message: ServerMessage) -> Self {
    Self::Reply(Box::new(message))
  }

  fn invalid(message: &str) -> Self {
    Self::reply(ServerMessage::Error {
      code: ErrorCode::InvalidRequest,
      message: message.into(),
    })
  }

  fn rejected(error: &SessionControlError) -> Self {
    Self::reply(ServerMessage::Error {
      code: control_error_code(error),
      message: error.to_string(),
    })
  }
}

impl AttachmentDriver {
  fn queued_event(&mut self) -> Option<Result<SessionEvent, broadcast::error::RecvError>> {
    use broadcast::error::{RecvError, TryRecvError};
    match self.attachment.events.try_recv() {
      Ok(event) => Some(Ok(event)),
      Err(TryRecvError::Closed) => Some(Err(RecvError::Closed)),
      Err(TryRecvError::Lagged(skipped)) => Some(Err(RecvError::Lagged(skipped))),
      Err(TryRecvError::Empty) => None,
    }
  }

  async fn send_pending_metadata(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    if self.pending_session_end.is_some() {
      return Ok(true);
    }
    if ctmux_proto::supports_input_handoff(self.attachment.protocol_version)
      && self
        .attachment
        .input_lease_updates
        .has_changed()
        .unwrap_or(false)
      && !self.send_input_lease_update(writer).await?
    {
      return Ok(false);
    }
    if ctmux_proto::supports_view_zoom(self.attachment.protocol_version)
      && self.attachment.view_updates.has_changed().unwrap_or(false)
      && !self.send_view_update(writer).await?
    {
      return Ok(false);
    }
    if ctmux_proto::supports_layout_lease_notifications(self.attachment.protocol_version)
      && self
        .attachment
        .layout_lease_updates
        .has_changed()
        .unwrap_or(false)
      && !self.send_layout_lease_update(writer).await?
    {
      return Ok(false);
    }
    Ok(true)
  }

  async fn send_input_lease_update(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    self.attachment.input_lease_updates.borrow_and_update();
    let status = self.session.take_input_update(&self.attachment_id);
    // Elapsed milliseconds alone are never another acknowledgement.
    let last = &mut self.attachment.input_lease_status;
    if let (Some(old), Some(new)) = (&mut last.input_control, &status.input_control) {
      if let (Some(a), Some(b)) = (&mut old.pending, &new.pending) {
        a.remaining_ms = b.remaining_ms;
      }
      if let (Some(a), Some(b)) = (&mut old.borrowed, &new.borrowed) {
        a.remaining_ms = b.remaining_ms;
      }
    }
    if *last == status {
      return Ok(true);
    }
    *last = status.clone();
    let message = ServerMessage::LeaseStatus {
      lease: LeaseKind::Input,
      status,
      notification: true,
    };
    Ok(
      write_before_deadline(writer, &message, self.deadline)
        .await?
        .is_some(),
    )
  }

  async fn process_input_action(&mut self, message: ClientMessage) -> ControlEffect {
    if !ctmux_proto::supports_input_handoff(self.attachment.protocol_version) {
      return ControlEffect::invalid("input handoff requires contract 1.5.35");
    }
    let action = match message {
      ClientMessage::RequestInput {
        request,
        expected_revision,
      } => InputAction::Request {
        request,
        expected_revision,
      },
      ClientMessage::RespondInput {
        request_id,
        decision,
      } => InputAction::Respond {
        request_id,
        decision,
      },
      _ => unreachable!("only input requests and responses reach this handler"),
    };
    if let InputAction::Request {
      request: ctmux_proto::InputRequest::Borrow { timeout },
      ..
    } = &action
      && timeout.milliseconds() == 0
    {
      return ControlEffect::invalid("input borrow timeout must be positive");
    }
    let Some(_permit) = self.restart.admit_attached(self.deadline).await else {
      return ControlEffect::Exit(AttachmentExit::Disconnected);
    };
    let Some(status) =
      self
        .session
        .input_action(&self.guard.attachment_token, self.guard.generation, action)
    else {
      return ControlEffect::Exit(AttachmentExit::Superseded);
    };
    self.attachment.input_lease_status = status.clone();
    self.renew_liveness();
    ControlEffect::reply(ServerMessage::LeaseStatus {
      lease: LeaseKind::Input,
      status,
      notification: false,
    })
  }

  async fn send_layout_lease_update(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    self.attachment.layout_lease_updates.borrow_and_update();
    let status = self.session.layout_lease_status(&self.attachment_id);
    if status == self.attachment.layout_lease_status {
      return Ok(true);
    }
    let written = write_before_deadline(
      writer,
      &ServerMessage::LeaseStatus {
        lease: LeaseKind::Layout,
        status: status.clone(),
        notification: true,
      },
      self.deadline,
    )
    .await?;
    if written.is_some() {
      self.attachment.layout_lease_status = status;
    }
    Ok(written.is_some())
  }

  async fn process_lease_change(&mut self, lease: LeaseKind, acquire: bool) -> ControlEffect {
    let Some(permit) = self.restart.admit_attached(self.deadline).await else {
      return ControlEffect::Exit(AttachmentExit::Disconnected);
    };
    let previously_owned_input =
      lease == LeaseKind::Input && self.session.owns_input_lease(&self.attachment_id);
    let mut status = if acquire {
      self.session.acquire_lease(&self.attachment_id, lease)
    } else {
      self.session.release_lease(&self.attachment_id, lease)
    };
    // Revisioned handoffs publish visibility for both participants in the
    // terminal. Preserve the original opt-in refresh for passive ownership.
    if lease == LeaseKind::Input
      && status.input_revision() == 0
      && (self.attachment.request_command_line || self.attachment.request_running_command)
      && previously_owned_input != status.owned_by_client
    {
      self.session.refresh_shell_state_for_visibility();
    }
    if lease == LeaseKind::Layout {
      // The requester receives this direct reply. Its watch notification must
      // not look like a second acknowledgement to clients with queued intents.
      self.attachment.layout_lease_status = status.clone();
    } else if ctmux_proto::supports_input_handoff(self.attachment.protocol_version) {
      self.attachment.input_lease_status = status.clone();
    } else {
      status.input_control = None;
    }
    drop(permit);
    ControlEffect::reply(ServerMessage::LeaseStatus {
      lease,
      status,
      notification: false,
    })
  }

  async fn send_view_update(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    let view = self.attachment.view_updates.borrow_and_update().clone();
    let Some(view) = view else {
      return Ok(true);
    };
    let view = view_for_contract(view, self.attachment.protocol_version);
    write_before_deadline(writer, &ServerMessage::ViewSnapshot { view }, self.deadline)
      .await
      .map(|written| written.is_some())
  }

  async fn finish_control(
    &mut self,
    writer: &mut OwnedWriteHalf,
    effect: ControlEffect,
  ) -> Result<Option<AttachmentExit>, ConnectionError> {
    let delivered = match effect {
      ControlEffect::Continue => true,
      ControlEffect::Exit(exit) => {
        if exit == AttachmentExit::Detached {
          let _ack = write_before_deadline(writer, &ServerMessage::Detached, self.deadline).await;
        }
        return Ok(Some(exit));
      }
      ControlEffect::Reply(reply) => write_before_deadline(writer, &reply, self.deadline)
        .await?
        .is_some(),
      ControlEffect::Output => self.send_available_output(writer).await?,
    };
    Ok((!delivered).then_some(AttachmentExit::Disconnected))
  }
}

trait AttachmentControl {
  async fn process_client_message(
    &mut self,
    message: ClientMessage,
  ) -> Result<ControlEffect, ConnectionError>;
}

impl AttachmentControl for AttachmentDriver {
  async fn process_client_message(
    &mut self,
    message: ClientMessage,
  ) -> Result<ControlEffect, ConnectionError> {
    if Instant::now() >= self.deadline {
      return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
    }
    let version = self.attachment.protocol_version;
    let effect = match message {
      ClientMessage::Detach => {
        self.guard.close();
        ControlEffect::Exit(AttachmentExit::Detached)
      }
      ClientMessage::SetDeliveryMode { mode } => self.set_delivery_mode(mode),
      ClientMessage::PresentationApplied { sequence } => {
        if let Err(message) = self.accept_presentation_progress(sequence) {
          return Ok(ControlEffect::invalid(message));
        }
        self.renew_liveness();
        ControlEffect::Output
      }
      ClientMessage::AcquireLease { lease } | ClientMessage::ReleaseLease { lease } => {
        self.renew_liveness();
        self
          .process_lease_change(lease, matches!(message, ClientMessage::AcquireLease { .. }))
          .await
      }
      action @ (ClientMessage::RequestInput { .. } | ClientMessage::RespondInput { .. }) => {
        self.process_input_action(action).await
      }
      ClientMessage::InputForLease { .. } if !ctmux_proto::supports_input_handoff(version) => {
        ControlEffect::invalid("revisioned input requires contract 1.5.35")
      }
      ClientMessage::RequestCheckpoint { .. } | ClientMessage::HistoryRequest { .. }
        if version == ctmux_proto::CONTRACT_V1_0_13 =>
      {
        ControlEffect::invalid("paged history requires contract 1.1.14")
      }
      ClientMessage::RequestCheckpoint { history_rows } => self.request_checkpoint(history_rows),
      ClientMessage::HistoryDeltaRequest { .. } | ClientMessage::HistoryReceived { .. }
        if !supports_incremental_history(version) =>
      {
        ControlEffect::invalid("incremental history requires contract 1.4.26")
      }
      ClientMessage::HistoryZstdRequest {
        snapshot_id,
        baseline_hash,
        offset,
        max_bytes,
      } => self.queue_history_page(HistoryRequest {
        snapshot_id,
        baseline_hash,
        compression: HistoryCompression::Zstd,
        offset,
        max_bytes,
      }),
      ClientMessage::HistoryRequest {
        snapshot_id,
        offset,
        max_bytes,
      } => self.queue_history_page(HistoryRequest {
        snapshot_id,
        baseline_hash: None,
        compression: HistoryCompression::None,
        offset,
        max_bytes,
      }),
      ClientMessage::HistoryDeltaRequest {
        snapshot_id,
        baseline_hash,
        offset,
        max_bytes,
      } => self.queue_history_page(HistoryRequest {
        snapshot_id,
        baseline_hash: Some(baseline_hash),
        compression: HistoryCompression::None,
        offset,
        max_bytes,
      }),
      ClientMessage::HistoryReceived {
        snapshot_id,
        content_hash,
      } => self.acknowledge_history(&snapshot_id, &content_hash),
      ClientMessage::Heartbeat { nonce } => self.heartbeat(nonce),
      mutation @ (ClientMessage::Input { .. }
      | ClientMessage::InputForLease { .. }
      | ClientMessage::Resize { .. }
      | ClientMessage::SetViewZoom { .. }
      | ClientMessage::ResizePane { .. }
      | ClientMessage::ResizeDivider { .. }
      | ClientMessage::SwapPane { .. }
      | ClientMessage::BreakPane { .. }) => {
        self.renew_liveness();
        return self.apply_mutation(mutation).await;
      }
      _ => ControlEffect::invalid("command is unavailable on an attached connection"),
    };
    Ok(effect)
  }
}

impl AttachmentDriver {
  fn request_checkpoint(&mut self, history_rows: Option<u64>) -> ControlEffect {
    if let Some(rows) = history_rows {
      if !ctmux_proto::valid_history_window(self.attachment.protocol_version, rows) {
        return ControlEffect::invalid("invalid or unsupported attachment history window");
      }
      self.attachment.history_rows = Some(rows);
    }
    self.attachment.pending_checkpoint = true;
    self.renew_liveness();
    ControlEffect::Output
  }

  fn set_delivery_mode(&mut self, mode: ctmux_proto::DeliveryMode) -> ControlEffect {
    if !ctmux_proto::supports_state_delivery(self.attachment.protocol_version) {
      return ControlEffect::invalid("state delivery requires contract 1.4.27");
    }
    self.renew_liveness();
    // 1.4.27 accepts the hint but cannot decode styled patches. The
    // contract always permits sending ordinary Output instead.
    self.state_delivery = (mode == ctmux_proto::DeliveryMode::State
      && ctmux_proto::supports_avt_deltas(self.attachment.protocol_version))
    .then(|| {
      StateDelivery::new(self.session.delivery_screen(
        self.attachment.sent_sequence,
        self.attachment.checkpoint_geometry_revision,
      ))
    });
    // Switching to stream flushes any waiting repaint from the journal.
    self.next_small_output_at = Instant::now();
    ControlEffect::Output
  }

  async fn apply_mutation(
    &mut self,
    mutation: ClientMessage,
  ) -> Result<ControlEffect, ConnectionError> {
    let Some(permit) = self.restart.admit_attached(self.deadline).await else {
      return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
    };
    let operation = process_attach_mutation(
      Arc::clone(&self.session),
      &self.attachment_id,
      self.attachment.protocol_version,
      mutation,
      permit,
    );
    timeout_at(self.deadline, operation)
      .await
      .unwrap_or(Ok(ControlEffect::Exit(AttachmentExit::Disconnected)))
  }

  fn heartbeat(&mut self, nonce: u64) -> ControlEffect {
    self.renew_liveness();
    let session_history =
      ctmux_proto::supports_session_statistics(self.attachment.protocol_version)
        .then(|| self.session.session_history_statistics())
        .flatten();
    ControlEffect::reply(ServerMessage::HeartbeatAck {
      nonce,
      session_history,
    })
  }

  fn acknowledge_history(&mut self, snapshot_id: &str, content_hash: &str) -> ControlEffect {
    if let Some(baseline) = self
      .attachment
      .pinned_history
      .as_mut()
      .and_then(|history| history.acknowledge(snapshot_id, content_hash))
    {
      self.attachment.history_baseline = Some(baseline);
      self.renew_liveness();
    }
    ControlEffect::Continue
  }

  fn queue_history_page(&mut self, request: HistoryRequest) -> ControlEffect {
    if request.compression == HistoryCompression::Zstd
      && !ctmux_proto::supports_compact_history(self.attachment.protocol_version)
    {
      return ControlEffect::invalid("Zstandard history requires contract 1.5.30");
    }
    self.renew_liveness();
    if self
      .attachment
      .pinned_history
      .as_ref()
      .is_none_or(|history| !history.accepts(&request.snapshot_id))
    {
      // A page for a superseded snapshot cannot occupy the active page slot.
      return ControlEffect::reply(ServerMessage::HistorySnapshotExpired {
        snapshot_id: request.snapshot_id,
      });
    }
    if self.attachment.pending_history.is_some() {
      return ControlEffect::invalid("only one history page request may be pending");
    }
    self.attachment.pending_history = Some(request);
    ControlEffect::Continue
  }

  fn take_history_page(&mut self) -> Option<(ServerMessage, usize, HistoryCompression)> {
    let request = self.attachment.pending_history.take()?;
    let protocol_version = self.attachment.protocol_version;
    let (response, served_prefix) = if let Some(history) = &mut self.attachment.pinned_history {
      // Literal offsets belong to the patch, not the full snapshot.
      let served_prefix = if request.baseline_hash.is_none() {
        history.served_prefix()
      } else {
        0
      };
      (
        history.page(&request, history_page_bytes(protocol_version)),
        served_prefix,
      )
    } else {
      (
        Ok(ServerMessage::HistorySnapshotExpired {
          snapshot_id: request.snapshot_id,
        }),
        0,
      )
    };
    let message = response.unwrap_or_else(|code| ServerMessage::Error {
      message: "invalid history page offset or size".into(),
      code,
    });
    let repeated_bytes = match &message {
      ServerMessage::HistoryPage { offset, data, .. } => served_prefix
        .saturating_sub(usize::try_from(*offset).unwrap_or(usize::MAX))
        .min(data.len()),
      _ => 0,
    };
    Some((message, repeated_bytes, request.compression))
  }

  async fn send_history_page(
    &mut self,
    io: &mut AttachmentIo<OwnedReadHalf, OwnedWriteHalf>,
  ) -> Result<Option<AttachmentExit>, ConnectionError> {
    // The preceding output turn may have replaced the requested snapshot.
    let Some((page, repeated_bytes, compression)) = self.take_history_page() else {
      return Ok(None);
    };
    let effect = io
      .write_history_page(
        &page,
        repeated_bytes,
        self.attachment.protocol_version,
        compression,
        self.deadline,
        self,
      )
      .await?;
    self.finish_control(&mut io.writer, effect).await
  }

  fn renew_liveness(&mut self) {
    // During a page write, Ended can be queued behind earlier PTY events.
    // Keep the drain deadline fixed even before processing that event.
    if self.pending_session_end.is_none() && self.session.is_running() {
      self.deadline = Instant::now() + self.attachment_liveness_timeout;
    }
  }

  async fn send_session_end_if_drained(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    let Some(ended) = self.pending_session_end else {
      return Ok(false);
    };
    if self.attachment.sent_sequence < ended.final_sequence {
      return Ok(false);
    }
    if self
      .attachment
      .pinned_history
      .as_ref()
      .is_some_and(|history| !history.complete() && !history.expired())
    {
      return Ok(false);
    }

    // Once every final byte is represented by queued output or a checkpoint,
    // the peer can drain those frames after we close. Its acknowledgement of
    // that last presentation is unnecessary for ordered end delivery.
    let shell_state = self.session.shell_state_for_attachment(
      &self.attachment_id,
      self.attachment.request_command_line,
      self.attachment.request_running_command,
    );
    if write_shell_state_snapshot(
      writer,
      shell_state,
      &mut self.attachment,
      false,
      self.deadline,
    )
    .await?
    .is_none()
    {
      return Ok(true);
    }
    let message = ServerMessage::SessionEnded {
      session_id: self.session.info().session_id,
      exit_code: ended.exit_code,
    };
    write_before_deadline(writer, &message, self.deadline)
      .await
      .map(|_| true)
  }

  fn accept_presentation_progress(&mut self, sequence: u64) -> Result<(), &'static str> {
    if sequence > self.attachment.sent_sequence {
      return Err("presentation acknowledgement is ahead of sent output");
    }
    if let Some(applied_sequence) = self.attachment.applied_sequence {
      if sequence < applied_sequence {
        return Err("presentation acknowledgement regressed");
      }
      if sequence == applied_sequence {
        return Ok(());
      }
      if !self
        .attachment
        .in_flight_output
        .iter()
        .any(|delivery| delivery.sequence_end == sequence)
      {
        return Err("presentation acknowledgement is not an output frame boundary");
      }
    } else if sequence != self.attachment.sent_sequence
      || !self.attachment.in_flight_output.is_empty()
    {
      return Err("presentation acknowledgement does not match the pending checkpoint");
    }

    self.attachment.applied_sequence = Some(sequence);
    while self
      .attachment
      .in_flight_output
      .front()
      .is_some_and(|delivery| delivery.sequence_end <= sequence)
    {
      let delivery = self
        .attachment
        .in_flight_output
        .pop_front()
        .expect("front delivery exists");
      self.attachment.in_flight_charge_bytes = self
        .attachment
        .in_flight_charge_bytes
        .saturating_sub(delivery.charge_bytes);
    }
    Ok(())
  }

  async fn send_available_output(
    &mut self,
    writer: &mut OwnedWriteHalf,
  ) -> Result<bool, ConnectionError> {
    self.output_flush_at = None;
    if self.attachment.applied_sequence.is_none() {
      return Ok(true);
    }
    if self.attachment.pending_checkpoint && self.attachment.in_flight_output.is_empty() {
      let snapshot = self.session.fresh_snapshot()?;
      self.attachment.pending_checkpoint = false;
      return self
        .send_checkpoint(writer, snapshot, CheckpointReason::ClientRequest)
        .await;
    }

    let window_bytes = self.attachment.presentation_window_bytes;
    let full_frame_bytes = window_bytes.min(MAX_OUTPUT_FRAME_BYTES as u64);
    let minimum_charge = output_frame_charge(0, window_bytes);
    loop {
      let available_bytes = window_bytes.saturating_sub(self.attachment.in_flight_charge_bytes);
      if available_bytes < minimum_charge {
        return Ok(true);
      }

      if let Some(pending_bytes) = self.session.pending_output_bytes(
        self.attachment.sent_sequence,
        self.attachment.checkpoint_geometry_revision,
      ) {
        if pending_bytes == 0 {
          return Ok(true);
        }
        // Leave small writes in the journal until the next send time. New
        // writes and acknowledgements cannot move that deadline later.
        if pending_bytes.min(available_bytes) < full_frame_bytes
          && self.pending_session_end.is_none()
          && Instant::now() < self.next_small_output_at
        {
          self.output_flush_at = Some(self.next_small_output_at);
          return Ok(true);
        }
      }

      let frame_limit = usize::try_from(available_bytes)
        .unwrap_or(usize::MAX)
        .min(MAX_OUTPUT_FRAME_BYTES);
      let chunk = match self.session.read_delivery(
        self.attachment.sent_sequence,
        self.attachment.checkpoint_geometry_revision,
        frame_limit,
        self.attachment.in_flight_output.is_empty(),
      )? {
        Some(LiveDelivery::Output(chunk)) => chunk,
        Some(LiveDelivery::Checkpoint(snapshot)) => {
          let reason = if self.attachment.sent_sequence < snapshot.journal.earliest_sequence {
            CheckpointReason::ReplayGap
          } else {
            CheckpointReason::GeometryChange
          };
          return self.send_checkpoint(writer, *snapshot, reason).await;
        }
        None => return Ok(true),
      };
      let sequence_end = chunk.sequence_end();
      let charge_bytes = output_frame_charge(chunk.data.len(), window_bytes);
      let message = if let Some(delivery) = &mut self.state_delivery {
        match delivery.prepare(
          chunk,
          || {
            self
              .session
              .delivery_screen(sequence_end, self.attachment.checkpoint_geometry_revision)
          },
          self.attachment.applied_sequence,
          self.pending_session_end.is_some() || charge_bytes >= available_bytes,
        ) {
          Ok(message) => message,
          Err(deadline) => {
            // Bound journal copies and parsing even if many PTY writes
            // wake us during this pause. Never slide the paint deadline.
            self.next_small_output_at = deadline.min(Instant::now() + SMALL_OUTPUT_INTERVAL);
            self.output_flush_at = Some(deadline);
            return Ok(true);
          }
        }
      } else {
        chunk.into_server_message()
      };
      if write_server_before_deadline(
        writer,
        &message,
        self.attachment.protocol_version,
        HistoryCompression::None,
        self.deadline,
      )
      .await?
      .is_none()
      {
        return Ok(false);
      }
      self.attachment.sent_sequence = sequence_end;
      self.next_small_output_at = Instant::now() + SMALL_OUTPUT_INTERVAL;
      self.attachment.in_flight_charge_bytes += charge_bytes;
      self.attachment.in_flight_output.push_back(OutputDelivery {
        sequence_end,
        charge_bytes,
      });
    }
  }

  async fn send_checkpoint(
    &mut self,
    writer: &mut OwnedWriteHalf,
    mut snapshot: AttachSnapshot,
    reason: CheckpointReason,
  ) -> Result<bool, ConnectionError> {
    let mut pinned_history = pin_snapshot_history(
      &mut snapshot,
      self.attachment.protocol_version,
      self.attachment.history_rows,
    )?;
    if let Some(history) = &mut pinned_history
      && let Some(previous) = &self.attachment.pinned_history
      && history.manifest.content_hash == previous.manifest.content_hash
    {
      history.previously_served_end = previous.served_prefix();
    }
    if supports_incremental_history(self.attachment.protocol_version)
      && let Some(history) = &mut pinned_history
      && let Some(baseline) = &self.attachment.history_baseline
    {
      history.offer_delta(baseline);
    }
    let checkpoint = snapshot
      .checkpoint
      .expect("replacing snapshot has checkpoint");
    let sequence = checkpoint.sequence;
    let mut history = snapshot
      .history
      .expect("replacing snapshot has paired history");
    let inline = if let Some(pinned) = &mut pinned_history
      && pinned.manifest.delta.is_some()
    {
      // The client can reconstruct this tail with the rest of the delta or
      // use the still-pinned full snapshot when its own baseline changed.
      let first_line =
        std::mem::replace(&mut pinned.manifest.first_line, pinned.manifest.total_lines);
      Some((first_line, std::mem::take(&mut history.lines)))
    } else {
      None
    };
    let mut message = ServerMessage::Checkpoint {
      checkpoint,
      history: Box::new(history),
      history_manifest: pinned_history
        .as_ref()
        .map(|history| Box::new(history.manifest.clone())),
      history_gap: snapshot.history_gap,
    };
    let mut written = write_before_deadline(writer, &message, self.deadline).await;
    if matches!(
      written,
      Err(ConnectionError::Codec(CodecError::FrameTooLarge { .. }))
    ) && let Some((first_line, lines)) = inline
      && let Some(pinned) = &mut pinned_history
      && let ServerMessage::Checkpoint {
        history,
        history_manifest,
        ..
      } = &mut message
    {
      // An oversize frame is rejected before writing its length prefix, so it
      // is safe to retry the original full-history checkpoint on this stream.
      pinned.manifest.first_line = first_line;
      pinned.manifest.delta = None;
      pinned.delta_literals = Vec::new();
      history.lines = lines;
      *history_manifest = Some(Box::new(pinned.manifest.clone()));
      written = write_before_deadline(writer, &message, self.deadline).await;
    }
    if written?.is_none() {
      return Ok(false);
    }
    traffic::record_checkpoint(reason);
    self.attachment.pinned_history = pinned_history;
    // The new manifest invalidates the previous transfer. Do not let an
    // obsolete queued request occupy the new snapshot's single page slot.
    self.attachment.pending_history = None;
    self.attachment.sent_sequence = sequence;
    self.attachment.applied_sequence = None;
    if self.state_delivery.is_some() {
      self.state_delivery = Some(StateDelivery::new(
        self
          .session
          .delivery_screen(sequence, snapshot.checkpoint_geometry_revision),
      ));
    }
    self.next_small_output_at = Instant::now();
    self.attachment.checkpoint_geometry_revision = snapshot.checkpoint_geometry_revision;
    Ok(true)
  }

  async fn process_session_event(
    &mut self,
    writer: &mut OwnedWriteHalf,
    event: Result<SessionEvent, broadcast::error::RecvError>,
  ) -> Result<bool, ConnectionError> {
    match event {
      Ok(SessionEvent::Output) => self.send_available_output(writer).await,
      Ok(SessionEvent::PtyGeometryChanged {
        terminal_size,
        observed_sequence,
        geometry_revision,
      }) => {
        self
          .process_geometry_change(writer, terminal_size, observed_sequence, geometry_revision)
          .await
      }
      Ok(SessionEvent::Ended { exit_code }) => {
        // The PTY reader publishes every byte before Ended. Retain its stable
        // final boundary while flow control waits for presentation credit.
        self.pending_session_end = Some(PendingSessionEnd {
          exit_code,
          final_sequence: self.session.info().next_sequence,
        });
        self.send_available_output(writer).await
      }
      Err(broadcast::error::RecvError::Lagged(_)) => {
        if !self.send_available_output(writer).await? {
          return Ok(false);
        }
        let shell_state = self.session.shell_state_for_attachment(
          &self.attachment_id,
          self.attachment.request_command_line,
          self.attachment.request_running_command,
        );
        if write_shell_state_snapshot(
          writer,
          shell_state,
          &mut self.attachment,
          true,
          self.deadline,
        )
        .await?
        .is_none()
        {
          return Ok(false);
        }
        Ok(true)
      }
      Err(broadcast::error::RecvError::Closed) => Ok(false),
    }
  }

  async fn process_geometry_change(
    &mut self,
    writer: &mut OwnedWriteHalf,
    terminal_size: ctmux_proto::TerminalSize,
    observed_sequence: u64,
    geometry_revision: u64,
  ) -> Result<bool, ConnectionError> {
    if geometry_event_is_stale(
      self.attachment.checkpoint_geometry_revision,
      self.attachment.sent_sequence,
      observed_sequence,
      geometry_revision,
    ) {
      return Ok(true);
    }

    // `Terminal::resize` serializes this event with output publication, so a
    // live attachment can only see it at its next raw-output offset. Treat an
    // impossible gap as a recovery boundary instead of allowing a renderer to
    // resize ahead of unrendered raw output.
    if observed_sequence > self.attachment.sent_sequence {
      return self.send_available_output(writer).await;
    }

    // Reflow may pull remote scrollback into the live grid. A renderer with
    // only a recent tail cannot reproduce this by resizing its local grid.
    let _ = terminal_size;
    self.send_available_output(writer).await
  }

  async fn process_shell_state_update(
    &mut self,
    writer: &mut OwnedWriteHalf,
    changed: Result<(), watch::error::RecvError>,
  ) -> Result<bool, ConnectionError> {
    if changed.is_err() {
      return Ok(false);
    }
    let shell_state = self
      .attachment
      .shell_state_updates
      .borrow_and_update()
      .clone();
    if shell_state.revision <= self.attachment.shell_state_revision {
      return Ok(true);
    }
    let shell_state = shell_state_for_attachment(
      shell_state,
      self.attachment.request_command_line && self.session.owns_input_lease(&self.attachment_id),
      self.attachment.request_running_command && self.session.owns_input_lease(&self.attachment_id),
    );
    write_shell_state_snapshot(
      writer,
      shell_state,
      &mut self.attachment,
      false,
      self.deadline,
    )
    .await
    .map(|written| written.is_some())
  }
}

async fn write_shell_state_snapshot<W>(
  writer: &mut W,
  shell_state: ShellState,
  attachment: &mut LiveAttachment,
  force: bool,
  deadline: Instant,
) -> Result<Option<()>, ConnectionError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  let last_revision = &mut attachment.shell_state_revision;
  if !force && shell_state.revision <= *last_revision {
    return Ok(Some(()));
  }
  *last_revision = (*last_revision).max(shell_state.revision);
  write_before_deadline(
    writer,
    &ServerMessage::ShellStateChanged {
      state: shell_state_for_contract(shell_state, attachment.protocol_version),
    },
    deadline,
  )
  .await
}

async fn write_before_deadline<W>(
  writer: &mut W,
  message: &ServerMessage,
  deadline: Instant,
) -> Result<Option<()>, ConnectionError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  match timeout_at(deadline, write_data_frame(writer, message)).await {
    Ok(result) => {
      result?;
      Ok(Some(()))
    }
    Err(_) => Ok(None),
  }
}

async fn write_server_before_deadline<W>(
  writer: &mut W,
  message: &ServerMessage,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  compression: HistoryCompression,
  deadline: Instant,
) -> Result<Option<()>, ConnectionError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  timeout_at(
    deadline,
    write_negotiated_frame(writer, message, protocol_version, compression),
  )
  .await
  .ok()
  .transpose()
  .map_err(ConnectionError::from)
}

async fn send_attached<W>(
  writer: &mut W,
  snapshot: AttachSnapshot,
  client_terminal_size: ctmux_proto::TerminalSize,
  attachment_leases: ctmux_core::AttachmentLeases,
  attachment_token: String,
  shell_state: ShellState,
  history_manifest: Option<TerminalHistoryManifest>,
) -> Result<(), ConnectionError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  let terminal_size_mismatch = snapshot.session.terminal_size != client_terminal_size;
  let includes_checkpoint = snapshot.checkpoint.is_some();
  write_data_frame(
    writer,
    &ServerMessage::Attached {
      attachment_token,
      session: snapshot.session,
      earliest_sequence: snapshot.journal.earliest_sequence,
      next_sequence: snapshot.journal.next_sequence,
      replay_from: snapshot.journal.replay_from,
      history_gap: snapshot.history_gap,
      checkpoint: snapshot.checkpoint,
      history: snapshot.history.map(Box::new),
      history_manifest: history_manifest.map(Box::new),
      terminal_size_mismatch,
      input_lease: attachment_leases.input,
      layout_lease: attachment_leases.layout,
      shell_state,
    },
  )
  .await?;
  if includes_checkpoint {
    traffic::record_checkpoint(CheckpointReason::InitialAttach);
  }
  Ok(())
}

fn shell_state_for_attachment(
  shell_state: ShellState,
  may_view_command_line: bool,
  may_view_running_command: bool,
) -> ShellState {
  shell_state.filtered_for_visibility(may_view_command_line, may_view_running_command)
}

async fn process_attach_mutation(
  session: Arc<Terminal>,
  attachment_id: &str,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  mutation: ClientMessage,
  permit: MutationPermit,
) -> Result<ControlEffect, ConnectionError> {
  let result = match mutation {
    ClientMessage::Input { data } => {
      let attachment_id = attachment_id.to_owned();
      let revision = ctmux_proto::supports_input_handoff(protocol_version).then_some(0);
      permit
        .run_blocking(move || session.write_input_for_lease(&attachment_id, revision, &data, false))
        .await?
    }
    ClientMessage::InputForLease {
      revision,
      data,
      terminal_reply,
    } => {
      let attachment_id = attachment_id.to_owned();
      permit
        .run_blocking(move || {
          session.write_input_for_lease(&attachment_id, Some(revision), &data, terminal_reply)
        })
        .await?
    }
    ClientMessage::Resize { terminal_size } => {
      let attachment_id = attachment_id.to_owned();
      permit
        .run_blocking(move || session.resize(&attachment_id, terminal_size))
        .await?
    }
    ClientMessage::SetViewZoom { terminal_id } => {
      if !ctmux_proto::supports_view_zoom(protocol_version) {
        return Ok(ControlEffect::invalid("view zoom requires contract 1.1.15"));
      }
      let attachment_id = attachment_id.to_owned();
      let result = permit
        .run_blocking(move || session.set_view_zoom(&attachment_id, terminal_id))
        .await?;
      return Ok(match result {
        Ok(view) => ControlEffect::reply(ServerMessage::ViewSnapshot {
          view: view_for_contract(view, protocol_version),
        }),
        Err(error) => ControlEffect::rejected(&error),
      });
    }
    request @ (ClientMessage::ResizePane { .. } | ClientMessage::ResizeDivider { .. }) => {
      return process_pane_resize(session, attachment_id, protocol_version, request, permit).await;
    }
    request @ (ClientMessage::SwapPane { .. } | ClientMessage::BreakPane { .. }) => {
      return process_pane_move(session, attachment_id, protocol_version, request, permit).await;
    }
    _ => unreachable!("only attached mutating requests reach this handler"),
  };
  Ok(match result {
    Ok(()) => ControlEffect::Continue,
    Err(error) => ControlEffect::rejected(&error),
  })
}

struct PaneResizeRequest {
  request_id: String,
  action: PaneResizeAction,
}

enum PaneResizeAction {
  Pane {
    terminal_id: String,
    direction: ctmux_proto::ResizeDirection,
    amount: u16,
  },
  Divider(ctmux_proto::DividerResize),
}

async fn process_pane_resize(
  session: Arc<Terminal>,
  attachment_id: &str,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  request: ClientMessage,
  permit: MutationPermit,
) -> Result<ControlEffect, ConnectionError> {
  let request = match request {
    ClientMessage::ResizePane {
      request_id,
      terminal_id,
      direction,
      amount,
    } => PaneResizeRequest {
      request_id,
      action: PaneResizeAction::Pane {
        terminal_id,
        direction,
        amount,
      },
    },
    ClientMessage::ResizeDivider {
      request_id,
      divider,
    } => PaneResizeRequest {
      request_id,
      action: PaneResizeAction::Divider(divider),
    },
    _ => {
      return Ok(ControlEffect::invalid("expected pane or divider resize"));
    }
  };
  if !ctmux_proto::supports_pane_resize(protocol_version) {
    return Ok(ControlEffect::invalid(
      "pane resize requires contract 1.1.16",
    ));
  }
  let outcome = if matches!(&request.action, PaneResizeAction::Divider(_))
    && !ctmux_proto::supports_divider_resize(protocol_version)
  {
    drop(permit);
    ctmux_proto::PaneResizeOutcome::Rejected {
      code: ErrorCode::InvalidRequest,
      message: "divider resize requires contract 1.1.17".into(),
    }
  } else if request.request_id.is_empty()
    || request.request_id.len() > ctmux_proto::MAX_PANE_RESIZE_REQUEST_ID_BYTES
  {
    drop(permit);
    ctmux_proto::PaneResizeOutcome::Rejected {
      code: ErrorCode::InvalidRequest,
      message: "pane resize request_id must contain 1 to 256 bytes".into(),
    }
  } else {
    let attachment_id = attachment_id.to_owned();
    let result = permit
      .run_blocking(move || match request.action {
        PaneResizeAction::Pane {
          terminal_id,
          direction,
          amount,
        } => session.resize_pane(&attachment_id, &terminal_id, direction, amount),
        PaneResizeAction::Divider(divider) => session.resize_divider(&attachment_id, &divider),
      })
      .await?;
    match result {
      Ok(view) => ctmux_proto::PaneResizeOutcome::Applied {
        view: Box::new(view_for_contract(view, protocol_version)),
      },
      Err(error) => ctmux_proto::PaneResizeOutcome::Rejected {
        code: control_error_code(&error),
        message: error.to_string(),
      },
    }
  };
  Ok(ControlEffect::reply(ServerMessage::PaneResizeResult {
    request_id: request.request_id,
    outcome,
  }))
}

enum PaneMoveAction {
  Swap { previous: bool },
  Break { name: Option<String> },
}

async fn process_pane_move(
  session: Arc<Terminal>,
  attachment_id: &str,
  protocol_version: ctl_core::protocol::ProtocolVersion,
  request: ClientMessage,
  permit: MutationPermit,
) -> Result<ControlEffect, ConnectionError> {
  let (request_id, target, action) = match request {
    ClientMessage::SwapPane {
      request_id,
      target,
      previous,
    } => (request_id, target, PaneMoveAction::Swap { previous }),
    ClientMessage::BreakPane {
      request_id,
      target,
      name,
    } => (request_id, target, PaneMoveAction::Break { name }),
    _ => {
      return Ok(ControlEffect::invalid("expected pane move"));
    }
  };
  if !ctmux_proto::supports_pane_moves(protocol_version) {
    return Ok(ControlEffect::invalid("pane moves require contract 1.1.19"));
  }
  let outcome =
    if request_id.is_empty() || request_id.len() > ctmux_proto::MAX_PANE_MOVE_REQUEST_ID_BYTES {
      drop(permit);
      ctmux_proto::PaneMoveOutcome::Rejected {
        code: ErrorCode::InvalidRequest,
        message: "pane move request_id must contain 1 to 256 bytes".into(),
      }
    } else {
      let attachment_id = attachment_id.to_owned();
      let result =
        permit
          .run_blocking(move || match action {
            PaneMoveAction::Swap { previous } => session
              .swap_pane(&attachment_id, &target, previous)
              .map(|view| ctmux_proto::PaneMoveOutcome::Swapped {
                view: Box::new(view_for_contract(view, protocol_version)),
              })
              .map_err(PaneMoveError::from),
            PaneMoveAction::Break { name } => session
              .break_pane(&attachment_id, &target, name)
              .map(
                |(view, source_view)| ctmux_proto::PaneMoveOutcome::Promoted {
                  view: Box::new(view_for_contract(view, protocol_version)),
                  source_view: Box::new(view_for_contract(source_view, protocol_version)),
                },
              ),
          })
          .await?;
      match result {
        Ok(outcome) => outcome,
        Err(error) => ctmux_proto::PaneMoveOutcome::Rejected {
          code: match &error {
            PaneMoveError::Control(error) => control_error_code(error),
            PaneMoveError::Manager(error) => session_manager_error_code(error),
          },
          message: error.to_string(),
        },
      }
    };
  Ok(ControlEffect::reply(ServerMessage::PaneMoveResult {
    request_id,
    outcome,
  }))
}

fn initial_attachment_delivery_deadline() -> Instant {
  Instant::now() + INITIAL_ATTACHMENT_DELIVERY_TIMEOUT
}

fn output_frame_charge(data_len: usize, presentation_window_bytes: u64) -> u64 {
  let minimum_charge = presentation_window_bytes.min(MIN_OUTPUT_FRAME_CHARGE_BYTES);
  u64::try_from(data_len)
    .unwrap_or(u64::MAX)
    .max(minimum_charge)
}

fn geometry_event_is_stale(
  checkpoint_geometry_revision: Option<u64>,
  sent_sequence: u64,
  observed_sequence: u64,
  geometry_revision: u64,
) -> bool {
  checkpoint_geometry_revision
    .is_some_and(|checkpoint_revision| geometry_revision <= checkpoint_revision)
    || observed_sequence < sent_sequence
}

async fn send_session_manager_error(
  stream: &mut Stream,
  error: &SessionManagerError,
) -> Result<(), CodecError> {
  send_error(
    stream,
    session_manager_error_code(error),
    &error.to_string(),
  )
  .await
}

fn session_manager_error_code(error: &SessionManagerError) -> ErrorCode {
  match error {
    SessionManagerError::InvalidView(_) => ErrorCode::InvalidRequest,
    SessionManagerError::InvalidName { .. } => ErrorCode::InvalidSessionName,
    SessionManagerError::AlreadyExists { .. } => ErrorCode::SessionAlreadyExists,
    SessionManagerError::InputLeaseHeld => ErrorCode::InputLeaseHeld,
    SessionManagerError::NotFound { .. }
    | SessionManagerError::PaneUnavailable
    | SessionManagerError::PaneUndoUnavailable => ErrorCode::SessionNotFound,
    #[cfg(unix)]
    SessionManagerError::ShellReporter(_) => ErrorCode::Internal,
    SessionManagerError::Pty(_)
    | SessionManagerError::PaneWrite(_)
    | SessionManagerError::Spawn(_)
    | SessionManagerError::ReaderThread(_)
    | SessionManagerError::WaiterThread(_) => ErrorCode::Internal,
  }
}

async fn send_journal_error(stream: &mut Stream, error: &JournalError) -> Result<(), CodecError> {
  let code = match error {
    JournalError::SequenceAhead { .. } => ErrorCode::SequenceAhead,
  };
  send_error(stream, code, &error.to_string()).await
}

async fn send_control_error<W>(
  writer: &mut W,
  error: &SessionControlError,
) -> Result<(), CodecError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  let code = control_error_code(error);
  send_error(writer, code, &error.to_string()).await
}

fn control_error_code(error: &SessionControlError) -> ErrorCode {
  match error {
    SessionControlError::InvalidView(_) | SessionControlError::StaleInput => {
      ErrorCode::InvalidRequest
    }
    SessionControlError::InputLeaseRequired => ErrorCode::InputLeaseRequired,
    SessionControlError::LayoutLeaseRequired => ErrorCode::LayoutLeaseRequired,
    SessionControlError::Io(_) | SessionControlError::Pty(_) => ErrorCode::Internal,
  }
}

async fn send_error<W>(writer: &mut W, code: ErrorCode, message: &str) -> Result<(), CodecError>
where
  W: tokio::io::AsyncWrite + Unpin,
{
  write_data_frame(
    writer,
    &ServerMessage::Error {
      code,
      message: message.into(),
    },
  )
  .await
}

#[derive(Debug, Error)]
enum ConnectionError {
  #[error("history snapshot I/O failed: {0}")]
  History(#[from] io::Error),
  #[error(transparent)]
  Codec(#[from] CodecError),
  #[error(transparent)]
  LocalControl(#[from] ctmux_ipc::LocalControlCodecError),
  #[error("local-control request timed out")]
  LocalControlTimeout,
  #[error(transparent)]
  Journal(#[from] JournalError),
  #[error(transparent)]
  Control(#[from] SessionControlError),
  #[error("blocking daemon task failed: {0}")]
  Task(#[from] tokio::task::JoinError),
}

impl ConnectionError {
  fn diagnostic_code(&self) -> &'static str {
    match self {
      Self::History(_) => "history_io_failed",
      Self::Codec(_) => "session_protocol_failed",
      Self::LocalControl(_) => "control_protocol_failed",
      Self::LocalControlTimeout => "control_request_timeout",
      Self::Journal(_) => "terminal_journal_failed",
      Self::Control(_) => "terminal_control_failed",
      Self::Task(_) => "daemon_worker_failed",
    }
  }
}

#[derive(Default)]
struct ConnectionTracker {
  active: AtomicUsize,
  changed: Arc<Notify>,
  data: AtomicUsize,
  data_changed: Notify,
  traffic: Arc<traffic::Counters>,
}

impl ConnectionTracker {
  fn open(self: &Arc<Self>) -> ConnectionGuard {
    self.active.fetch_add(1, Ordering::AcqRel);
    self.changed.notify_one();
    ConnectionGuard {
      tracker: Arc::clone(self),
      data: false,
    }
  }

  fn open_data(self: &Arc<Self>) -> ConnectionGuard {
    let mut guard = self.open();
    self.data.fetch_add(1, Ordering::AcqRel);
    guard.data = true;
    guard
  }

  async fn wait_for_data_disconnect(&self) {
    while self.data.load(Ordering::Acquire) != 0 {
      self.data_changed.notified().await;
    }
  }

  fn count(&self) -> usize {
    self.active.load(Ordering::Acquire)
  }

  async fn changed(&self) {
    self.changed.notified().await;
  }
}

struct ConnectionGuard {
  tracker: Arc<ConnectionTracker>,
  data: bool,
}

struct AttachmentGuard {
  session: Arc<Terminal>,
  attachment_token: String,
  generation: u64,
  reconnect_grace: Duration,
  preserve_on_drop: bool,
  active: bool,
}

impl AttachmentGuard {
  fn close(&mut self) {
    // Close the logical attachment even when the reply cannot reach the client.
    if self.active {
      self
        .session
        .close_attachment(&self.attachment_token, self.generation);
      self.active = false;
    }
  }
}

impl Drop for AttachmentGuard {
  fn drop(&mut self) {
    if !self.active {
      return;
    }
    if !self.preserve_on_drop {
      self
        .session
        .close_attachment(&self.attachment_token, self.generation);
      return;
    }
    self.session.suspend_attachment(
      &self.attachment_token,
      self.generation,
      self.reconnect_grace,
    );
  }
}

impl Drop for ConnectionGuard {
  fn drop(&mut self) {
    if self.data {
      self.tracker.data.fetch_sub(1, Ordering::AcqRel);
      self.tracker.data_changed.notify_one();
    }
    self.tracker.active.fetch_sub(1, Ordering::AcqRel);
    self.tracker.changed.notify_one();
  }
}

#[cfg(unix)]
struct SocketGuard {
  path: PathBuf,
  device: u64,
  inode: u64,
}

#[cfg(unix)]
struct EndpointStartupLock {
  #[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(dead_code, reason = "owns the lifetime of the file lock")
  )]
  file: std::fs::File,
}

#[cfg(unix)]
impl EndpointStartupLock {
  fn acquire(socket_path: &Path) -> io::Result<Self> {
    Self::acquire_with(socket_path, rustix::fs::FlockOperation::LockExclusive)
  }

  fn acquire_with(socket_path: &Path, operation: rustix::fs::FlockOperation) -> io::Result<Self> {
    use rustix::fs::{CWD, Mode, OFlags, fchmod, flock, openat};

    let path = endpoint_startup_lock_path(socket_path);
    let file = std::fs::File::from(openat(
      CWD,
      &path,
      OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::RDWR,
      Mode::RUSR | Mode::WUSR,
    )?);
    flock(&file, operation)?;
    fchmod(&file, Mode::RUSR | Mode::WUSR)?;
    Ok(Self { file })
  }
}

#[cfg(unix)]
fn endpoint_startup_lock_path(socket_path: &Path) -> PathBuf {
  let mut path = socket_path.as_os_str().to_os_string();
  path.push(".lock");
  path.into()
}

#[cfg(unix)]
impl SocketGuard {
  fn new(path: PathBuf) -> io::Result<Self> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(&path)?;
    Ok(Self {
      path,
      device: metadata.dev(),
      inode: metadata.ino(),
    })
  }
}

#[cfg(unix)]
impl Drop for SocketGuard {
  fn drop(&mut self) {
    use std::os::unix::fs::MetadataExt;

    if let Ok(metadata) = std::fs::symlink_metadata(&self.path)
      && metadata.dev() == self.device
      && metadata.ino() == self.inode
    {
      let _ignored = std::fs::remove_file(&self.path);
    }
  }
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use ctmux_core::JournalBounds;
  use ctmux_proto::{
    LeaseStatus, MAX_HISTORY_PAGE_BYTES, SessionStatus, TerminalHistoryRow, normalize_history_rows,
    read_frame,
  };
  use sha2::{Digest, Sha256};
  use tokio::time::timeout;

  #[test]
  fn old_view_contracts_get_a_complete_grid_or_a_single_fallback_member() {
    use ctmux_proto::{CONTRACT_V1_5_31, TerminalInfo, TerminalSize, ViewInfo, ViewLayout};
    let size = TerminalSize::default();
    for id in [Some("grid"), None] {
      let layout = ViewLayout::Layers {
        tiled: id.map(|id| {
          Box::new(ViewLayout::Terminal {
            terminal_id: id.into(),
          })
        }),
        floating: vec![],
        detached: vec!["parked".into()],
      };
      let view = ViewInfo {
        session_name: "session".into(),
        session_id: "root".into(),
        view_id: "view".into(),
        revision: 3,
        zoomed_terminal_id: None,
        canvas_size: size.clone(),
        terminals: id
          .into_iter()
          .chain(["parked"])
          .map(|id| TerminalInfo {
            terminal_id: id.into(),
            name: id.into(),
            terminal_size: size.clone(),
            next_sequence: 0,
            created_at_ms: 0,
          })
          .collect(),
        panes: layout.pane_geometry(&size).unwrap(),
        layout,
      };
      assert_eq!(view_for_contract(view.clone(), PROTOCOL_VERSION), view);
      let projected = view_for_contract(view, CONTRACT_V1_5_31);
      assert_eq!(projected.terminals.len(), 1);
      assert_eq!(projected.panes.len(), 1);
      assert_eq!(projected.panes[0].terminal_id, id.unwrap_or("parked"));
      assert!(matches!(projected.layout, ViewLayout::Terminal { .. }));
    }
  }

  fn history_fixture(rows: &[TerminalHistoryRow]) -> TerminalHistorySnapshot {
    let lines = normalize_history_rows(rows);
    TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: 1,
      sequence: 42,
      generation: 3,
      revision: 7,
      retained_bytes: lines.iter().map(|line| (line.len() + 1) as u64).sum(),
      truncated: false,
      lines,
    }
  }

  #[test]
  fn historical_contracts_project_keyboard_modes_and_styled_history() {
    let prefix = b"\x1b[>4;2m";
    // The same bytes inside an OSC string or a pending CSI are application
    // state, not the daemon's preamble, and must survive the projection.
    let legacy = b"\x1b[?2004h\x1b]0;\x1b[>4;2m\x07\x1b[>4;";
    let payload = [prefix.as_slice(), legacy.as_slice()].concat();
    let mut terminal = avt::Vt::new(8, 1);
    terminal.feed_str("\x1b[31mred");
    let rows = vec![ctmux_core::history::capture_row(terminal.line(0), false)];
    let base = AttachSnapshot {
      session: ctmux_proto::SessionInfo {
        view_id: "view".into(),
        terminal_id: "terminal".into(),
        session_id: "session".into(),
        name: "work".into(),
        status: SessionStatus::Running,
        created_at_ms: 0,
        next_sequence: 42,
        terminal_size: ctmux_proto::TerminalSize::default(),
      },
      checkpoint: Some(ctmux_proto::TerminalCheckpoint {
        format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 42,
        terminal_size: ctmux_proto::TerminalSize::default(),
        payload: payload.clone(),
        input_prefix: vec![0xe2],
      }),
      checkpoint_keyboard_prefix_bytes: prefix.len(),
      checkpoint_geometry_revision: Some(3),
      journal: JournalBounds {
        earliest_sequence: 0,
        next_sequence: 42,
        replay_from: 42,
        history_gap: false,
      },
      history_gap: false,
      history: Some(history_fixture(&rows)),
      history_rows: Some(Arc::new(PhysicalHistory::new(rows.clone()))),
      scrollback_limit: 2_000,
      shell_state: ShellState::default(),
    };
    for &version in ctmux_proto::SUPPORTED_PROTOCOL_VERSIONS {
      let mut snapshot = base.clone();
      let pinned = pin_snapshot_history(&mut snapshot, version, None).unwrap();
      if version == ctmux_proto::CONTRACT_V1_0_13 {
        assert!(pinned.is_none());
        assert_eq!(snapshot.history.as_ref().unwrap().lines, ["red"]);
      } else {
        let pinned = pinned.unwrap();
        let decoded: TerminalHistoryRow = serde_json::from_slice(&pinned.data).unwrap();
        assert_eq!(decoded.text, rows[0].text);
        assert_eq!(
          !decoded.styles.is_empty(),
          ctmux_proto::supports_styled_history(version),
          "contract {version}"
        );
      }
      project_checkpoint_for_contract(&mut snapshot, version);
      let checkpoint = snapshot.checkpoint.unwrap();
      assert_eq!(
        checkpoint.payload,
        if ctmux_proto::supports_extended_keys(version) {
          payload.as_slice()
        } else {
          legacy.as_slice()
        },
        "contract {version}"
      );
      assert_eq!(checkpoint.input_prefix, [0xe2]);
      assert_eq!(checkpoint.sequence, 42);
    }
  }

  #[test]
  fn cached_history_body_keeps_transfer_metadata_and_progress_independent() {
    for rows in [
      Vec::new(),
      vec![TerminalHistoryRow {
        text: "unchanged".into(),
        wrapped: false,
        styles: Vec::new(),
      }],
    ] {
      let physical = PhysicalHistory::new(rows.clone());
      let original_history = history_fixture(&rows);
      let (mut old, _) =
        PinnedHistory::new(&original_history, &physical, 10_000, true, None).unwrap();
      let mut new_history = original_history.clone();
      new_history.sequence += 1;
      new_history.generation += 1;
      new_history.revision += 1;
      new_history.truncated = true;
      let (new, _) = PinnedHistory::new(&new_history, &physical, 250, true, None).unwrap();
      assert!(Arc::ptr_eq(&old.data, &new.data));
      assert_eq!(old.manifest.content_hash, new.manifest.content_hash);
      assert_ne!(old.manifest.snapshot_id, new.manifest.snapshot_id);
      assert_eq!(new.manifest.sequence, new_history.sequence);
      assert_eq!(new.manifest.generation, new_history.generation);
      assert_eq!(new.manifest.revision, new_history.revision);
      assert!(new.manifest.truncated);
      assert_eq!(new.manifest.scrollback_limit, 250);
      old
        .page(
          &HistoryRequest {
            snapshot_id: old.manifest.snapshot_id.clone(),
            baseline_hash: None,
            compression: HistoryCompression::None,
            offset: 0,
            max_bytes: 5,
          },
          MAX_HISTORY_PAGE_BYTES,
        )
        .unwrap();
      assert_eq!(new.served_end, 0);
      old.last_access = Instant::now() - HISTORY_SNAPSHOT_IDLE_TTL;
      assert!(old.expired());
      assert!(!new.expired());
    }
  }

  #[test]
  fn bounded_history_reuses_verified_rows_between_two_moving_edges() {
    let rows: Vec<_> = (0..10_020)
      .map(|index| TerminalHistoryRow {
        text: format!("{index:060}"),
        wrapped: false,
        styles: vec![],
      })
      .collect();
    let initial = PhysicalHistory::new(rows[..10_000].to_vec());
    let (mut short, recent) =
      PinnedHistory::new(&history_fixture(&initial), &initial, 10_000, true, Some(64)).unwrap();
    assert_eq!(
      (short.manifest.total_rows, short.manifest.deferred_rows),
      (64, 9_936)
    );
    assert_eq!(recent.lines.len(), 16);
    assert_eq!(short.manifest.first_line, 48);
    assert_eq!(recent.lines[0], rows[9_984].text);
    assert!(serde_json::to_vec(&recent.lines).unwrap().len() <= MAX_WINDOW_PREVIEW_BYTES);
    assert!(!short.manifest.truncated && !recent.truncated);
    let id = short.manifest.snapshot_id.clone();
    let hash = short.manifest.content_hash.clone();
    let baseline = short.acknowledge(&id, &hash).unwrap();
    assert!(short.complete());

    for shift in [0, 20] {
      let moved = PhysicalHistory::new(rows[shift..shift + 10_000].to_vec());
      let mut history = history_fixture(&moved);
      history.truncated = shift != 0;
      let (mut grown, _) = PinnedHistory::new(&history, &moved, 10_000, true, Some(256)).unwrap();
      grown.offer_delta(&baseline);
      let delta = grown.manifest.delta.as_ref().unwrap();
      assert_eq!(grown.manifest.deferred_rows, 9_744);
      assert_eq!(grown.manifest.truncated, shift != 0);
      assert_eq!(delta.copies.len(), 1);
      assert_eq!(delta.copies[0].bytes, short.manifest.total_bytes);
      let row_bytes = short.data.len() / 64;
      assert_eq!(
        delta.copies[0].target_offset,
        ((192 - shift) * row_bytes) as u64
      );
      assert_eq!(delta.literal_bytes, (192 * row_bytes) as u64);
      let mut reconstructed = grown.delta_literals.clone();
      let start = usize::try_from(delta.copies[0].target_offset).unwrap();
      reconstructed.splice(start..start, short.data.iter().copied());
      assert_eq!(&reconstructed, grown.data.as_ref());
    }
  }

  #[test]
  fn delta_pages_wait_for_acknowledgement_and_allow_full_fallback() {
    let row = |text: String| TerminalHistoryRow {
      text,
      wrapped: false,
      styles: Vec::new(),
    };
    let mut rows = vec![row("baseline ".repeat(128))];
    let physical = PhysicalHistory::new(rows.clone());
    let (mut old, _) =
      PinnedHistory::new(&history_fixture(&rows), &physical, 10_000, true, None).unwrap();
    let old_id = old.manifest.snapshot_id.clone();
    let old_hash = old.manifest.content_hash.clone();
    assert!(old.acknowledge(&old_id, "stale hash").is_none());
    assert!(!old.complete());
    let baseline = old.acknowledge(&old_id, &old_hash).unwrap();
    assert!(old.complete());
    assert_eq!(old.served_prefix(), 0);

    rows.push(row("appended".into()));
    let physical = PhysicalHistory::new(rows.clone());
    let (mut new, _) =
      PinnedHistory::new(&history_fixture(&rows), &physical, 10_000, true, None).unwrap();
    new.offer_delta(&baseline);
    let mut request = HistoryRequest {
      snapshot_id: new.manifest.snapshot_id.clone(),
      baseline_hash: Some("stale hash".into()),
      compression: HistoryCompression::None,
      offset: 0,
      max_bytes: MAX_HISTORY_PAGE_BYTES as u64,
    };
    assert!(matches!(
      new.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap(),
      ServerMessage::HistoryDeltaUnavailable { snapshot_id } if snapshot_id == request.snapshot_id
    ));
    request.baseline_hash = Some(old_hash);
    let expected_literals = new.data[baseline.data.len()..].to_vec();
    assert!(matches!(
      new.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap(),
      ServerMessage::HistoryPage { data, offset: 0, next_offset: None, .. } if data == expected_literals
    ));
    assert_eq!(new.served_prefix(), 0);
    assert!(!new.complete());
    let new_hash = new.manifest.content_hash.clone();
    assert!(new.acknowledge(&old_id, &new_hash).is_none());
    assert!(new.acknowledge(&request.snapshot_id, &new_hash).is_some());
    assert!(new.complete());
    request.baseline_hash = None;
    assert!(matches!(
      new.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap(),
      ServerMessage::HistoryPage { data, offset: 0, next_offset: None, .. } if data == *new.data
    ));
  }

  #[test]
  fn styled_history_is_negotiated_and_dense_colors_keep_a_bounded_recent_window() {
    use ctmux_proto::{TerminalColor, TerminalHistoryStyleSpan, TerminalStyle};
    let style = TerminalStyle {
      foreground: Some(TerminalColor::Rgb {
        red: 255,
        green: 128,
        blue: 64,
      }),
      background: Some(TerminalColor::Rgb {
        red: 64,
        green: 128,
        blue: 255,
      }),
      bold: true,
      italic: true,
      underline: true,
      strikethrough: true,
      blink: true,
      inverse: true,
      ..TerminalStyle::default()
    };
    let row = TerminalHistoryRow {
      text: "x".repeat(4096),
      wrapped: false,
      styles: (0..4096)
        .map(|start| TerminalHistoryStyleSpan {
          start,
          length: 1,
          style,
        })
        .collect(),
    };
    let row_bytes = serde_json::to_vec(&row).unwrap().len() + 1;
    let limit = 16 * 1024 * 1024;
    let rows = vec![row; limit / row_bytes + 2];
    let physical = PhysicalHistory::new(rows.clone());
    let history = history_fixture(&rows);
    for &version in &ctmux_proto::SUPPORTED_PROTOCOL_VERSIONS[1..] {
      let styled = ctmux_proto::supports_styled_history(version);
      let (pinned, recent) = PinnedHistory::new(&history, &physical, 10_000, styled, None).unwrap();
      assert_eq!(pinned.manifest.total_bytes, pinned.data.len() as u64);
      assert!(pinned.data.len() <= limit);
      let decoded: Vec<TerminalHistoryRow> = pinned
        .data
        .split(|byte| *byte == b'\n')
        .filter(|record| !record.is_empty())
        .map(|record| serde_json::from_slice(record).unwrap())
        .collect();
      assert_eq!(pinned.manifest.total_rows, decoded.len() as u64);
      assert_eq!(pinned.manifest.total_lines, decoded.len() as u64);
      assert_eq!(
        pinned.manifest.first_line + recent.lines.len() as u64,
        pinned.manifest.total_lines
      );
      assert_eq!(pinned.manifest.truncated, styled);
      assert_eq!(recent.truncated, styled);
      if styled {
        assert_eq!(decoded, rows[rows.len() - limit / row_bytes..]);
      } else {
        assert_eq!(decoded.len(), rows.len());
        assert!(decoded.iter().all(|row| row.styles.is_empty()));
        assert!(!String::from_utf8_lossy(&pinned.data).contains("styles"));
      }
    }
  }

  #[test]
  fn history_pages_are_byte_bounded_and_preserve_long_unicode_wrapped_rows() {
    let rows = vec![
      TerminalHistoryRow {
        text: "界\"".repeat(20_000),
        wrapped: true,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "tail   ".into(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "partial".into(),
        wrapped: true,
        styles: Vec::new(),
      },
    ];
    let physical = PhysicalHistory::new(rows.clone());
    let (mut pinned, recent) =
      PinnedHistory::new(&history_fixture(&rows), &physical, 10_000, true, None).unwrap();
    assert_eq!(pinned.manifest.total_rows, 3);
    assert_eq!(pinned.manifest.total_lines, 1);
    assert!(
      recent.lines.is_empty(),
      "a huge recent line must not block the screen frame"
    );
    for version in [ctmux_proto::CONTRACT_V1_3_23, PROTOCOL_VERSION] {
      let page_limit = history_page_bytes(version);
      let mut data = Vec::new();
      let mut offset = 0;
      pinned.served_end = 0;
      loop {
        let request = HistoryRequest {
          snapshot_id: pinned.manifest.snapshot_id.clone(),
          baseline_hash: None,
          compression: HistoryCompression::None,
          offset,
          max_bytes: u64::MAX,
        };
        let ServerMessage::HistoryPage {
          offset: actual,
          data: page,
          next_offset,
          ..
        } = pinned.page(&request, page_limit).unwrap()
        else {
          panic!("expected history page")
        };
        assert_eq!(actual, offset);
        assert_eq!(page.len(), page_limit.min(pinned.data.len() - data.len()));
        data.extend(page);
        if let Some(next) = next_offset {
          offset = next;
        } else {
          break;
        }
      }
      assert!(pinned.complete());
      assert_eq!(data.len() as u64, pinned.manifest.total_bytes);
      assert_eq!(
        hex::encode(Sha256::digest(&data)),
        pinned.manifest.content_hash
      );
      let decoded: Vec<TerminalHistoryRow> = data
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
      assert_eq!(decoded, rows);
    }
  }

  #[test]
  fn history_snapshot_renews_idle_expiry_and_rejects_stale_ids_and_bounds() {
    let rows: Vec<_> = (0..100)
      .map(|index| TerminalHistoryRow {
        text: format!("line {index}"),
        wrapped: false,
        styles: Vec::new(),
      })
      .collect();
    let physical = PhysicalHistory::new(rows.clone());
    let (mut pinned, recent) =
      PinnedHistory::new(&history_fixture(&rows), &physical, 10_000, true, None).unwrap();
    assert_eq!(recent.lines.len(), MAX_RECENT_HISTORY_LINES);
    assert_eq!(pinned.manifest.first_line, 36);
    let mut request = HistoryRequest {
      snapshot_id: pinned.manifest.snapshot_id.clone(),
      baseline_hash: None,
      compression: HistoryCompression::None,
      offset: 0,
      max_bytes: 1,
    };
    pinned.last_access = Instant::now() - HISTORY_SNAPSHOT_IDLE_TTL / 2;
    pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap();
    assert!(pinned.last_access.elapsed() < Duration::from_secs(1));
    request.offset = pinned.manifest.total_bytes + 1;
    assert_eq!(
      pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap_err(),
      ErrorCode::InvalidRequest
    );
    request.offset = 0;
    request.max_bytes = 0;
    assert_eq!(
      pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap_err(),
      ErrorCode::InvalidRequest
    );
    request.max_bytes = 1;
    request.snapshot_id = "replaced".into();
    assert_eq!(
      pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap(),
      ServerMessage::HistorySnapshotExpired {
        snapshot_id: request.snapshot_id.clone()
      }
    );
    request.snapshot_id.clone_from(&pinned.manifest.snapshot_id);
    pinned.last_access = Instant::now() - HISTORY_SNAPSHOT_IDLE_TTL;
    assert_eq!(
      pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap(),
      ServerMessage::HistorySnapshotExpired {
        snapshot_id: request.snapshot_id.clone()
      }
    );
  }

  #[test]
  fn fetching_only_the_last_page_does_not_complete_history_drain() {
    let rows = vec![TerminalHistoryRow {
      text: "last".into(),
      wrapped: false,
      styles: Vec::new(),
    }];
    let physical = PhysicalHistory::new(rows.clone());
    let (mut pinned, _) =
      PinnedHistory::new(&history_fixture(&rows), &physical, 10_000, true, None).unwrap();
    let request = HistoryRequest {
      snapshot_id: pinned.manifest.snapshot_id.clone(),
      baseline_hash: None,
      compression: HistoryCompression::None,
      offset: pinned.manifest.total_bytes - 1,
      max_bytes: 1,
    };
    pinned.page(&request, MAX_HISTORY_PAGE_BYTES).unwrap();
    assert!(!pinned.complete());
  }

  #[test]
  fn endpoint_startup_lock_is_exclusive_and_owner_only() {
    use rustix::fs::{FlockOperation, flock};
    use std::os::unix::fs::PermissionsExt as _;

    let directory = std::env::temp_dir().join(format!("ctmux-start-lock-{}", Uuid::new_v4()));
    let cleanup = TestDirectory(directory.clone());
    let socket_path = directory.join("ctmux.sock");
    ctmux_ipc::prepare_runtime_directory(&socket_path).unwrap();

    let first = EndpointStartupLock::acquire(&socket_path).unwrap();
    let lock_path = endpoint_startup_lock_path(&socket_path);
    let second = std::fs::OpenOptions::new()
      .read(true)
      .write(true)
      .open(&lock_path)
      .unwrap();
    let error = flock(&second, FlockOperation::NonBlockingLockExclusive).unwrap_err();
    assert!(error == rustix::io::Errno::AGAIN || error == rustix::io::Errno::WOULDBLOCK);
    assert_eq!(
      std::fs::metadata(&lock_path).unwrap().permissions().mode() & 0o777,
      0o600
    );

    drop(first);
    flock(&second, FlockOperation::LockExclusive).unwrap();
    drop(second);
    drop(cleanup);
  }

  #[test]
  fn armed_local_control_request_outlasts_gui_detach_window() {
    // The GUI waits up to five seconds for detach before using its armed
    // control stream. Keep this assertion beside the endpoint timeout so a
    // future change cannot silently reintroduce the preflight/detach race.
    assert!(LOCAL_CONTROL_ARMED_REQUEST_TIMEOUT > Duration::from_secs(5));
  }

  struct TestDirectory(PathBuf);

  impl Drop for TestDirectory {
    fn drop(&mut self) {
      let _ignored = std::fs::remove_dir_all(&self.0);
    }
  }

  #[tokio::test]
  async fn initial_delivery_defers_replay_until_presentation_credit() {
    let next_sequence = 4 * 1024;
    let snapshot = AttachSnapshot {
      session: ctmux_proto::SessionInfo {
        view_id: "view-test".into(),
        terminal_id: "terminal-test".into(),
        session_id: "session-id".into(),
        name: "session".into(),
        status: SessionStatus::Running,
        created_at_ms: 0,
        next_sequence,
        terminal_size: ctmux_proto::TerminalSize::default(),
      },
      checkpoint: None,
      checkpoint_keyboard_prefix_bytes: 0,
      checkpoint_geometry_revision: None,
      journal: JournalBounds {
        earliest_sequence: 0,
        next_sequence,
        replay_from: 0,
        history_gap: false,
      },
      history_gap: false,
      history: None,
      history_rows: None,
      scrollback_limit: 10_000,
      shell_state: ShellState::default(),
    };
    let attachment_leases = ctmux_core::AttachmentLeases {
      input: LeaseStatus {
        held: true,
        owned_by_client: true,
        input_control: None,
      },
      layout: LeaseStatus {
        held: false,
        owned_by_client: false,
        input_control: None,
      },
    };
    let (mut writer, mut reader) = tokio::io::duplex(128);
    let delivery = tokio::spawn(async move {
      timeout_at(
        initial_attachment_delivery_deadline(),
        send_attached(
          &mut writer,
          snapshot,
          ctmux_proto::TerminalSize::default(),
          attachment_leases,
          "test-token".into(),
          ShellState::default(),
          None,
        ),
      )
      .await
    });

    let attached: ServerMessage = timeout(Duration::from_secs(1), read_frame(&mut reader))
      .await
      .expect("initial attached reply did not arrive")
      .expect("initial attached reply failed")
      .expect("initial attached reply ended unexpectedly");
    let ServerMessage::Attached {
      session,
      next_sequence: attached_next_sequence,
      ..
    } = attached
    else {
      panic!("expected attached response");
    };
    assert_eq!(session.next_sequence, next_sequence);
    assert_eq!(attached_next_sequence, next_sequence);
    timeout(Duration::from_secs(1), delivery)
      .await
      .expect("initial delivery did not finish")
      .expect("initial delivery task panicked")
      .expect("initial delivery hit its deadline")
      .expect("initial delivery failed");

    assert!(
      read_frame::<_, ServerMessage>(&mut reader)
        .await
        .expect("initial delivery stream remained valid")
        .is_none()
    );
  }

  #[test]
  fn checkpoint_suppresses_queued_geometry_but_not_a_later_same_boundary_resize() {
    // A subscription starts before its initial snapshot. The first event was
    // already represented in that snapshot, even though it has the same raw
    // boundary as the later live transition.
    assert!(geometry_event_is_stale(Some(7), 42, 42, 7));
    assert!(!geometry_event_is_stale(Some(7), 42, 42, 8));

    // Once raw output has advanced beyond a transition, a queued older event
    // is also stale for an attachment that resumed without a checkpoint.
    assert!(geometry_event_is_stale(None, 43, 42, 8));
  }

  #[test]
  fn small_output_frames_receive_the_minimum_presentation_charge() {
    assert_eq!(
      output_frame_charge(512, 256 * 1024),
      MIN_OUTPUT_FRAME_CHARGE_BYTES
    );
  }
}

#[cfg(windows)]
fn bind_daemon_endpoints(data: &Path, control: &Path) -> Result<DaemonEndpoints, DaemonError> {
  // The exclusive control instance arbitrates startup. Publish data last.
  // No filesystem lock or stale pipe removal is needed on Windows.
  let control_listener = Listener::bind(control).map_err(|source| DaemonError::Bind {
    path: control.into(),
    source,
  })?;
  let listener = Listener::bind(data).map_err(|source| DaemonError::Bind {
    path: data.into(),
    source,
  })?;
  Ok(DaemonEndpoints {
    listener,
    control_listener,
  })
}
