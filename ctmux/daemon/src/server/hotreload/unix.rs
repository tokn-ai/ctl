use super::{Control, Job};
use crate::COMPACT_HANDOFF_MARKER;
use crate::handoff_file::{HandoffFile, read_inherited};
use crate::server::{
  ConnectionTracker, DaemonConfig, DaemonEndpoints, DaemonError, EndpointStartupLock,
  RestartCoordinator, SessionManager, SocketGuard, attachment_liveness, daemon_runtime,
  endpoint_startup_lock_path, send_local_control_error, serve_with_workspace,
};
use crate::session::handoff::HandoffEncoding;
use crate::workspace_runtime::{Workspace, report_unavailable};
use ctl_core::{
  executable::PreparedExecutable,
  installations::{Lease, lease_resolved_executable},
};
use ctmux_ipc::{
  HotreloadOutcome, HotreloadRequest, HotreloadResult, HotreloadStatus,
  LOCAL_CONTROL_CONTRACT_V1_1_2, LOCAL_CONTROL_CONTRACT_V1_1_3, LocalControlErrorCode,
  LocalControlServerMessage, control_socket_path, write_local_control_frame,
};
use rustix::fs::{CWD, FlockOperation, Mode, OFlags, flock, openat};
use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::{self, File, Metadata};
use std::io::{self, Read as _};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::os::unix::net::UnixListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt as _;
use tokio::net::UnixListener;
use tokio::time::{Instant, timeout, timeout_at};

const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);
const FORMAT_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Deserialize, Serialize)]
struct Bootstrap {
  pid: u32,
  config: DaemonConfig,
  data: SavedListener,
  control: SavedListener,
  startup_lock: RawFd,
  installation_lock: Option<RawFd>,
  instance_id: String,
  generation: u64,
  reload_id: String,
  sha256: String,
  #[serde(default = "workspace_enabled")]
  workspace: bool,
}

fn workspace_enabled() -> bool {
  true
}

#[derive(Deserialize, Serialize)]
pub(in crate::server) struct SavedListener {
  pub(in crate::server) fd: RawFd,
  device: u64,
  inode: u64,
}

impl SavedListener {
  pub(in crate::server) fn new(fd: &OwnedFd, guard: &SocketGuard) -> Self {
    Self {
      fd: fd.as_raw_fd(),
      device: guard.device,
      inode: guard.inode,
    }
  }

  fn validate_path(&self, path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if self.fd < 3
      || !metadata.file_type().is_socket()
      || metadata.uid() != uid()
      || metadata.mode() & 0o7777 != 0o600
      || (metadata.dev(), metadata.ino()) != (self.device, self.inode)
    {
      return Err(invalid("ctmuxd handoff listener identity changed"));
    }
    Ok(())
  }

  pub(in crate::server) fn duplicate(&self, path: &Path) -> io::Result<StdListener> {
    self.validate_path(path)?;
    let fd: OwnedFd = crate::unix_fd::duplicate(self.fd)?.into();
    let listener = StdListener::from(fd);
    if listener.local_addr()?.as_pathname() != Some(path) {
      return Err(invalid("ctmuxd handoff listener address changed"));
    }
    listener.set_nonblocking(true)?;
    Ok(listener)
  }

  fn guard(&self, path: PathBuf) -> SocketGuard {
    SocketGuard {
      path,
      device: self.device,
      inode: self.inode,
    }
  }
}

struct Candidate {
  path: PathBuf,
  identity: ExecutableIdentity,
  lease: Option<Lease>,
  handoff_encoding: HandoffEncoding,
}

#[derive(PartialEq, Eq)]
struct ExecutableIdentity {
  device: u64,
  inode: u64,
  len: u64,
  mode: u32,
  modified: (i64, i64),
  changed: (i64, i64),
}

impl ExecutableIdentity {
  fn read(path: &Path) -> io::Result<Self> {
    let mut file = File::from(openat(
      CWD,
      path,
      OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
      Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    let mode = metadata.mode();
    if !metadata.is_file()
      || (metadata.uid() != uid() && metadata.uid() != 0)
      || mode & 0o6022 != 0
      || mode & 0o111 == 0
    {
      return Err(invalid(
        "ctmuxd handoff requires a trusted regular executable",
      ));
    }
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    #[cfg(target_os = "linux")]
    let native = magic == *b"\x7fELF";
    #[cfg(target_os = "macos")]
    let native = matches!(
      u32::from_be_bytes(magic),
      0xfeed_face
        | 0xcefa_edfe
        | 0xfeed_facf
        | 0xcffa_edfe
        | 0xcafe_babe
        | 0xbeba_feca
        | 0xcafe_babf
        | 0xbfba_feca
    );
    if !native {
      return Err(invalid("ctmuxd handoff requires a native executable"));
    }
    Ok(Self {
      device: metadata.dev(),
      inode: metadata.ino(),
      len: metadata.len(),
      mode,
      modified: (metadata.mtime(), metadata.mtime_nsec()),
      changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
  }
}

impl Candidate {
  async fn prepare(request: &HotreloadRequest, workspace: bool) -> io::Result<Self> {
    let selected = PathBuf::from(&request.executable);
    if !selected.is_absolute() {
      return Err(invalid(
        "ctmuxd handoff requires an absolute executable path",
      ));
    }
    // Filesystem and installation operations can block. Keep the daemon's
    // preflight deadline independent of their completion.
    let (path, identity, lease) = tokio::task::spawn_blocking(move || {
      let path = selected.canonicalize()?;
      let lease = lease_resolved_executable(&path)?;
      let identity = ExecutableIdentity::read(&path)?;
      Ok::<_, io::Error>((path, identity, lease))
    })
    .await
    .map_err(io::Error::other)??;
    let control_contract = if workspace {
      LOCAL_CONTROL_CONTRACT_V1_1_3
    } else {
      LOCAL_CONTROL_CONTRACT_V1_1_2
    };
    // Older readers cannot carry the durable history cursor through exec.
    let data_contracts: &[ctl_core::protocol::ProtocolVersion] = &[ctmux_proto::CONTRACT_V1_4_25];
    let prepared = PreparedExecutable::prepare(
      path.clone(),
      &[
        ("ctmux", data_contracts),
        ("ctmux_control", &[control_contract]),
      ],
    )
    .await?;
    if prepared.path != path || prepared.sha256_hex() != request.sha256 {
      return Err(invalid("ctmuxd handoff candidate changed after selection"));
    }
    let mut candidate = Self {
      path,
      identity,
      lease,
      handoff_encoding: HandoffEncoding::Legacy,
    };
    candidate.revalidate()?;
    if supports_compact_handoff(&candidate.path).await {
      candidate.handoff_encoding = HandoffEncoding::Compact;
    }
    candidate.revalidate()?;
    Ok(candidate)
  }

  fn revalidate(&self) -> io::Result<()> {
    if self.identity != ExecutableIdentity::read(&self.path)? {
      return Err(invalid("ctmuxd handoff candidate changed before exec"));
    }
    Ok(())
  }
}

async fn supports_compact_handoff(path: &Path) -> bool {
  timeout(FORMAT_PROBE_TIMEOUT, async {
    let mut child = tokio::process::Command::new(path)
      .arg("--internal-handoff-format")
      .env_remove("CTLD_ASKPASS")
      .env_remove("CTLD_IDENTITY_ASKPASS")
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::null())
      .kill_on_drop(true)
      .spawn()?;
    let limit = COMPACT_HANDOFF_MARKER.len() + 1;
    let mut stdout = child
      .stdout
      .take()
      .ok_or_else(|| io::Error::other("missing ctmuxd handoff format response"))?
      .take(limit as u64);
    let mut response = Vec::with_capacity(limit);
    stdout.read_to_end(&mut response).await?;
    if response != COMPACT_HANDOFF_MARKER.as_bytes() {
      return Ok::<_, io::Error>(false);
    }
    Ok(child.wait().await?.success())
  })
  .await
  .is_ok_and(|result| result.is_ok_and(|supported| supported))
}

pub(in crate::server) async fn activate(
  Job {
    request,
    mut stream,
  }: Job,
  control: &Control,
  config: &DaemonConfig,
  endpoints: &DaemonEndpoints,
  sessions: &SessionManager,
  connections: &ConnectionTracker,
  restart: &RestartCoordinator,
) {
  let generation = match next_generation(&control.status(), &request) {
    Ok(generation) => generation,
    Err(error) => {
      // A stale request must not replace the outcome of a newer activation.
      reject(&mut stream, error).await;
      return;
    }
  };
  control.set_recovery_allowed(false);
  let workspace = restart.workspace.is_some();
  let verified = timeout(PREFLIGHT_TIMEOUT, Candidate::prepare(&request, workspace))
    .await
    .map_err(|_| {
      io::Error::new(
        io::ErrorKind::TimedOut,
        "ctmuxd hotreload candidate verification timed out",
      )
    })
    .and_then(|result| result);
  let candidate = match verified {
    Ok(candidate) => candidate,
    Err(error) => {
      control.record_failure(request.reload_id, error.to_string(), false);
      reject(&mut stream, error).await;
      return;
    }
  };
  let result = match prepare_cut(candidate, config, endpoints, restart).await {
    Ok(cut) => {
      let message = LocalControlServerMessage::HotreloadAccepted {
        reload_id: request.reload_id.clone(),
      };
      if matches!(
        timeout(
          RESPONSE_TIMEOUT,
          write_local_control_frame(&mut stream, &message)
        )
        .await,
        Ok(Ok(()))
      ) {
        drop(stream);
        cut
          .activate(
            request.clone(),
            generation,
            config,
            sessions,
            connections,
            workspace,
          )
          .await
      } else {
        Err(io::Error::other("could not acknowledge ctmuxd hotreload"))
      }
    }
    Err(error) => {
      let message = error.to_string();
      control.record_failure(request.reload_id, message, workspace);
      reject(&mut stream, error).await;
      return;
    }
  };
  let Err(error) = result;
  control.record_failure(request.reload_id, error.to_string(), workspace);
}

fn next_generation(status: &HotreloadStatus, request: &HotreloadRequest) -> io::Result<u64> {
  if request.expected_pid != status.pid
    || request.expected_instance != status.instance_id
    || request.expected_generation != status.generation
    || status
      .last_outcome
      .as_ref()
      .is_some_and(|last| last.reload_id == request.reload_id)
  {
    return Err(invalid(
      "ctmuxd hotreload owner or generation changed; prepare again",
    ));
  }
  if !valid_reload(&request.reload_id, &request.sha256) {
    return Err(invalid("invalid ctmuxd hotreload identity or digest"));
  }
  status
    .generation
    .checked_add(1)
    .ok_or_else(|| invalid("ctmuxd hotreload generation exhausted"))
}

fn valid_reload(reload_id: &str, sha256: &str) -> bool {
  reload_id.len() == 36
    && uuid::Uuid::parse_str(reload_id).is_ok()
    && sha256.len() == 64
    && sha256
      .bytes()
      .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

async fn reject(stream: &mut ctmux_ipc::Stream, error: io::Error) {
  let message = error.to_string();
  let _sent = timeout(
    RESPONSE_TIMEOUT,
    send_local_control_error(stream, LocalControlErrorCode::InvalidRequest, &message),
  )
  .await;
}

struct Cut {
  candidate: Candidate,
  data: OwnedFd,
  control: OwnedFd,
  data_identity: SavedListener,
  control_identity: SavedListener,
  startup_lock: OwnedFd,
  installation_lock: Option<OwnedFd>,
  pause: crate::server::admission::HotreloadPause,
  deadline: Instant,
}

async fn prepare_cut(
  candidate: Candidate,
  config: &DaemonConfig,
  endpoints: &DaemonEndpoints,
  restart: &RestartCoordinator,
) -> io::Result<Cut> {
  let pause = restart.try_begin_hotreload().map_err(io::Error::other)?;
  let deadline = Instant::now() + DRAIN_TIMEOUT;
  if !pause.wait_drained(deadline).await {
    return Err(io::Error::new(
      io::ErrorKind::TimedOut,
      "ctmuxd still has an active native operation",
    ));
  }
  let startup_lock = EndpointStartupLock::acquire_with(
    &config.socket_path,
    FlockOperation::NonBlockingLockExclusive,
  )?;
  let data = fcntl_dupfd_cloexec(&endpoints.listener, 3)?;
  let control = fcntl_dupfd_cloexec(&endpoints.control_listener, 3)?;
  let data_identity = SavedListener::new(&data, &endpoints.data_socket_guard);
  let control_identity = SavedListener::new(&control, &endpoints.control_socket_guard);
  data_identity.validate_path(&endpoints.data_socket_guard.path)?;
  control_identity.validate_path(&endpoints.control_socket_guard.path)?;
  let startup_lock = fcntl_dupfd_cloexec(startup_lock.file, 3)?;
  let installation_lock = candidate
    .lease
    .as_ref()
    .map(Lease::duplicate_lock)
    .transpose()?;
  Ok(Cut {
    candidate,
    data,
    control,
    data_identity,
    control_identity,
    startup_lock,
    installation_lock,
    pause,
    deadline,
  })
}

impl Cut {
  async fn activate(
    self,
    request: HotreloadRequest,
    generation: u64,
    config: &DaemonConfig,
    sessions: &SessionManager,
    connections: &ConnectionTracker,
    workspace: bool,
  ) -> Result<std::convert::Infallible, io::Error> {
    self.pause.cancel_connections();
    timeout_at(self.deadline, async {
      while connections.count() != 0 {
        connections.changed().await;
      }
    })
    .await
    .map_err(|_| {
      io::Error::new(
        io::ErrorKind::TimedOut,
        "ctmuxd transports did not disconnect before hotreload",
      )
    })?;

    let Self {
      candidate,
      data,
      control,
      data_identity,
      control_identity,
      startup_lock,
      installation_lock,
      pause,
      deadline,
    } = self;
    let result = sessions.with_staged_handoff(
      deadline.saturating_duration_since(Instant::now()),
      candidate.handoff_encoding,
      |staged| {
        let mut file = HandoffFile::new(runtime_directory(&config.socket_path)?)?;
        file.write_header(Bootstrap {
          pid: request.expected_pid,
          config: config.clone(),
          data: data_identity,
          control: control_identity,
          startup_lock: startup_lock.as_raw_fd(),
          installation_lock: installation_lock.as_ref().map(AsRawFd::as_raw_fd),
          instance_id: request.expected_instance,
          generation,
          reload_id: request.reload_id,
          sha256: request.sha256,
          workspace,
        })?;
        staged.write_checkpoint(file.as_file_mut())?;
        let file = file.finish()?;
        candidate.revalidate()?;
        if Instant::now() >= deadline {
          return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "ctmuxd handoff checkpoint exceeded its deadline",
          ));
        }
        let executable = CString::new(candidate.path.as_os_str().as_bytes())?;
        let descriptor = CString::new(file.as_raw_fd().to_string())?;
        let mut args = vec![
          executable.as_c_str(),
          c"--internal-handoff-fd",
          descriptor.as_c_str(),
        ];
        if std::env::args_os().any(|arg| arg == "--detach-from-terminal") {
          args.push(c"--detach-from-terminal");
        }
        staged.enable_inheritance()?;
        let inherit = [
          data.as_fd(),
          control.as_fd(),
          startup_lock.as_fd(),
          file.as_fd(),
        ];
        for fd in inherit
          .into_iter()
          .chain(installation_lock.as_ref().map(AsFd::as_fd))
        {
          fcntl_setfd(fd, FdFlags::empty())?;
        }
        nix::unistd::execv(&executable, &args).map_err(io::Error::from)
      },
    );
    // Close all temporary inheritable descriptors before reopening admission.
    drop((data, control, startup_lock, installation_lock));
    drop(pause);
    result
  }
}

/// Restores the same process from the private Unix exec handoff.
///
/// # Errors
/// Returns an error if the inherited checkpoint or descriptors are invalid.
#[doc(hidden)]
pub async fn run_inherited(bootstrap_fd: RawFd) -> Result<(), DaemonError> {
  let (header, state) = read_inherited::<Bootstrap>(bootstrap_fd)?;
  let Bootstrap {
    pid,
    config,
    data,
    control,
    startup_lock,
    installation_lock,
    instance_id,
    generation,
    reload_id,
    sha256,
    workspace,
  } = header;
  if pid != std::process::id()
    || generation == 0
    || instance_id.is_empty()
    || !valid_reload(&reload_id, &sha256)
  {
    return Err(invalid("ctmuxd inherited an invalid handoff identity").into());
  }
  let reserved: Vec<_> = [bootstrap_fd, data.fd, control.fd, startup_lock]
    .into_iter()
    .chain(installation_lock)
    .collect();
  if reserved
    .iter()
    .enumerate()
    .any(|(index, &fd)| fd < 3 || reserved[..index].contains(&fd))
  {
    return Err(invalid("ctmuxd inherited overlapping handoff descriptors").into());
  }
  let liveness = attachment_liveness(config.attachment_liveness_timeout)?;
  let control_path = control_socket_path(&config.socket_path)?;
  let listener = UnixListener::from_std(data.duplicate(&config.socket_path)?)?;
  let control_listener = UnixListener::from_std(control.duplicate(&control_path)?)?;
  let startup = crate::unix_fd::duplicate(startup_lock)?;
  let lock_metadata = startup.metadata()?;
  let path_metadata = fs::symlink_metadata(endpoint_startup_lock_path(&config.socket_path))?;
  if !private_file(&lock_metadata)
    || !private_file(&path_metadata)
    || (lock_metadata.dev(), lock_metadata.ino()) != (path_metadata.dev(), path_metadata.ino())
  {
    return Err(invalid("ctmuxd inherited an invalid endpoint startup lock").into());
  }
  flock(&startup, FlockOperation::NonBlockingLockExclusive).map_err(io::Error::from)?;
  if let Some(fd) = installation_lock
    && !private_file(&crate::unix_fd::duplicate(fd)?.metadata()?)
  {
    return Err(invalid("ctmuxd inherited an invalid installation lock").into());
  }
  let sessions = SessionManager::restore_handoff(
    runtime_directory(&config.socket_path)?.into(),
    state,
    &reserved,
  )?;
  if sessions.instance_id() != instance_id {
    return Err(invalid("ctmuxd inherited a different session registry").into());
  }
  // main has already taken an independent installation lease for the new image.
  for fd in reserved.into_iter().skip(1) {
    nix::unistd::close(fd).map_err(io::Error::from)?;
  }
  let endpoints = DaemonEndpoints {
    listener,
    control_listener,
    data_socket_guard: data.guard(config.socket_path.clone()),
    control_socket_guard: control.guard(control_path),
  };
  drop(startup);
  let (connections, restart) = workspace_runtime(workspace, &config, &sessions);
  if let Some(workspace) = &restart.workspace {
    if workspace.flush_async(&sessions).await.is_ok() {
      workspace.retire_inline_checkpoint();
    } else {
      report_unavailable("daemon_workspace_save_failed");
    }
  }
  let outcome = HotreloadOutcome {
    reload_id,
    result: HotreloadResult::Applied { sha256 },
  };
  serve_with_workspace(
    &config,
    &endpoints,
    &sessions,
    &connections,
    &restart,
    liveness,
    Some((generation, outcome)),
  )
  .await
}

fn workspace_runtime(
  enabled: bool,
  config: &DaemonConfig,
  sessions: &SessionManager,
) -> (
  std::sync::Arc<ConnectionTracker>,
  std::sync::Arc<RestartCoordinator>,
) {
  if enabled {
    match Workspace::for_endpoint(&config.socket_path) {
      Ok(workspace) => {
        sessions.enable_workspace_tracking();
        return (
          std::sync::Arc::new(ConnectionTracker::default()),
          std::sync::Arc::new(RestartCoordinator::with_workspace(Some(workspace))),
        );
      }
      Err(_) => report_unavailable("daemon_workspace_start_failed"),
    }
  }
  daemon_runtime()
}

fn uid() -> u32 {
  rustix::process::getuid().as_raw()
}

fn private_file(metadata: &Metadata) -> bool {
  metadata.is_file() && metadata.uid() == uid() && metadata.mode() & 0o7777 == 0o600
}

fn runtime_directory(socket: &Path) -> io::Result<&Path> {
  socket
    .parent()
    .ok_or_else(|| invalid("ctmuxd handoff socket has no runtime directory"))
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}
