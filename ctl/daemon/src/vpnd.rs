//! Run one matched vpnd per lease. The worker owns the listener, provider
//! and Tailscale node. The broker owns the process and the identity lock.

mod executable;

use std::fs::File;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use ctl_ipc::tailscale::{MAX_MANAGED_PEERS, PeerList};
use ctl_ipc::vpnd::{Event, Failure, Launch, MAX_EVENT_BYTES, MAX_LAUNCH_BYTES, REQUEST_PEERS};
use ctl_ipc::{VpnProvider, VpnSettings, VpnState, VpnStatus};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use zeroize::Zeroizing;

use crate::child_process::Process;
use crate::tailscale::{self, PeerSource};
use crate::vpn_service::{Config, Lease};

pub(super) fn private_directory(
  root: &std::path::Path,
  name: &str,
) -> io::Result<std::path::PathBuf> {
  use std::fs;
  let directory = std::path::absolute(root)?.join(name);
  let mut builder = fs::DirBuilder::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::DirBuilderExt as _;
    builder.mode(0o700);
  }
  for path in [root, &directory] {
    builder.recursive(true).create(path)?;
    if !ctl_core::private_fs::is_directory(&fs::symlink_metadata(path)?) {
      return Err(io::Error::other("Unsafe VPN storage directory"));
    }
  }
  Ok(directory)
}

const START_TIMEOUT: Duration = Duration::from_secs(90);
const STOP_TIMEOUT: Duration = Duration::from_secs(4);

type PeerRequest = oneshot::Sender<PeerList>;
type Monitor = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;

pub(super) struct ManagedVpn {
  status: watch::Receiver<VpnStatus>,
  peers: Option<PeerSource>,
  stop: Option<oneshot::Sender<()>>,
  monitor: Option<Monitor>,
}

impl Lease for ManagedVpn {
  fn status(&self) -> VpnStatus {
    self.status.borrow().clone()
  }

  fn tailscale_source(&self) -> Option<PeerSource> {
    self
      .peers
      .clone()
      .filter(|_| self.status.borrow().is_route_ready())
  }

  async fn exited(&mut self) -> io::Result<()> {
    // The registry polls this future alongside all other leases. Keep the
    // actual read, including any partial frame, pinned across those polls.
    let Some(monitor) = &mut self.monitor else {
      return Ok(());
    };
    let result = monitor.await;
    self.monitor = None;
    result
  }

  async fn shutdown(&mut self) {
    if let Some(stop) = self.stop.take() {
      let _ = stop.send(());
    }
    let _ = self.exited().await;
  }
}

pub(super) async fn start(mut config: Config) -> io::Result<ManagedVpn> {
  let mut cancel = config.cancellation.take().expect("owned startup");
  let provider = config.provider();
  let (updates, mut status) = watch::channel(VpnStatus::default());
  let (requests, rx) = mpsc::channel(8);
  let peers = config
    .connection_id
    .clone()
    .filter(|_| provider == VpnProvider::Tailscale)
    .map(|connection_id| PeerSource {
      connection_id,
      requests,
    });
  let (stop, mut stopped) = oneshot::channel();

  let mut monitor: Monitor = Box::pin(async move {
    let (mut worker, launch) = tokio::select! {
      biased;
      _ = &mut stopped => return Ok(()),
      result = Worker::prepare(config) => result?,
    };
    let result = tokio::select! {
      biased;
      _ = stopped => Ok(()),
      result = worker.run(launch, updates, rx) => result,
    };
    worker.shutdown().await;
    result
  });

  let failure = tokio::select! {
    biased;
    _ = &mut cancel => "VPN startup was cancelled",
    result = &mut monitor => {
      result?;
      return Err(unexpected(provider));
    }
    Ok(()) = status.changed() => return Ok(ManagedVpn {
      status, peers, stop: Some(stop), monitor: Some(monitor),
    }),
    () = tokio::time::sleep(START_TIMEOUT) => "VPN startup timed out",
  };
  let _ = stop.send(());
  let _ = monitor.await;
  Err(io::Error::other(failure))
}

struct Worker {
  child: Process,
  stdin: ChildStdin,
  stdout: BufReader<ChildStdout>,
  provider: VpnProvider,
  _identity: Option<File>,
}

impl Worker {
  async fn prepare(mut config: Config) -> io::Result<(Self, Launch)> {
    let provider = config.provider();
    let command = executable::command(provider).await?;
    let (identity, lock) = if let VpnSettings::Tailscale { hostname, .. } = &mut config.settings {
      let id = config
        .connection_id
        .ok_or_else(|| io::Error::other("Missing Tailscale identity"))?;
      hostname.get_or_insert_with(|| tailscale::default_hostname(&id));
      let (identity, lock) = tailscale::unlock(id).await?;
      (Some(identity), Some(lock))
    } else {
      (None, None)
    };
    let launch = Launch {
      settings: config.settings,
      identity,
    };
    Ok((Self::spawn(command, provider, lock)?, launch))
  }

  fn spawn(mut command: Command, provider: VpnProvider, lock: Option<File>) -> io::Result<Self> {
    // No sensitive command line, environment, temporary config or provider
    // diagnostic stream. The only accepted errors are typed failure events.
    command
      .arg("--managed")
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::null());
    for var in [
      "TS_AUTHKEY",
      "TS_AUTH_KEY",
      "TS_CLIENT_SECRET",
      "TS_CLIENT_ID",
      "TS_ID_TOKEN",
    ] {
      command.env_remove(var);
    }
    let mut child = Process::spawn(command).map_err(|_| unexpected(provider))?;
    let stdin = child.stdin().ok_or_else(|| unexpected(provider))?;
    let stdout = BufReader::new(child.stdout().ok_or_else(|| unexpected(provider))?);
    Ok(Self {
      child,
      stdin,
      stdout,
      provider,
      _identity: lock,
    })
  }

  async fn launch(&mut self, launch: Launch) -> io::Result<()> {
    let mut bytes = Zeroizing::new(serde_json::to_vec(&launch).map_err(|_| invalid())?);
    if bytes.len() > MAX_LAUNCH_BYTES {
      return Err(invalid());
    }
    bytes.push(b'\n');
    self
      .stdin
      .write_all(&bytes)
      .await
      .map_err(|_| unexpected(self.provider))
  }

  async fn run(
    &mut self,
    launch: Launch,
    updates: watch::Sender<VpnStatus>,
    mut requests: mpsc::Receiver<PeerRequest>,
  ) -> io::Result<()> {
    self.launch(launch).await?;
    let mut pending: Option<PeerRequest> = None;
    let mut status = VpnStatus {
      provider: self.provider,
      ..VpnStatus::default()
    };
    let mut buffer = Zeroizing::new(Vec::new());
    loop {
      let event = tokio::select! {
        biased;
        event = read_event(&mut self.stdout, &mut buffer, self.provider) => event?,
        _ = self.child.wait() => return Err(unexpected(self.provider)),
        Some(reply) = requests.recv(), if pending.is_none() => {
          self.stdin.write_all(&[REQUEST_PEERS]).await.map_err(|_| unexpected(self.provider))?;
          pending = Some(reply);
          continue;
        }
      };
      match event {
        Event::Peers { peers, incomplete } if peers.len() <= MAX_MANAGED_PEERS => {
          let _ = pending
            .take()
            .ok_or_else(invalid)?
            .send(PeerList { peers, incomplete });
        }
        event => {
          apply_event(&mut status, event)?;
          updates.send_replace(status.clone());
        }
      }
    }
  }

  async fn shutdown(mut self) {
    drop(self.stdin);
    drop(self.stdout);
    if !matches!(timeout(STOP_TIMEOUT, self.child.wait()).await, Ok(Ok(_))) {
      let _ = self.child.failure("VPN worker did not stop").await;
    }
  }
}

async fn read_event(
  reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
  buffer: &mut Vec<u8>,
  provider: VpnProvider,
) -> io::Result<Event> {
  // read_until is cancellation safe. Account for bytes read before a peer
  // request interrupted this read so it cannot reset the frame limit.
  let remaining = MAX_EVENT_BYTES + 1 - buffer.len();
  reader
    .take(remaining as u64)
    .read_until(b'\n', buffer)
    .await
    .map_err(|_| unexpected(provider))?;
  if buffer.pop() != Some(b'\n') {
    return Err(unexpected(provider));
  }
  let event = serde_json::from_slice(buffer).map_err(|_| invalid())?;
  buffer.clear();
  Ok(event)
}

fn apply_event(status: &mut VpnStatus, event: Event) -> io::Result<()> {
  let tailscale = status.provider == VpnProvider::Tailscale;
  match event {
    Event::Login { url }
      if tailscale && !status.running && ctl_ipc::vpn::is_tailscale_auth_url(&url) =>
    {
      status.state = VpnState::Starting;
      status.auth_url = Some(url);
      status.message = Some("Sign in to Tailscale in your browser".into());
    }
    Event::Approval if tailscale && !status.running => {
      status.state = VpnState::Starting;
      status.auth_url = None;
      status.message = Some("Approve this device in the Tailscale admin console".into());
    }
    Event::Ready { endpoint, device }
      if !status.running
        && device.is_some() == tailscale
        && ctl_ipc::vpn::parse_loopback_endpoint(&endpoint).is_some() =>
    {
      status.state = VpnState::Connected;
      status.auth_url = None;
      status.message = None;
      status.running = true;
      status.endpoint = Some(endpoint);
      if let Some(device) = device {
        status.hostname = device.hostname;
        status.tailnet = device.tailnet;
        status.username = device.username;
      }
    }
    Event::Probe { reachable } if status.running && status.provider == VpnProvider::Openconnect => {
      status.message = (!reachable)
        .then(|| "The optional SSH connectivity check failed. The VPN remains connected.".into());
    }
    Event::Failed { reason } => {
      return Err(io::Error::other(match reason {
        Failure::InvalidProfile => {
          "vpnd rejected the VPN profile. Check its settings and provider support."
        }
        Failure::Identity => "Cannot open the private Tailscale identity.",
        Failure::Connect if tailscale => {
          "Tailscale could not connect. Check the saved identity and control server."
        }
        Failure::Connect => {
          "The VPN could not connect. Check the server, certificate and credentials."
        }
        Failure::Listen => "vpnd could not serve the local SOCKS5 proxy.",
        Failure::Timeout => "VPN startup timed out.",
      }));
    }
    _ => return Err(invalid()),
  }
  Ok(())
}

fn invalid() -> io::Error {
  io::Error::other("Invalid vpnd response. Update ctld and vpnd together.")
}

fn unexpected(provider: VpnProvider) -> io::Error {
  if cfg!(windows) && provider == VpnProvider::Openconnect {
    io::Error::other(
      "Could not run Linux vpnd for OpenConnect. Check the default WSL distribution and the Linux vpnd installation.",
    )
  } else {
    io::Error::other(
      "The VPN worker stopped unexpectedly. Check the vpnd installation on this host.",
    )
  }
}
