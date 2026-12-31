//! Windows cannot exec over the running daemon. Stage a new process on
//! private pipes while the original process still owns all live resources.
//! The single commit byte is the point after which rollback is forbidden.
use super::activation::{begin_cut, drain_connections, valid_reload};
use crate::server::{
  ConnectionTracker, DaemonConfig, DaemonEndpoints, DaemonError, RestartCoordinator,
  SessionManager, admission::HotreloadPause, attachment_liveness, serve_with_workspace,
};
use crate::session::windows_handoff::StagedHandoff;
use crate::workspace_runtime::Workspace;
use ctl_core::{
  executable::PreparedExecutable,
  installations::{Lease, lease_resolved_executable},
};
use ctmux_ipc::{
  HotreloadOutcome, HotreloadRequest, HotreloadResult, LOCAL_CONTROL_CONTRACT_V1_2_5,
  control_socket_path, windows::Listener,
};
use serde::{Deserialize, Serialize};
use std::{
  convert::Infallible,
  fs::File,
  io::{self, Read, Write},
  os::windows::fs::OpenOptionsExt as _,
  path::{Path, PathBuf},
  process::{Child, ChildStdin, ChildStdout, Stdio},
  sync::{Arc, Mutex, PoisonError, mpsc},
  time::Duration,
};
use tokio::time::Instant;

const VERSION: u32 = 1;
const FILE_SHARE_READ: u32 = 1;
const MAX_HEADER: usize = 64 * 1024;
const STAGED: u8 = 1;
const BIND: u8 = 2;
const BOUND: u8 = 3;
const COMMIT: u8 = 4;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
  version: u32,
  pid: u32,
  config: DaemonConfig,
  instance_id: String,
  generation: u64,
  reload_id: String,
  sha256: String,
  workspace: bool,
}

pub(super) struct Candidate {
  executable: PathBuf,
  _image: File,
  _installation: Option<Lease>,
}

impl Candidate {
  pub(super) async fn prepare(request: &HotreloadRequest, _workspace: bool) -> io::Result<Self> {
    let path = PathBuf::from(&request.executable);
    if !path.is_absolute()
      || !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
      return Err(invalid(
        "a Windows handoff requires an absolute executable path",
      ));
    }
    let candidate = tokio::task::spawn_blocking(move || {
      let executable = path.canonicalize()?;
      let lease = lease_resolved_executable(&executable)?;
      // Deny write and delete sharing until the new process has opened its
      // own image and acquired an independent installation lease.
      let image = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&executable)?;
      if !image.metadata()?.is_file() {
        return Err(invalid("the selected daemon is not a regular file"));
      }
      Ok(Self {
        executable,
        _image: image,
        _installation: lease,
      })
    })
    .await
    .map_err(io::Error::other)??;
    let verified = PreparedExecutable::prepare(
      candidate.executable.clone(),
      &[
        ("ctmux", &[ctmux_proto::CONTRACT_V1_5_35]),
        ("ctmux_control", &[LOCAL_CONTROL_CONTRACT_V1_2_5]),
      ],
    )
    .await?;
    if verified.path != candidate.executable || verified.sha256_hex() != request.sha256 {
      return Err(invalid("ctmuxd handoff candidate changed after selection"));
    }
    Ok(candidate)
  }
}

pub(super) struct Cut {
  candidate: Candidate,
  pause: HotreloadPause,
  deadline: Instant,
}

pub(super) async fn prepare_cut(
  candidate: Candidate,
  _config: &DaemonConfig,
  _endpoints: &DaemonEndpoints,
  restart: &RestartCoordinator,
) -> io::Result<Cut> {
  let (pause, deadline) = begin_cut(restart).await?;
  Ok(Cut {
    candidate,
    pause,
    deadline,
  })
}

impl Cut {
  pub(super) async fn activate(
    self,
    request: HotreloadRequest,
    generation: u64,
    config: &DaemonConfig,
    sessions: &SessionManager,
    connections: &ConnectionTracker,
    workspace: bool,
  ) -> io::Result<Infallible> {
    drain_connections(&self.pause, self.deadline, connections).await?;
    let header = Bootstrap {
      version: VERSION,
      pid: request.expected_pid,
      config: config.clone(),
      instance_id: request.expected_instance,
      generation,
      reload_id: request.reload_id,
      sha256: request.sha256,
      workspace,
    };
    sessions.with_windows_handoff(self.deadline.into_std(), |staged| {
      self.transfer(&header, staged)
    })
  }

  fn transfer(&self, header: &Bootstrap, staged: StagedHandoff) -> io::Result<Infallible> {
    let mut successor = Successor::start(&self.candidate.executable)?;
    let bytes = serde_json::to_vec(header)?;
    if bytes.len() > MAX_HEADER {
      return Err(invalid("Windows handoff header too large"));
    }
    successor.input.write_all(
      &u32::try_from(bytes.len())
        .expect("bounded header")
        .to_be_bytes(),
    )?;
    successor.input.write_all(&bytes)?;
    staged.write(&mut successor.input)?;
    expect(&mut successor.output, STAGED)?;
    // The successor creates additional instances of our two protected
    // pipes. The original listeners remain usable until commit, even if
    // clients are still closing their old connections.
    successor.commit()
  }
}

struct Successor {
  input: ChildStdin,
  output: ChildStdout,
  process: Arc<Mutex<Option<Child>>>,
  stop: mpsc::Sender<()>,
  watchdog: Option<std::thread::JoinHandle<()>>,
}

impl Successor {
  fn start(executable: &Path) -> io::Result<Self> {
    let mut child = ctl_core::process::background_std_command(executable)
      .args(["--internal-handoff", "--detach-from-terminal"])
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::null())
      .spawn()?;
    let input = child.stdin.take().expect("piped bootstrap");
    let output = child.stdout.take().expect("piped acknowledgement");
    let process = Arc::new(Mutex::new(Some(child)));
    let (stop, stopped) = mpsc::channel();
    let mut successor = Self {
      input,
      output,
      process: Arc::clone(&process),
      stop,
      watchdog: None,
    };
    // Bound blocking pipe I/O independently of how far the successor gets.
    successor.watchdog = Some(
      std::thread::Builder::new()
        .name("ctmux-handoff-timeout".into())
        .spawn(move || {
          if matches!(
            stopped.recv_timeout(TRANSFER_TIMEOUT),
            Err(mpsc::RecvTimeoutError::Timeout)
          ) {
            kill_staged(&process);
          }
        })?,
    );
    Ok(successor)
  }

  fn commit(&mut self) -> io::Result<Infallible> {
    self.input.write_all(&[BIND])?;
    expect(&mut self.output, BOUND)?;
    let mut child = self.process.lock().unwrap_or_else(PoisonError::into_inner);
    if child.is_none() {
      return Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "ctmuxd handoff expired",
      ));
    }
    // Serialize timeout and commit. No fallible work or normal unwinding is
    // allowed between a successful byte write and exiting the old process.
    self.input.write_all(&[COMMIT])?;
    drop(child.take());
    std::process::exit(0)
  }
}

impl Drop for Successor {
  fn drop(&mut self) {
    let _ = self.stop.send(());
    kill_staged(&self.process);
    if let Some(watchdog) = self.watchdog.take() {
      let _ = watchdog.join();
    }
  }
}

fn kill_staged(process: &Mutex<Option<Child>>) {
  if let Some(mut child) = process
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
    .take()
  {
    let _ = child.kill();
    let _ = child.wait();
  }
}

fn expect(input: &mut impl Read, value: u8) -> io::Result<()> {
  let mut byte = [0];
  input.read_exact(&mut byte)?;
  if byte[0] == value {
    Ok(())
  } else {
    Err(invalid("unexpected Windows handoff phase"))
  }
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Restore from a private pipe supplied by the original Windows daemon.
///
/// # Errors
/// Fails closed on invalid state, peer, handles, endpoints or commit.
#[doc(hidden)]
pub async fn run_inherited() -> Result<(), DaemonError> {
  let mut input = io::stdin().lock();
  let mut length = [0; 4];
  input.read_exact(&mut length)?;
  let length = u32::from_be_bytes(length) as usize;
  if !(1..=MAX_HEADER).contains(&length) {
    return Err(invalid("invalid Windows handoff header length").into());
  }
  let mut bytes = vec![0; length];
  input.read_exact(&mut bytes)?;
  let header: Bootstrap = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
  if header.version != VERSION
    || header.generation == 0
    || !valid_reload(&header.reload_id, &header.sha256)
  {
    return Err(invalid("incompatible Windows handoff header").into());
  }
  let sender = ctmux_pty_host::Sender::from_stdin(header.pid)?;
  let config = header.config;
  let liveness = attachment_liveness(config.attachment_liveness_timeout)?;
  let control = control_socket_path(&config.socket_path)?;
  let sessions =
    SessionManager::stage_windows_successor(config.socket_path.clone(), &sender, &mut input)?;
  if sessions.instance_id() != header.instance_id {
    return Err(invalid("Windows handoff session registry changed").into());
  }
  let workspace = if header.workspace {
    let workspace = Workspace::for_endpoint(&config.socket_path).map_err(DaemonError::Workspace)?;
    sessions.enable_workspace_tracking();
    Some(workspace)
  } else {
    None
  };
  let connections = Arc::new(ConnectionTracker::default());
  let restart = Arc::new(RestartCoordinator::with_workspace(workspace));
  let mut output = io::stdout().lock();
  output.write_all(&[STAGED])?;
  output.flush()?;
  expect(&mut input, BIND)?;
  let stage = |path: &Path| {
    let pipe = ctmux_pty_host::successor_pipe(path)?;
    Listener::from_handoff(path, pipe)
  };
  let endpoints = DaemonEndpoints {
    control_listener: stage(&control)?,
    listener: stage(&config.socket_path)?,
  };
  output.write_all(&[BOUND])?;
  output.flush()?;
  expect(&mut input, COMMIT)?;
  drop((input, output, sender));
  sessions.activate_windows_successor();
  let outcome = HotreloadOutcome {
    reload_id: header.reload_id,
    result: HotreloadResult::Applied {
      sha256: header.sha256,
      previous_pid: Some(header.pid),
    },
  };
  serve_with_workspace(
    &config,
    &endpoints,
    &sessions,
    &connections,
    &restart,
    liveness,
    Some((header.generation, outcome)),
  )
  .await
}
