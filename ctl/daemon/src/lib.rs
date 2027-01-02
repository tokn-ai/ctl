//! Per-user owner of authenticated OpenSSH control masters and SSH credentials.

use ctl_core::observability::{
  Event as HistoryEvent, Operation as HistoryOperation, Outcome as HistoryOutcome,
};

mod agent_transport;
#[cfg(unix)]
mod client_lifetime;
mod credential_metadata;
pub mod credentials;
mod endpoint_registry;
mod helper_executable;
pub mod identities;
#[cfg(target_os = "macos")]
mod identity_connection;

#[cfg(any(target_os = "macos", test))]
mod approval_context;
mod child_process;
#[cfg(target_os = "macos")]
mod keychain;
mod lifecycle;
mod manual_recovery;
mod master_diagnostics;
mod master_observation;
mod master_ownership;
#[cfg(any(windows, test))]
mod native_forwarding;
mod openconnect;
mod port_forwarding;
pub mod proxy_route;
#[cfg(any(target_os = "macos", test))]
mod reconnect_approval;
mod shared_forwarding;
mod ssh_config_master;
#[cfg(unix)]
mod ssh_mux;
mod ssh_startup;
mod tailscale;
mod target_lifecycle;
mod udp_forwarding;
mod vpn_service;
mod vpnd;
#[cfg(target_os = "macos")]
mod wake_authorization;
mod wake_recovery;
#[cfg(any(windows, test))]
mod wsl_forwarding;

#[cfg(test)]
mod master_policy_tests;

use ctl_core::protocol::ProtocolVersion;
use ctl_ipc::{
  ClientMessage, GatewayKind, LocalPortForward, PromptKind, ServerMessage, SshGateway,
  SshGatewayMode, SshTarget,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use tokio::time::{Instant, sleep, timeout_at};
use zeroize::Zeroizing;

use port_forwarding::{ForwardRegistry, SshForwardControl};
#[cfg(unix)]
use shared_forwarding::SharedForwardRegistry;
use target_lifecycle::TargetLifecycle;

const SSH_PROGRAM: &str = "ssh";
const MASTER_ORPHAN_IDLE_SECONDS: u64 = 300;
const MASTER_START_TIMEOUT: Duration = Duration::from_mins(3);
const MASTER_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MASTER_CHECK_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_DIAGNOSTICS: usize = 8192;
const MAX_LISTENER_CATALOG_BYTES: usize = 64 * 1024;
const LISTENER_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_LISTENERS_COMMAND: &str = concat!(
  r#"PATH="$HOME/.tokn/ctl/bin:$HOME/.tokn/ctl/current:$PATH"; export PATH; "#,
  r#"command -v ctl-agent >/dev/null 2>&1 || { printf 'ctl-agent is not installed\n' >&2; exit 127; }; "#,
  "exec ctl-agent listeners",
);

#[derive(Default)]
struct State {
  socket_path: Option<PathBuf>,
  lifecycle: Option<lifecycle::Control>,
  attempts: Mutex<HashMap<String, Attempt>>,
  targets: Mutex<HashMap<String, Arc<TargetLifecycle>>>,
  forwards: AsyncMutex<ForwardRegistry>,
  configured_connections: Mutex<HashMap<String, ConnectionLease>>,
  #[cfg(unix)]
  private_masters: Mutex<HashMap<String, master_ownership::PrivateMasterLease>>,
  connection_correlations: Mutex<HashMap<PathBuf, ConnectionCorrelation>>,
  endpoint_registry: endpoint_registry::Registry,
  #[cfg(unix)]
  shared_forwards: AsyncMutex<SharedForwardRegistry>,
  udp_forwards: AsyncMutex<udp_forwarding::Registry>,
  agent_transports: agent_transport::Registry,
  #[cfg(windows)]
  native_forwards: AsyncMutex<native_forwarding::Registry>,
  #[cfg(windows)]
  wsl_forwards: AsyncMutex<wsl_forwarding::Registry>,
  vpn_service: Option<vpn_service::VpnService>,
  wake_recovery: Arc<wake_recovery::Registry>,
  #[cfg(target_os = "macos")]
  approvals: Option<Arc<keychain::approval::Approvals>>,
}

#[derive(Clone, Debug)]
struct MasterEndpoint {
  control_path: PathBuf,
  shared: bool,
  startup: SharedMasterStartup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SharedMasterStartup {
  Create,
  PrivateFallback,
  ExternalOnly,
}

impl MasterEndpoint {
  #[cfg(test)]
  fn managed(target: &SshTarget) -> Self {
    Self::private(control_path(target))
  }

  fn private(control_path: PathBuf) -> Self {
    Self {
      control_path,
      shared: false,
      startup: SharedMasterStartup::PrivateFallback,
    }
  }

  /// A live reuse-only socket can disappear after config resolution. Retain
  /// the resolved creation policy instead of accidentally starting a new one.
  fn after_missing_master(self, state: &State, target: &SshTarget) -> Result<Self, RequestError> {
    if !self.shared {
      return Ok(self);
    }
    match self.startup {
      SharedMasterStartup::Create => Ok(self),
      SharedMasterStartup::PrivateFallback => Ok(state.managed_endpoint(target)),
      SharedMasterStartup::ExternalOnly => Err(ssh_config_master::external_master_required()),
    }
  }
}

struct ConnectionCorrelation {
  id: uuid::Uuid,
  socket_identity: Option<(u64, u64)>,
}

fn socket_identity(path: &Path) -> Option<(u64, u64)> {
  #[cfg(unix)]
  {
    std::fs::metadata(path)
      .ok()
      .map(|metadata| (metadata.dev(), metadata.ino()))
  }
  #[cfg(not(unix))]
  {
    let _ = path;
    None
  }
}

struct ConnectionLease {
  endpoint: MasterEndpoint,
  // Closing our anchor session lets OpenSSH apply ControlPersist. The shared
  // master may still serve channels owned by a terminal or another program.
  anchor: Option<ChildStdin>,
}

impl State {
  fn private_control_path(&self, target: &SshTarget) -> PathBuf {
    match &self.socket_path {
      Some(socket) => self
        .endpoint_registry
        .master_path(&target_key(target), socket),
      None => control_path(target),
    }
  }

  fn managed_endpoint(&self, target: &SshTarget) -> MasterEndpoint {
    MasterEndpoint::private(self.private_control_path(target))
  }

  #[cfg(unix)]
  async fn private_lease_for_reuse(
    &self,
    target: &SshTarget,
    endpoint: &MasterEndpoint,
  ) -> Result<Option<master_ownership::PrivateMasterLease>, RequestError> {
    if endpoint.shared
      || self
        .private_masters
        .lock()
        .unwrap()
        .get(&target_key(target))
        .is_some_and(|lease| lease.matches(endpoint))
    {
      return Ok(None);
    }
    master_ownership::PrivateMasterLease::attach(endpoint)
      .await
      .map(Some)
      .map_err(RequestError::StartMaster)
  }

  #[cfg(unix)]
  fn retain_private_master(
    &self,
    target: &SshTarget,
    lease: Option<master_ownership::PrivateMasterLease>,
  ) {
    if let Some(lease) = lease {
      let key = target_key(target);
      if let Some(socket) = &self.socket_path
        && let Err(error) = self.endpoint_registry.save_lease(&key, socket, &lease)
      {
        // The authenticated connection is already committed. Keep it usable
        // in this broker even if restart persistence is unavailable.
        eprintln!("ctld: could not save private SSH lease: {error}");
      }
      self.private_masters.lock().unwrap().insert(key, lease);
    }
  }

  #[cfg(unix)]
  fn release_private_master(&self, target: &SshTarget) -> Result<(), RequestError> {
    let key = target_key(target);
    self.private_masters.lock().unwrap().remove(&key);
    self.endpoint_registry.forget_lease(&key)
  }

  // A broker shutdown drops the local clients but leaves recovery records
  // for a replacement. Disconnect and target replacement explicitly forget.
  fn release_master_leases(&self) {
    #[cfg(unix)]
    self.private_masters.lock().unwrap().clear();
    self.configured_connections.lock().unwrap().clear();
  }

  fn endpoint(&self, target: &SshTarget) -> Option<MasterEndpoint> {
    if !target.uses_ssh_config_master() {
      return Some(self.managed_endpoint(target));
    }
    self
      .configured_connections
      .lock()
      .unwrap()
      .get(&target_key(target))
      .map(|lease| lease.endpoint.clone())
  }

  fn existing_endpoint(&self, target: &SshTarget) -> Result<Option<MasterEndpoint>, RequestError> {
    match self.endpoint(target) {
      Some(endpoint) => Ok(Some(endpoint)),
      None => self
        .endpoint_registry
        .load(&self.private_control_path(target)),
    }
  }

  fn adopt(
    &self,
    target: &SshTarget,
    endpoint: &MasterEndpoint,
    anchor: Option<ChildStdin>,
  ) -> Result<(), RequestError> {
    self.remember_endpoint(target, endpoint, anchor);
    if target.uses_ssh_config_master() {
      // Keep the observed endpoint in memory if persistence fails, and report
      // the failure to Connect rather than silently promise restart recovery.
      self
        .endpoint_registry
        .save(&self.private_control_path(target), endpoint)?;
    }
    Ok(())
  }

  fn remember_endpoint(
    &self,
    target: &SshTarget,
    endpoint: &MasterEndpoint,
    anchor: Option<ChildStdin>,
  ) {
    if target.uses_ssh_config_master() {
      let mut connections = self.configured_connections.lock().unwrap();
      // Repeated Connect must not drop an existing nonpersistent anchor.
      if anchor.is_none()
        && connections.get(&target_key(target)).is_some_and(|lease| {
          lease.endpoint.control_path == endpoint.control_path
            && lease.endpoint.shared == endpoint.shared
            && lease.anchor.is_some()
        })
      {
        return;
      }
      connections.insert(
        target_key(target),
        ConnectionLease {
          endpoint: endpoint.clone(),
          anchor,
        },
      );
    }
  }

  fn correlation(&self, endpoint: &MasterEndpoint) -> uuid::Uuid {
    let socket_identity = socket_identity(&endpoint.control_path);
    let mut correlations = self.connection_correlations.lock().unwrap();
    let correlation = correlations
      .entry(endpoint.control_path.clone())
      .or_insert_with(|| ConnectionCorrelation {
        id: uuid::Uuid::new_v4(),
        socket_identity,
      });
    if correlation.socket_identity.is_some()
      && socket_identity.is_some()
      && correlation.socket_identity != socket_identity
    {
      correlation.id = uuid::Uuid::new_v4();
    }
    if socket_identity.is_some() {
      correlation.socket_identity = socket_identity;
    }
    correlation.id
  }

  fn forget_correlation(&self, endpoint: &MasterEndpoint) {
    self
      .connection_correlations
      .lock()
      .unwrap()
      .remove(&endpoint.control_path);
  }

  fn target(&self, target: &SshTarget) -> Arc<TargetLifecycle> {
    self.target_by_key(target_key(target))
  }

  fn target_by_key(&self, key: String) -> Arc<TargetLifecycle> {
    Arc::clone(self.targets.lock().unwrap().entry(key).or_default())
  }
}

struct Attempt {
  prompts: mpsc::Sender<PromptRequest>,
}

struct PromptRequest {
  message: String,
  confirm: bool,
  response: oneshot::Sender<Option<Zeroizing<String>>>,
}

struct AttemptGuard {
  token: String,
  state: Arc<State>,
}

impl Drop for AttemptGuard {
  fn drop(&mut self) {
    self.state.attempts.lock().unwrap().remove(&self.token);
  }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
  #[error("could not prepare ctld's runtime directory: {0}")]
  RuntimeDirectory(#[source] io::Error),
  #[error("could not bind ctld endpoint {}: {source}", path.display())]
  Bind { path: PathBuf, source: io::Error },
  #[error("could not accept a ctld connection: {0}")]
  Accept(#[source] io::Error),
  #[error("could not install ctld shutdown handlers: {0}")]
  ShutdownSignal(#[source] io::Error),
  #[error("ctld is not supported on this platform")]
  UnsupportedPlatform,
}

impl DaemonError {
  /// Classify startup/runtime failure without exposing endpoint paths or raw errors.
  #[must_use]
  pub fn diagnostic(&self) -> (&'static str, Option<i32>) {
    match self {
      Self::RuntimeDirectory(error) => ("daemon_runtime_directory_failed", error.raw_os_error()),
      Self::Bind { source, .. } => ("daemon_bind_failed", source.raw_os_error()),
      Self::Accept(error) => ("daemon_accept_failed", error.raw_os_error()),
      Self::ShutdownSignal(error) => ("daemon_shutdown_signal_failed", error.raw_os_error()),
      Self::UnsupportedPlatform => ("daemon_platform_unsupported", None),
    }
  }
}

#[derive(Debug, thiserror::Error)]
enum RequestError {
  #[error(
    "SSH authentication is required. Reconnect interactively to authorize credential access."
  )]
  AuthenticationRequired,
  #[error("VPN operation failed: {0}")]
  VpnFailed(String),
  #[error(transparent)]
  Codec(#[from] ctl_ipc::CodecError),
  #[error("ctld client ended the request")]
  ClientClosed,
  #[error("{0} is unavailable on Windows; use a direct SSH connection instead")]
  UnsupportedPlatform(&'static str),
  #[error("invalid ctld request: {0}")]
  InvalidRequest(&'static str),
  #[error(
    "ctld requires local protocol {expected}, but the client requested {actual}. Update the client and ctld together, then restart ctld."
  )]
  ProtocolVersionMismatch {
    expected: ctl_core::protocol::ProtocolVersion,
    actual: ctl_core::protocol::ProtocolVersion,
  },
  #[error(
    "Remote VPN routes require local protocol 1.1.13, but this connection selected {0}. Update the client and ctld together, then restart ctld."
  )]
  UnsupportedGatewayRoute(ProtocolVersion),
  #[error("could not start the OpenSSH control master: {0}")]
  StartMaster(#[source] io::Error),
  #[error("OpenSSH control master timed out during authentication")]
  MasterTimeout,
  #[error("OpenSSH control master exited before becoming ready: {0}")]
  MasterFailed(String),
  #[error("OpenSSH control master lost its connection before becoming ready: {0}")]
  MasterConnectionFailed(String),
  #[error("could not observe the OpenSSH control master: {0}")]
  MasterObservationFailed(String),
  #[error("could not use SSH configuration: {0}")]
  SshConfig(String),
  #[error("shared SSH service transport failed: {0}")]
  AgentTransport(#[source] io::Error),
  #[error("shared SSH service stream closed: {0}")]
  ServiceStreamClosed(#[source] io::Error),
  #[error("This SSH host was disconnected. Use Connect host to reconnect.")]
  HostDisconnected,
  #[error("could not disconnect the OpenSSH control master: {0}")]
  DisconnectFailed(String),
  #[error("OpenSSH port forwarding failed: {0}")]
  PortForwardFailed(String),
  #[cfg(any(windows, test))]
  #[error("WSL port forwarding failed: {0}")]
  WslForwardFailed(String),
  #[error("remote listener discovery failed: {0}")]
  RemoteListenerFailed(String),
  #[error("remote components must be updated before TCP listeners can be discovered")]
  RemoteAgentUpdateRequired,
}

/// Runs the per-user broker until it is interrupted.
///
/// # Errors
/// Returns an error when the owner-only endpoint cannot be prepared or served.
pub async fn run(socket_path: PathBuf) -> Result<(), DaemonError> {
  run_with_approvals(
    socket_path,
    #[cfg(target_os = "macos")]
    None,
  )
  .await
}

/// Runs macOS monitoring on the main thread while the broker owns its runtime.
///
/// # Errors
/// Returns broker startup or runtime errors. Unavailable session monitoring
/// disables reuse, without weakening Keychain's user-presence protection.
#[cfg(target_os = "macos")]
pub fn run_monitored(
  runtime: tokio::runtime::Runtime,
  socket_path: PathBuf,
) -> Result<(), DaemonError> {
  ctl_keychain_client::with_session_monitor(move |session| {
    let recorder = runtime.handle().clone();
    let observer: keychain::approval::ApprovalObserver = Arc::new(move |reason, connection| {
      let connection = connection.cloned();
      // Native session callbacks must revoke immediately without waiting for
      // filesystem or SQLite I/O on the macOS main run loop.
      recorder.spawn_blocking(move || {
        use ctl_core::observability::AuthorizationReason;
        use keychain::approval::ApprovalReason;
        let reason = match reason {
          ApprovalReason::SessionChanged => AuthorizationReason::SessionChanged,
          ApprovalReason::CredentialChanged => AuthorizationReason::CredentialChanged,
          ApprovalReason::RevisionUnavailable => AuthorizationReason::RevisionUnavailable,
          ApprovalReason::Expired => AuthorizationReason::Expired,
          ApprovalReason::ScopeChanged => AuthorizationReason::ScopeChanged,
          ApprovalReason::Disconnect => AuthorizationReason::Disconnect,
          ApprovalReason::HostConfirmation => AuthorizationReason::HostConfirmation,
          ApprovalReason::CredentialReadFailed => AuthorizationReason::CredentialReadFailed,
          ApprovalReason::Canceled => AuthorizationReason::Canceled,
        };
        ctl_core::observability::authorization_revoked(
          "c94bf667-1d88-41b2-9fa7-3bdc2460e1f4",
          reason,
          connection.as_ref(),
        );
      });
    });
    runtime.block_on(run_with_approvals(
      socket_path,
      Some(keychain::approval::Approvals::new(session, observer)),
    ))
  })
}

async fn run_with_approvals(
  socket_path: PathBuf,
  #[cfg(target_os = "macos")] approvals: Option<Arc<keychain::approval::Approvals>>,
) -> Result<(), DaemonError> {
  #[cfg(unix)]
  prepare_runtime_directory(&socket_path).map_err(DaemonError::RuntimeDirectory)?;
  let listener = bind_listener(&socket_path).await?;
  let guard = SocketGuard(socket_path);
  let shutdown = shutdown_signal();
  tokio::pin!(shutdown);
  let (vpn_service, mut vpn_owner) = vpn_service::spawn();
  let (lifecycle, mut restarts) = lifecycle::Control::new();
  let instance_id = lifecycle.instance_id.clone();
  let state = Arc::new(State {
    socket_path: Some(guard.0.clone()),
    vpn_service: Some(vpn_service),
    lifecycle: Some(lifecycle),
    #[cfg(unix)]
    endpoint_registry: endpoint_registry::Registry::for_socket(&guard.0),
    #[cfg(target_os = "macos")]
    approvals,
    ..State::default()
  });
  #[cfg(target_os = "macos")]
  let wake_recovery = wake_authorization::spawn(Arc::clone(&state));
  let mut connections = tokio::task::JoinSet::new();
  #[cfg(unix)]
  state.reclaim_private_masters(&mut connections);
  let mut restarting = None;
  #[cfg(target_os = "macos")]
  let approval_cleanup = {
    let approvals = state.approvals.clone();
    tokio::spawn(async move {
      let Some(approvals) = approvals else {
        return;
      };
      let mut interval = tokio::time::interval(Duration::from_secs(1));
      loop {
        interval.tick().await;
        approvals.maintain();
      }
    })
  };
  let result = loop {
    tokio::select! {
      biased;
      Some(mut stream) = restarts.recv() => {
        let _ = ctl_ipc::write_frame(&mut stream, &ctl_ipc::lifecycle::Response::CtldRestartAccepted {
          instance_id: instance_id.clone(),
        }).await;
        restarting = Some(stream);
        break Ok(());
      }
      result = &mut shutdown => break result.map_err(DaemonError::ShutdownSignal),
      accepted = listener.accept() => {
        let stream = match accepted {
          Ok(accepted) => accepted.0,
          Err(error) => break Err(DaemonError::Accept(error)),
        };
        let state = Arc::clone(&state);
        connections.spawn(async move {
          let _ = handle_connection(stream, state).await;
        });
      }
      _ = connections.join_next(), if !connections.is_empty() => {},
    }
  };
  // First cancel all requests so no new VPN or forwarding lease can be
  // created while their owners drain. Keep the endpoint occupied until the
  // entire old owner has released its resources.
  connections.shutdown().await;
  #[cfg(target_os = "macos")]
  approval_cleanup.abort();
  #[cfg(target_os = "macos")]
  {
    wake_recovery.abort();
    let _ = wake_recovery.await;
  }
  let forwards_released = state
    .forwards
    .lock()
    .await
    .shutdown(&SshForwardControl { state: &state })
    .await;
  vpn_owner.shutdown().await;
  #[cfg(windows)]
  state.wsl_forwards.lock().await.shutdown().await;
  #[cfg(unix)]
  state.shared_forwards.lock().await.shutdown().await;
  state.udp_forwards.lock().await.shutdown().await;
  state.agent_transports.shutdown();
  // Native authorization work may still hold an Arc<State> after its async
  // waiter is canceled. Release connection leases before exposing the endpoint
  // to a replacement owner, without waiting for those references to disappear.
  state.release_master_leases();
  drop(state);
  drop(listener);
  drop(guard);
  if !forwards_released && let Some(stream) = &mut restarting {
    let _ = ctl_ipc::write_frame(stream, &ctl_ipc::lifecycle::Response::CtldError {
      code: "ctld_forward_cleanup_failed".into(),
      message: "ctld stopped, but some SSH forwarding listeners could not be released. No replacement was started. Check those forwards before restarting again.".into(),
    }).await;
  }
  // EOF is the replacement client's permission to start another owner.
  drop(restarting);
  result
}

async fn shutdown_signal() -> io::Result<()> {
  #[cfg(unix)]
  {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
      _ = interrupt.recv() => {},
      _ = terminate.recv() => {},
    }
    Ok(())
  }
  #[cfg(windows)]
  {
    if tokio::signal::ctrl_c().await.is_err() {
      // An automatically started owner is detached from the client console.
      // Lifecycle restart remains available when no console handler exists.
      std::future::pending::<()>().await;
    }
    Ok(())
  }
}

#[must_use]
pub fn askpass_exit_code() -> Option<i32> {
  if std::env::var("CTLD_ASKPASS").ok().as_deref() != Some("1")
    || std::env::args().nth(1).as_deref() == Some("--proxy-route")
  {
    return None;
  }
  let result = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .map_err(Into::into)
    .and_then(|runtime| runtime.block_on(run_askpass()));
  Some(i32::from(result.is_err()))
}

async fn run_askpass() -> Result<(), Box<dyn std::error::Error>> {
  let token = std::env::var("CTLD_ASKPASS_TOKEN")?;
  let message = std::env::args().nth(1).ok_or("missing askpass prompt")?;
  if message.len() > 8192 {
    return Err("askpass prompt is too long".into());
  }
  let confirm = std::env::var("SSH_ASKPASS_PROMPT").ok().as_deref() == Some("confirm")
    || is_host_confirmation(&message);
  let mut stream = ctl_ipc::connect_existing().await?;
  handshake(&mut stream).await?;
  ctl_ipc::write_frame(
    &mut stream,
    &ClientMessage::Askpass {
      token,
      message,
      confirm,
    },
  )
  .await?;
  match ctl_ipc::read_frame::<_, ServerMessage>(&mut stream).await? {
    Some(ServerMessage::AskpassResponse {
      response: Some(response),
    }) => {
      use tokio::io::AsyncWriteExt as _;
      let mut stdout = tokio::io::stdout();
      stdout.write_all(response.as_bytes()).await?;
      stdout.write_all(b"\n").await?;
      stdout.flush().await?;
      Ok(())
    }
    _ => Err("askpass request was cancelled".into()),
  }
}

async fn handle_connection(
  mut stream: ctl_ipc::Stream,
  state: Arc<State>,
) -> Result<(), RequestError> {
  let first = ctl_ipc::read_frame::<_, lifecycle::FirstMessage>(&mut stream)
    .await?
    .ok_or(RequestError::ClientClosed)?;
  let lifecycle::FirstMessage::Client(handshake) = first else {
    let lifecycle::FirstMessage::Lifecycle(request) = first else {
      unreachable!()
    };
    return lifecycle::handle(stream, &state, request).await;
  };
  let protocol = accept_handshake(&mut stream, Some(*handshake)).await?;
  loop {
    let Some(request) = ctl_ipc::read_frame::<_, ClientMessage>(&mut stream).await? else {
      return Ok(());
    };
    let service_handoff = matches!(&request, ClientMessage::OpenService { .. });
    handle_request(&mut stream, &state, request, protocol).await?;
    if service_handoff || !ctl_ipc::persistent_requests_supported(protocol) {
      return Ok(());
    }
  }
}

async fn handle_request(
  stream: &mut ctl_ipc::Stream,
  state: &Arc<State>,
  mut request: ClientMessage,
  protocol: ProtocolVersion,
) -> Result<(), RequestError> {
  let result = async {
    // Explicit unsupported choices must be checked before normalization can
    // erase a preference equivalent to an alias's default policy.
    validate_request_platform(&request)?;
    normalize_request_target(&mut request);
    validate_request_contract(&request, protocol)?;
    match request {
      ClientMessage::EnsureMaster { target } => {
        ensure_master(stream, Arc::clone(state), target).await
      }
      ClientMessage::EnsureMasterQuiet { target } => {
        ensure_master_with_interaction(stream, Arc::clone(state), target, false).await
      }
      ClientMessage::MasterStatus { target } => master_status(stream, state, &target).await,
      ClientMessage::ConnectionStatus { target } => connection_status(stream, state, &target).await,
      ClientMessage::WatchRecovery { target } => wake_recovery::watch(stream, state, target).await,
      ClientMessage::OpenService {
        target,
        control_path,
        service,
      } => agent_transport::open_service(stream, state, &target, &control_path, service).await,
      ClientMessage::DisconnectMaster { target } => disconnect_master(stream, state, &target).await,
      ClientMessage::DeleteCredentials { target } => delete_credentials(stream, &target).await,
      ClientMessage::ConfigurePortForward {
        target,
        forward,
        enabled,
      } => configure_port_forward(stream, state, target, forward, enabled, protocol).await,
      ClientMessage::ListPortForwards { target } => {
        list_port_forwards(stream, state, &target, protocol).await
      }
      #[cfg(windows)]
      ClientMessage::ConfigureWslPortForward { forward, enabled } => {
        let mut registry = state.wsl_forwards.lock().await;
        let status = tokio::select! {
          biased;
          incoming = ctl_ipc::read_frame::<_, ClientMessage>(stream) => {
            return Err(match incoming? {
              None => RequestError::ClientClosed,
              Some(_) => RequestError::InvalidRequest("unexpected message during WSL forwarding configuration"),
            });
          },
          result = registry.configure(forward, enabled) => result?,
        };
        drop(registry);
        ctl_ipc::write_frame(stream, &ServerMessage::PortForwardConfigured { status }).await?;
        Ok(())
      }
      #[cfg(windows)]
      ClientMessage::ListWslPortForwards => {
        let statuses = state.wsl_forwards.lock().await.list().await;
        ctl_ipc::write_frame(stream, &ServerMessage::PortForwards { statuses }).await?;
        Ok(())
      }
      #[cfg(not(windows))]
      ClientMessage::ConfigureWslPortForward { .. } | ClientMessage::ListWslPortForwards => {
        Err(RequestError::InvalidRequest("local-wsl requires Windows"))
      }
      ClientMessage::ListRemoteListeners {
        target,
        protocol,
        passive,
      } => list_remote_listeners(stream, state, &target, protocol, passive).await,
      request @ (ClientMessage::StartVpn { .. }
      | ClientMessage::StartVpnConnection { .. }
      | ClientMessage::StopVpnById { .. }
      | ClientMessage::ForgetTailscaleIdentity { .. }
      | ClientMessage::ListTailscalePeers
      | ClientMessage::StopVpn
      | ClientMessage::VpnStatus) => handle_vpn_request(stream, state, request, protocol).await,
      ClientMessage::Askpass {
        token,
        message,
        confirm,
      } => handle_askpass(stream, state, &token, message, confirm).await,
      ClientMessage::Handshake { .. } | ClientMessage::PromptResponse { .. } => {
        Err(RequestError::InvalidRequest("unexpected message"))
      }
    }
  }
  .await;
  if let Err(error) = &result {
    respond_to_request_error(stream, error).await;
  }
  result
}

async fn respond_to_request_error(stream: &mut ctl_ipc::Stream, error: &RequestError) {
  let response = match error {
    // ServiceOpened transfers the socket to the inner protocol. Any subsequent
    // broker frame would corrupt that stream; closing it conveys the failure.
    RequestError::ServiceStreamClosed(_) => return,
    RequestError::AuthenticationRequired => ServerMessage::AuthenticationRequired,
    _ => ServerMessage::Error {
      code: error.code().to_owned(),
      message: error.to_string(),
    },
  };
  let _ = ctl_ipc::write_frame(stream, &response).await;
}

fn validate_request_platform(request: &ClientMessage) -> Result<(), RequestError> {
  if cfg!(windows)
    && matches!(
      request,
      ClientMessage::ConfigurePortForward { target, .. }
        | ClientMessage::ListPortForwards { target }
        if target.use_ssh_config_master == Some(true)
    )
  {
    return Err(RequestError::UnsupportedPlatform("SSH ControlMaster reuse"));
  }
  if cfg!(windows)
    && matches!(
      request,
      ClientMessage::EnsureMaster { .. }
        | ClientMessage::EnsureMasterQuiet { .. }
        | ClientMessage::MasterStatus { .. }
        | ClientMessage::ConnectionStatus { .. }
        | ClientMessage::WatchRecovery { .. }
        | ClientMessage::OpenService { .. }
        | ClientMessage::DisconnectMaster { .. }
        | ClientMessage::ListRemoteListeners { .. }
    )
  {
    return Err(RequestError::UnsupportedPlatform(
      "SSH connection multiplexing",
    ));
  }
  Ok(())
}

fn validate_request_contract(
  request: &ClientMessage,
  protocol: ProtocolVersion,
) -> Result<(), RequestError> {
  if matches!(request, ClientMessage::ListTailscalePeers) && protocol < ctl_ipc::CONTRACT_V1_5_23 {
    return Err(RequestError::InvalidRequest(
      "Managed Tailscale discovery requires ctld 1.5.23",
    ));
  }
  if matches!(
    request,
    ClientMessage::ConfigureWslPortForward { .. } | ClientMessage::ListWslPortForwards
  ) && protocol < ctl_ipc::CONTRACT_V1_5_22
  {
    return Err(RequestError::InvalidRequest(
      "WSL port forwarding requires ctld 1.5.22",
    ));
  }
  if matches!(
    request,
    ClientMessage::StartVpnConnection { connection }
      if connection.provider() == ctl_ipc::VpnProvider::Openvpn
  ) && !ctl_ipc::openvpn_supported(protocol)
  {
    return Err(RequestError::InvalidRequest(
      "OpenVPN requires ctld protocol 1.3.20",
    ));
  }
  if matches!(request, ClientMessage::OpenService { .. })
    && !ctl_ipc::service_streams_supported(protocol)
  {
    return Err(RequestError::InvalidRequest(
      "shared SSH services require ctld 1.2.18",
    ));
  }
  if matches!(
    request,
    ClientMessage::OpenService {
      service: ctl_proto::transport::Service::Files,
      ..
    }
  ) && !ctl_ipc::file_service_supported(protocol)
  {
    return Err(RequestError::InvalidRequest(
      "file services require ctld 1.3.19",
    ));
  }
  if matches!(
    request,
    ClientMessage::ListRemoteListeners { passive: true, .. }
  ) && protocol < ctl_ipc::CONTRACT_V1_4_21
  {
    return Err(RequestError::InvalidRequest(
      "passive listener discovery requires ctld 1.4.21",
    ));
  }
  let forwarding_protocol = match request {
    ClientMessage::ConfigurePortForward { forward, .. } => forward.protocol,
    ClientMessage::ListRemoteListeners { protocol, .. } => *protocol,
    _ => ctl_ipc::PortForwardProtocol::Tcp,
  };
  if !forwarding_protocol.is_tcp() && !ctl_ipc::forwarding_protocol_supported(protocol) {
    return Err(RequestError::InvalidRequest(
      "UDP forwarding requires ctld 1.2.17",
    ));
  }
  if matches!(request, ClientMessage::EnsureMasterQuiet { .. })
    && !ctl_ipc::quiet_master_supported(protocol)
  {
    return Err(RequestError::InvalidRequest(
      "quiet SSH connection requires ctld 1.1.14",
    ));
  }
  if matches!(request, ClientMessage::WatchRecovery { .. })
    && !ctl_ipc::recovery_watch_supported(protocol)
  {
    return Err(RequestError::InvalidRequest(
      "recovery watches require ctld 1.1.16",
    ));
  }
  let (ClientMessage::EnsureMaster { target }
  | ClientMessage::EnsureMasterQuiet { target }
  | ClientMessage::MasterStatus { target }
  | ClientMessage::ConnectionStatus { target }
  | ClientMessage::WatchRecovery { target }
  | ClientMessage::OpenService { target, .. }
  | ClientMessage::DisconnectMaster { target }
  | ClientMessage::DeleteCredentials { target }
  | ClientMessage::ConfigurePortForward { target, .. }
  | ClientMessage::ListPortForwards { target }
  | ClientMessage::ListRemoteListeners { target, .. }) = request
  else {
    return Ok(());
  };
  if ctl_ipc::gateway_route_supported(&target.gateways, protocol) {
    Ok(())
  } else {
    Err(RequestError::UnsupportedGatewayRoute(protocol))
  }
}

async fn handle_vpn_request(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  request: ClientMessage,
  protocol: ProtocolVersion,
) -> Result<(), RequestError> {
  let service = state
    .vpn_service
    .as_ref()
    .ok_or_else(|| RequestError::VpnFailed("VPN service is unavailable".into()))?;
  let allow_openvpn = ctl_ipc::openvpn_supported(protocol);
  let (status, mut snapshot) = match request {
    ClientMessage::ListTailscalePeers => return tailscale::write_peers(service, stream).await,
    ClientMessage::VpnStatus => (None, service.list().await.map_err(RequestError::VpnFailed)?),
    request => {
      let (status, snapshot) = match request {
        ClientMessage::StartVpn { env_file } => {
          service
            .start_and_list(vpn_service::Source::EnvFile(env_file))
            .await
        }
        ClientMessage::StartVpnConnection { connection } => {
          service
            .start_and_list(vpn_service::Source::Connection(connection))
            .await
        }
        ClientMessage::StopVpn => service.stop_for_contract(None, allow_openvpn).await,
        ClientMessage::StopVpnById { vpn_id } => {
          service.stop_for_contract(Some(vpn_id), allow_openvpn).await
        }
        ClientMessage::ForgetTailscaleIdentity { connection_id } => {
          service
            .forget_tailscale_identity(connection_id)
            .await
            .map_err(RequestError::VpnFailed)?;
          return ctl_ipc::write_frame(stream, &ServerMessage::VpnIdentityForgotten)
            .await
            .map_err(Into::into);
        }
        _ => return Err(RequestError::InvalidRequest("expected a VPN request")),
      }
      .map_err(RequestError::VpnFailed)?;
      (Some(status), snapshot)
    }
  };
  // One observation supplies both wire forms. Legacy clients cannot decode
  // the new provider even when it belongs to a separate active profile.
  if !allow_openvpn {
    snapshot.omit_openvpn();
  }
  let status = status.unwrap_or_else(|| snapshot.connections.first().cloned().unwrap_or_default());
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::VpnStatus {
      status: status.into(),
      snapshot: Some(snapshot),
    },
  )
  .await
  .map_err(Into::into)
}

fn normalize_request_target(request: &mut ClientMessage) {
  match request {
    ClientMessage::EnsureMaster { target }
    | ClientMessage::EnsureMasterQuiet { target }
    | ClientMessage::MasterStatus { target }
    | ClientMessage::ConnectionStatus { target }
    | ClientMessage::WatchRecovery { target }
    | ClientMessage::OpenService { target, .. }
    | ClientMessage::DisconnectMaster { target }
    | ClientMessage::DeleteCredentials { target }
    | ClientMessage::ConfigurePortForward { target, .. }
    | ClientMessage::ListPortForwards { target }
    | ClientMessage::ListRemoteListeners { target, .. } => target.normalize_master_policy(),
    ClientMessage::Handshake { .. }
    | ClientMessage::ConfigureWslPortForward { .. }
    | ClientMessage::ListWslPortForwards
    | ClientMessage::PromptResponse { .. }
    | ClientMessage::Askpass { .. }
    | ClientMessage::VpnStatus
    | ClientMessage::ListTailscalePeers
    | ClientMessage::StartVpn { .. }
    | ClientMessage::StartVpnConnection { .. }
    | ClientMessage::StopVpnById { .. }
    | ClientMessage::ForgetTailscaleIdentity { .. }
    | ClientMessage::StopVpn => {}
  }
}

async fn handshake(stream: &mut ctl_ipc::Stream) -> Result<(), ctl_ipc::CodecError> {
  ctl_ipc::write_frame(
    stream,
    &ClientMessage::Handshake {
      protocol: ctl_ipc::protocol_offer(),
    },
  )
  .await?;
  match ctl_ipc::read_frame::<_, ServerMessage>(stream).await? {
    Some(ServerMessage::HandshakeAccepted { protocol_version })
      if ctl_ipc::protocol_offer().accepts(protocol_version) =>
    {
      Ok(())
    }
    _ => Err(io::Error::new(io::ErrorKind::InvalidData, "ctld handshake failed").into()),
  }
}

#[cfg(all(test, unix))]
async fn handshake_server(stream: &mut ctl_ipc::Stream) -> Result<ProtocolVersion, RequestError> {
  let request = ctl_ipc::read_frame::<_, ClientMessage>(stream).await?;
  accept_handshake(stream, request).await
}

async fn accept_handshake(
  stream: &mut ctl_ipc::Stream,
  request: Option<ClientMessage>,
) -> Result<ProtocolVersion, RequestError> {
  match request {
    Some(ClientMessage::Handshake { protocol }) => {
      if let Some(protocol_version) = protocol.negotiate(ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS) {
        ctl_ipc::write_frame(
          stream,
          &ServerMessage::HandshakeAccepted { protocol_version },
        )
        .await?;
        return Ok(protocol_version);
      }
      let error = RequestError::ProtocolVersionMismatch {
        expected: ctl_ipc::PROTOCOL_VERSION,
        actual: protocol.version,
      };
      ctl_ipc::write_frame(
        stream,
        &ServerMessage::Error {
          code: error.code().to_owned(),
          message: error.to_string(),
        },
      )
      .await?;
      Err(error)
    }
    _ => Err(RequestError::InvalidRequest("protocol handshake required")),
  }
}

async fn ensure_master(
  stream: &mut ctl_ipc::Stream,
  state: Arc<State>,
  target: SshTarget,
) -> Result<(), RequestError> {
  ensure_master_with_interaction(stream, state, target, true).await
}

async fn ensure_master_with_interaction(
  stream: &mut ctl_ipc::Stream,
  state: Arc<State>,
  target: SshTarget,
  interactive: bool,
) -> Result<(), RequestError> {
  let operation = HistoryOperation::connection_request(
    "cb15a56b-b7bf-42aa-b314-a219d7873a15",
    &target_key(&target),
    history_endpoint(&target),
    None,
  );
  let mut connection_started = false;
  let cleanup = master_ownership::CleanupBarrier::default();
  #[cfg(unix)]
  let client = client_lifetime::Monitor::new(stream).map_err(ctl_ipc::CodecError::Io)?;
  let work = ensure_master_with_interaction_inner(
    stream,
    state,
    target,
    interactive,
    &mut connection_started,
    &cleanup,
  );
  #[cfg(unix)]
  let result = tokio::select! {
    biased;
    closed = client.closed() => {
      match closed {
        Ok(()) => Err(RequestError::ClientClosed),
        Err(error) => Err(ctl_ipc::CodecError::Io(error).into()),
      }
    }
    result = work => result,
  };
  #[cfg(not(unix))]
  let result = work.await;
  // EOF cancels the request future, but a private SSH process may already have
  // forked. Wait for its owner to finish cleanup before replying or returning.
  let result = cleanup
    .wait()
    .await
    .map_err(|error| RequestError::DisconnectFailed(error.to_string()))
    .and(result);
  operation.finish_at(
    if matches!(result, Err(RequestError::ClientClosed)) {
      HistoryOutcome::Interrupted
    } else if result.is_ok() {
      HistoryOutcome::Succeeded
    } else {
      HistoryOutcome::Failed
    },
    if matches!(result, Err(RequestError::DisconnectFailed(_)))
      || result.is_err() && !connection_started
    {
      ctl_core::observability::Level::Error
    } else {
      ctl_core::observability::Level::Debug
    },
    result.as_ref().err().map(RequestError::code),
    None,
  );
  result
}

async fn ensure_master_with_interaction_inner(
  stream: &mut ctl_ipc::Stream,
  state: Arc<State>,
  target: SshTarget,
  interactive: bool,
  connection_started: &mut bool,
  cleanup: &master_ownership::CleanupBarrier,
) -> Result<(), RequestError> {
  validate_target(&target)?;
  let recovery = interactive.then(|| manual_recovery::Capture::new(&state, &target));
  let lifecycle = state.target(&target);
  let mut attempt = lifecycle.attempt();
  let target_guard = attempt
    .run(Arc::clone(&lifecycle.lock).lock_owned())
    .await?;
  if interactive {
    lifecycle.resume(&mut attempt)?;
  } else {
    lifecycle.require_connected()?;
  }
  attempt
    .run(async { state.forwards.lock().await.resume(&target) })
    .await?;
  let mut endpoint = attempt
    .run(ssh_config_master::resolve(&state, &target))
    .await??;
  let mut reused = attempt
    .run(reuse_master_or_prepare(&state, &target, &endpoint))
    .await??;
  if !reused && endpoint.shared {
    endpoint = endpoint.after_missing_master(&state, &target)?;
    if !endpoint.shared {
      reused = attempt
        .run(reuse_master_or_prepare(&state, &target, &endpoint))
        .await??;
    }
  }
  if reused {
    return reuse_ready_master(
      stream,
      &state,
      &target,
      &endpoint,
      &mut attempt,
      recovery.as_ref(),
    )
    .await;
  }
  if !interactive {
    lifecycle.allow_background_connection()?;
  }
  *connection_started = true;
  let operation = HistoryOperation::connection(
    "df38958b-ae41-4b9f-bc67-08d322058aae",
    HistoryEvent::Connection,
    &target_key(&target),
    history_endpoint(&target),
    Some(state.correlation(&endpoint)),
  );
  let result = establish_master(
    stream,
    &state,
    &target,
    &endpoint,
    &mut attempt,
    master_ownership::StartupOwner::new(target_guard, cleanup),
    recovery.as_ref(),
  )
  .await;
  if matches!(result, Err(RequestError::AuthenticationRequired)) {
    lifecycle.require_authentication(&attempt);
  }
  operation.finish(
    if result.is_ok() {
      HistoryOutcome::Succeeded
    } else {
      HistoryOutcome::Failed
    },
    result.as_ref().err().map(RequestError::code),
    None,
  );
  result
}

async fn reuse_ready_master(
  stream: &mut ctl_ipc::Stream,
  state: &Arc<State>,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  attempt: &mut target_lifecycle::TargetAttempt,
  recovery: Option<&manual_recovery::Capture>,
) -> Result<(), RequestError> {
  #[cfg(unix)]
  let private_lease = attempt
    .run(state.private_lease_for_reuse(target, endpoint))
    .await??;
  ctl_core::observability::connection_reused(
    "021f9959-97bc-4610-83f8-56035ae15b50",
    &target_key(target),
    history_endpoint(target),
    state.correlation(endpoint),
  );
  state.adopt(target, endpoint, None)?;
  attempt
    .run(async {
      state
        .forwards
        .lock()
        .await
        .activate(&SshForwardControl { state }, target)
        .await;
    })
    .await?;
  let recovery = if let Some(recovery) = recovery {
    Some(attempt.run(recovery.prepare(state)).await?)
  } else {
    None
  };
  attempt
    .run(publish_reused_master_ready(
      stream,
      state,
      target,
      endpoint,
      #[cfg(unix)]
      private_lease,
      recovery,
    ))
    .await?
}

async fn establish_master(
  stream: &mut ctl_ipc::Stream,
  state: &Arc<State>,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  attempt: &mut target_lifecycle::TargetAttempt,
  ownership: master_ownership::StartupOwner<'_>,
  recovery: Option<&manual_recovery::Capture>,
) -> Result<(), RequestError> {
  let interactive = recovery.is_some();
  // A running broker can outlive its executable. Reject fresh authentication
  // before any credential read when its askpass/identity helpers cannot run.
  helper_executable::current().map_err(RequestError::StartMaster)?;
  let token = uuid::Uuid::new_v4().to_string();
  let (prompt_tx, mut prompt_rx) = mpsc::channel(1);
  state
    .attempts
    .lock()
    .unwrap()
    .insert(token.clone(), Attempt { prompts: prompt_tx });
  let _attempt_guard = AttemptGuard {
    token: token.clone(),
    state: Arc::clone(state),
  };
  let mut authentication = attempt
    .run(ConnectionAuthentication::prepare(
      state,
      target,
      endpoint,
      interactive,
    ))
    .await??;
  let child = start_master(
    target,
    endpoint,
    &token,
    state
      .socket_path
      .as_deref()
      .unwrap_or(&ctl_ipc::socket_path()),
    #[cfg(target_os = "macos")]
    Some(&authentication.identities),
  )?;
  let mut process = ownership.attach(child, endpoint);
  let result = attempt
    .run(wait_for_master(
      stream,
      state,
      target,
      endpoint,
      &mut process,
      &mut prompt_rx,
      &mut authentication,
    ))
    .await;
  #[cfg(target_os = "macos")]
  if matches!(result, Ok(Ok(_))) {
    attempt.run(authentication.connected(target)).await?;
  }
  let result = result.and_then(|result| result);
  match result {
    Ok(diagnostics) => {
      let recovery = if let Some(recovery) = recovery {
        Some(attempt.run(recovery.prepare(state)).await?)
      } else {
        None
      };
      if endpoint.shared {
        state.remember_endpoint(target, endpoint, process.child().stdin.take());
      }
      attempt
        .run(publish_master_ready(
          stream,
          state,
          target,
          endpoint,
          process,
          diagnostics,
          recovery,
        ))
        .await?
    }
    Err(error) => {
      drop(process);
      Err(error)
    }
  }
}

async fn publish_master_ready(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  process: master_ownership::PendingMaster,
  diagnostics: Option<tokio::task::JoinHandle<String>>,
  recovery: Option<manual_recovery::Ready>,
) -> Result<(), RequestError> {
  // All authorization and connection work has committed. A normal client
  // closes its request socket immediately after reading MasterReady; it must
  // not cancel the committed master while response delivery finishes.
  #[cfg(unix)]
  let mut committed = process.connected();
  #[cfg(not(unix))]
  let _committed = process.connected();
  #[cfg(unix)]
  state.retain_private_master(target, committed.lease.take());
  if let Some(recovery) = recovery {
    recovery.publish(state);
  }
  if !endpoint.shared
    && let Some(diagnostics) = diagnostics
  {
    master_diagnostics::watch(diagnostics, state, target, endpoint);
  }
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::MasterReady {
      control_path: endpoint.control_path.clone(),
    },
  )
  .await?;
  Ok(())
}

async fn publish_reused_master_ready(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  #[cfg(unix)] private_lease: Option<master_ownership::PrivateMasterLease>,
  recovery: Option<manual_recovery::Ready>,
) -> Result<(), RequestError> {
  // The existing master and its adopted route are already committed. Publish
  // before the response so a normal client EOF cannot cancel shell recovery.
  #[cfg(unix)]
  state.retain_private_master(target, private_lease);
  #[cfg(not(unix))]
  let _ = target;
  if let Some(recovery) = recovery {
    recovery.publish(state);
  }
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::MasterReady {
      control_path: endpoint.control_path.clone(),
    },
  )
  .await?;
  Ok(())
}

/// Per-connection authentication state. It owns temporary secrets and agents;
/// only the native authorization context may outlive successful authentication.
struct ConnectionAuthentication {
  interactive: bool,
  attempted_stored: HashSet<String>,
  captured: HashMap<String, Zeroizing<String>>,
  #[cfg(target_os = "macos")]
  approval_scope: Option<String>,
  #[cfg(target_os = "macos")]
  authorization: keychain::approval::Attempt,
  #[cfg(target_os = "macos")]
  _guard: keychain::approval::CancelOnDrop,
  #[cfg(target_os = "macos")]
  identities: identity_connection::PreparedIdentities,
}

impl ConnectionAuthentication {
  #[cfg(target_os = "macos")]
  fn check_approval(&self) -> Result<(), RequestError> {
    if self.authorization.reuse_failed() {
      return Err(RequestError::AuthenticationRequired);
    }
    Ok(())
  }

  #[cfg(target_os = "macos")]
  async fn prepare(
    state: &State,
    target: &SshTarget,
    endpoint: &MasterEndpoint,
    interactive: bool,
  ) -> Result<Self, RequestError> {
    let approval_scope = keychain::approval_scope::snapshot(target).await;
    let authorization = {
      let approvals = state.approvals.clone();
      let prefix = keychain::approval_scope::prefix(target);
      let scope = approval_scope
        .as_ref()
        .map(|scope| format!("{prefix}{scope}"));
      let history = ctl_core::observability::ConnectionContext {
        subject: target_key(target),
        endpoint: history_endpoint(target),
        correlation_id: state.correlation(endpoint),
      };
      tokio::task::spawn_blocking(move || {
        keychain::approval::Attempt::begin(approvals.as_ref(), &prefix, scope, interactive, history)
      })
      .await
      .map_err(|_| RequestError::InvalidRequest("keychain worker stopped"))?
    };
    let guard = authorization.guard();
    let identities =
      identity_connection::PreparedIdentities::prepare(target, authorization.clone()).await;
    Ok(Self {
      interactive,
      attempted_stored: HashSet::new(),
      captured: HashMap::new(),
      approval_scope,
      authorization,
      _guard: guard,
      identities,
    })
  }

  #[cfg(target_os = "macos")]
  async fn finish(
    &mut self,
    stream: &mut ctl_ipc::Stream,
    target: &SshTarget,
  ) -> Result<(), RequestError> {
    self.check_approval()?;
    self.identities.authentication_finished();
    if self.interactive {
      handle_save_offer(stream, target, &mut self.captured, &mut self.identities).await?;
    }
    self.captured.clear();
    Ok(())
  }

  #[cfg(not(target_os = "macos"))]
  fn prepare(
    _state: &State,
    _target: &SshTarget,
    _endpoint: &MasterEndpoint,
    interactive: bool,
  ) -> std::future::Ready<Result<Self, RequestError>> {
    std::future::ready(Ok(Self {
      interactive,
      attempted_stored: HashSet::new(),
      captured: HashMap::new(),
    }))
  }

  #[cfg(not(target_os = "macos"))]
  fn finish(
    &mut self,
    _stream: &mut ctl_ipc::Stream,
    _target: &SshTarget,
  ) -> std::future::Ready<Result<(), RequestError>> {
    self.captured.clear();
    std::future::ready(Ok(()))
  }

  #[cfg(target_os = "macos")]
  async fn connected(&self, target: &SshTarget) {
    let Some(scope) = &self.approval_scope else {
      return;
    };
    if keychain::approval_scope::snapshot(target).await.as_ref() != Some(scope) {
      self.authorization.revoke();
      return;
    }
    let approved = self.authorization.clone();
    let _ = tokio::task::spawn_blocking(move || approved.connected()).await;
  }

  #[cfg(all(test, unix))]
  fn fresh(interactive: bool) -> Self {
    #[cfg(target_os = "macos")]
    let authorization = keychain::approval::Attempt::fresh(interactive);
    Self {
      interactive,
      attempted_stored: HashSet::new(),
      captured: HashMap::new(),
      #[cfg(target_os = "macos")]
      approval_scope: None,
      #[cfg(target_os = "macos")]
      _guard: authorization.guard(),
      #[cfg(target_os = "macos")]
      authorization,
      #[cfg(target_os = "macos")]
      identities: identity_connection::PreparedIdentities::default(),
    }
  }
}

async fn wait_for_master(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  process: &mut master_ownership::PendingMaster,
  prompt_rx: &mut mpsc::Receiver<PromptRequest>,
  authentication: &mut ConnectionAuthentication,
) -> Result<Option<tokio::task::JoinHandle<String>>, RequestError> {
  let control_path = &endpoint.control_path;
  let mut authenticated = shared_session_ready(process.child(), endpoint.shared);
  let mut diagnostics = retain_diagnostics(process.child());
  let deadline = Instant::now() + MASTER_START_TIMEOUT;
  loop {
    #[cfg(target_os = "macos")]
    authentication.check_approval()?;
    // This is a master we have just started: socket publication can precede
    // readiness. Retry observations within the startup deadline, without
    // replacing any existing master or starting another authentication.
    if control_master_is_ready(target, control_path)
      .await
      .unwrap_or(false)
    {
      // Pin this attempt's socket before waiting for a credential-save answer.
      // Cancellation must terminate this master, even after ssh has forked.
      #[cfg(unix)]
      process.pin().await.map_err(RequestError::StartMaster)?;
      timeout_at(deadline, authentication.finish(stream, target))
        .await
        .map_err(|_| RequestError::MasterTimeout)??;
      state.adopt(target, endpoint, None)?;
      let mut forwards = state.forwards.lock().await;
      forwards
        .activate(&SshForwardControl { state }, target)
        .await;
      drop(forwards);
      return Ok(diagnostics.take());
    }
    if endpoint.shared
      && authenticated
        .as_mut()
        .is_some_and(|ready| ready.try_recv().is_ok())
    {
      if control_master_is_ready(target, control_path)
        .await
        .unwrap_or(false)
      {
        continue;
      }
      return Err(RequestError::SshConfig(format!(
        "OpenSSH connected without creating its configured control socket at {}. Check ControlPath and its parent directory.",
        control_path.display()
      )));
    }
    if let Some(status) = process
      .child()
      .try_wait()
      .map_err(RequestError::StartMaster)?
      && (!status.success() || endpoint.shared)
    {
      #[cfg(target_os = "macos")]
      authentication.check_approval()?;
      let message = if let Some(task) = diagnostics.take() {
        tokio::time::timeout(Duration::from_secs(1), task)
          .await
          .ok()
          .and_then(Result::ok)
          .unwrap_or_default()
      } else {
        String::new()
      };
      return Err(ssh_startup::failure_with_interaction(
        if message.is_empty() {
          status.to_string()
        } else {
          message
        },
        authentication.interactive,
      ));
    }
    if Instant::now() >= deadline {
      return Err(RequestError::MasterTimeout);
    }
    tokio::select! {
      prompt = prompt_rx.recv() => {
        let Some(prompt) = prompt else {
          return Err(RequestError::ClientClosed);
        };
        #[cfg(target_os = "macos")]
        let warning = authentication.identities.fallback_warning(&prompt.message);
        #[cfg(not(target_os = "macos"))]
        let warning = None;
        // The polling loop cannot check the deadline while an answer is pending.
        timeout_at(deadline, answer_prompt(stream, target, prompt, warning, authentication))
          .await
          .map_err(|_| RequestError::MasterTimeout)??;
      }
      () = sleep(MASTER_POLL_INTERVAL) => {}
    }
  }
}

fn retain_diagnostics(child: &mut Child) -> Option<tokio::task::JoinHandle<String>> {
  child
    .stderr
    .take()
    .map(|stderr| tokio::spawn(master_diagnostics::collect(stderr)))
}

async fn reuse_master_or_prepare(
  state: &State,
  target: &SshTarget,
  endpoint: &MasterEndpoint,
) -> Result<bool, RequestError> {
  let control_path = &endpoint.control_path;
  // The caller holds the target lock. Coordinate socket replacement with
  // listener tracking: configure may create a forward after the new master
  // is ready but before the credential save offer finishes.
  let mut forwards = state.forwards.lock().await;
  let ready = control_master_is_ready(target, control_path).await?;
  let previous = state.existing_endpoint(target)?;
  let changed = previous
    .as_ref()
    .is_some_and(|last| last.control_path != *control_path || last.shared != endpoint.shared);
  // A shared endpoint can be selected even if its old discovery hint has
  // disappeared. A private lease must never outlive that change of ownership.
  #[cfg(unix)]
  if endpoint.shared || changed || !ready {
    state.release_private_master(target)?;
  }
  if changed || !ready {
    // TCP and UDP listeners are ctld-owned, even on a private master.
    // Release both before replacing the endpoint, even if it is dead.
    forwards
      .disconnect(&SshForwardControl { state }, target)
      .await?;
    forwards.resume(target);
    state.udp_forwards.lock().await.cancel_target(target).await;
    state.agent_transports.cancel_target(target);
    if previous.is_some() {
      state
        .endpoint_registry
        .remove(&state.private_control_path(target))?;
      state
        .configured_connections
        .lock()
        .unwrap()
        .remove(&target_key(target));
    }
  }
  if ready {
    return Ok(true);
  }
  state.forget_correlation(endpoint);
  if !endpoint.shared {
    prepare_control_path(control_path)?;
  }
  Ok(false)
}

impl RequestError {
  fn code(&self) -> &'static str {
    match self {
      Self::AuthenticationRequired => "ssh_authentication_required",
      Self::VpnFailed(_) => "vpn_failed",
      Self::Codec(_) | Self::ClientClosed => "ctld_connection_error",
      Self::InvalidRequest(_) => "ctld_protocol_error",
      Self::UnsupportedPlatform(_) => "ctld_platform_unsupported",
      Self::ProtocolVersionMismatch { .. } => "ctld_protocol_version_mismatch",
      Self::UnsupportedGatewayRoute(_) => "ctld_protocol_feature_unsupported",
      Self::StartMaster(_) => "ssh_start_failed",
      Self::MasterTimeout => "ssh_timeout",
      Self::MasterFailed(_) => "ssh_authentication_failed",
      Self::MasterConnectionFailed(_) => "ssh_connection_failed",
      Self::MasterObservationFailed(_) => "ssh_status_unknown",
      Self::SshConfig(_) => "ssh_config_error",
      Self::AgentTransport(error) if agent_transport::agent_is_missing(error) => {
        "ctl_agent_not_found"
      }
      Self::AgentTransport(error) if error.kind() == io::ErrorKind::Unsupported => {
        "ctl_agent_update_required"
      }
      Self::AgentTransport(error) if error.kind() == io::ErrorKind::WouldBlock => {
        "ssh_service_capacity"
      }
      Self::AgentTransport(_) | Self::ServiceStreamClosed(_) => "ssh_transport_failed",
      Self::HostDisconnected => "ssh_host_disconnected",
      Self::DisconnectFailed(_) => "ssh_disconnect_failed",
      Self::PortForwardFailed(_) => "ssh_port_forward_failed",
      #[cfg(any(windows, test))]
      Self::WslForwardFailed(_) => "wsl_port_forward_failed",
      Self::RemoteListenerFailed(_) => "ssh_listener_discovery_failed",
      Self::RemoteAgentUpdateRequired => "ctl_agent_update_required",
    }
  }
}

async fn answer_prompt(
  stream: &mut ctl_ipc::Stream,
  target: &SshTarget,
  prompt: PromptRequest,
  warning: Option<String>,
  authentication: &mut ConnectionAuthentication,
) -> Result<(), RequestError> {
  #[cfg(target_os = "macos")]
  authentication.check_approval()?;
  let cacheable = !prompt.confirm && cacheable_prompt(&prompt.message);
  #[cfg(target_os = "macos")]
  let mut warning = warning;
  #[cfg(target_os = "macos")]
  if cacheable
    && !identity_connection::is_key_prompt(&prompt.message)
    && authentication
      .attempted_stored
      .insert(prompt.message.clone())
  {
    let target = target.clone();
    let message = prompt.message.clone();
    let authorization = authentication.authorization.clone();
    match tokio::task::spawn_blocking(move || {
      keychain::availability()?;
      keychain::load_for_connection(&target, &message, &authorization)
    })
    .await
    {
      Ok(Ok(Some(secret))) => {
        let _ = prompt.response.send(Some(secret));
        return Ok(());
      }
      Ok(Ok(None)) => warning = Some(password_fallback_warning(None)),
      Ok(Err(error)) => warning = Some(password_fallback_warning(Some(error))),
      Err(_) => {
        warning = Some(
          "The saved SSH password could not be checked. Enter it manually for this connection."
            .into(),
        );
      }
    }
  }
  #[cfg(not(target_os = "macos"))]
  let _ = (target, &authentication.attempted_stored);

  #[cfg(target_os = "macos")]
  if let Err(error) = authentication.check_approval() {
    // A previously approved credential must not switch to a native dialog,
    // another selector, or a manual-password prompt during the same attempt.
    let _ = prompt.response.send(None);
    return Err(error);
  }

  #[cfg(target_os = "macos")]
  if prompt.confirm {
    authentication.authorization.discard_cached();
  }
  if !authentication.interactive {
    let _ = prompt.response.send(None);
    return Err(RequestError::AuthenticationRequired);
  }

  let prompt_id = uuid::Uuid::new_v4().to_string();
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::Prompt {
      prompt_id: prompt_id.clone(),
      kind: if prompt.confirm {
        PromptKind::Confirm
      } else {
        PromptKind::Secret
      },
      message: prompt.message.clone(),
      warning,
    },
  )
  .await?;
  let response = match ctl_ipc::read_frame::<_, ClientMessage>(stream).await? {
    Some(ClientMessage::PromptResponse {
      prompt_id: response_id,
      response,
    }) if response_id == prompt_id => response,
    _ => return Err(RequestError::InvalidRequest("expected prompt response")),
  };
  if cacheable && let Some(secret) = &response {
    authentication
      .captured
      .insert(prompt.message, secret.clone());
  }
  let _ = prompt.response.send(response);
  Ok(())
}

#[cfg(target_os = "macos")]
fn password_fallback_warning(error: Option<keychain::Error>) -> String {
  let reason = match error {
    None => "No saved password is available for this SSH connection.".into(),
    Some(error) => {
      let access = keychain::identity::map_error(error, identities::IdentityError::ListFailed);
      if matches!(access, identities::IdentityError::ListFailed) {
        "The saved SSH password could not be read.".into()
      } else {
        access.to_string()
      }
    }
  };
  format!("{reason} Enter the password manually for this connection.")
}

#[cfg(target_os = "macos")]
async fn handle_save_offer(
  stream: &mut ctl_ipc::Stream,
  target: &SshTarget,
  captured: &mut HashMap<String, Zeroizing<String>>,
  identities: &mut identity_connection::PreparedIdentities,
) -> Result<(), RequestError> {
  if captured.is_empty() {
    return Ok(());
  }
  let policy_target = target.clone();
  let should_offer =
    tokio::task::spawn_blocking(move || keychain::should_offer_save(&policy_target))
      .await
      .ok()
      .and_then(Result::ok);
  handle_save_offer_with_policy(stream, target, captured, identities, should_offer).await
}

#[cfg(target_os = "macos")]
async fn handle_save_offer_with_policy(
  stream: &mut ctl_ipc::Stream,
  target: &SshTarget,
  captured: &mut HashMap<String, Zeroizing<String>>,
  identities: &mut identity_connection::PreparedIdentities,
  policy: Option<bool>,
) -> Result<(), RequestError> {
  // A failed access preflight is not a failed user-requested save. Keep the
  // connection usable without importing passphrases or asking to save them.
  if policy != Some(true) {
    captured.clear();
    return Ok(());
  }
  let verified = identities.verify_captured(captured).await;
  if captured.is_empty() && verified.is_empty() {
    return Ok(());
  }
  let names = captured
    .keys()
    .map(|prompt| keychain::credential_name(target, prompt))
    .chain(
      verified
        .iter()
        .map(identity_connection::VerifiedPassphrase::name),
    );
  let message = identity_connection::save_offer_message(
    &identity_connection::connection_context(target),
    names,
  );
  let response = request_ui(stream, PromptKind::CredentialSave, &message).await?;
  match response.as_deref().map(String::as_str) {
    Some("yes") => {
      let target = target.clone();
      let secrets = std::mem::take(captured);
      if let Err(error) = tokio::task::spawn_blocking(move || keychain::save(&target, &secrets))
        .await
        .map_err(|_| RequestError::InvalidRequest("keychain worker stopped"))?
      {
        report_save_error(stream, &error.to_string()).await?;
      }
      for identity in verified {
        if let Err(error) = tokio::task::spawn_blocking(move || identity.save())
          .await
          .map_err(|_| RequestError::InvalidRequest("keychain worker stopped"))?
        {
          report_save_error(stream, &error.to_string()).await?;
        }
      }
    }
    Some("never") => {
      captured.clear();
      let target = target.clone();
      if let Err(error) = tokio::task::spawn_blocking(move || keychain::never_save(&target))
        .await
        .map_err(|_| RequestError::InvalidRequest("keychain worker stopped"))?
      {
        report_save_error(stream, &error.to_string()).await?;
      }
    }
    _ => captured.clear(),
  }
  Ok(())
}

#[cfg(target_os = "macos")]
async fn report_save_error(
  stream: &mut ctl_ipc::Stream,
  message: &str,
) -> Result<(), RequestError> {
  let message = if message.contains("-34018") {
    "ctld must be signed with its application identifier entitlement before it can use the protected Keychain.".to_owned()
  } else {
    format!("Could not update the SSH credential in Keychain: {message}")
  };
  let _ = request_ui(
    stream,
    PromptKind::CredentialSaveError,
    &format!("Connected, but the credential was not saved. {message}"),
  )
  .await?;
  Ok(())
}

#[cfg(target_os = "macos")]
async fn request_ui(
  stream: &mut ctl_ipc::Stream,
  kind: PromptKind,
  message: &str,
) -> Result<Option<Zeroizing<String>>, RequestError> {
  let prompt_id = uuid::Uuid::new_v4().to_string();
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::Prompt {
      prompt_id: prompt_id.clone(),
      kind,
      message: message.to_owned(),
      warning: None,
    },
  )
  .await?;
  match ctl_ipc::read_frame::<_, ClientMessage>(stream).await? {
    Some(ClientMessage::PromptResponse {
      prompt_id: response_id,
      response,
    }) if response_id == prompt_id => Ok(response),
    _ => Err(RequestError::InvalidRequest("expected prompt response")),
  }
}

async fn handle_askpass(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  token: &str,
  message: String,
  confirm: bool,
) -> Result<(), RequestError> {
  let prompts = state
    .attempts
    .lock()
    .unwrap()
    .get(token)
    .map(|attempt| attempt.prompts.clone())
    .ok_or(RequestError::InvalidRequest("unknown askpass attempt"))?;
  let (response_tx, response_rx) = oneshot::channel();
  prompts
    .send(PromptRequest {
      message,
      confirm,
      response: response_tx,
    })
    .await
    .map_err(|_| RequestError::ClientClosed)?;
  let response = response_rx.await.map_err(|_| RequestError::ClientClosed)?;
  ctl_ipc::write_frame(stream, &ServerMessage::AskpassResponse { response }).await?;
  Ok(())
}

async fn master_status(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
) -> Result<(), RequestError> {
  validate_target(target)?;
  let lifecycle = state.target(target);
  let mut attempt = lifecycle.attempt();
  lifecycle.require_connected()?;
  let message = if let Some(endpoint) = state.existing_endpoint(target)? {
    if attempt
      .run(master_observation::observe(target, &endpoint.control_path))
      .await??
    {
      ServerMessage::MasterReady {
        control_path: endpoint.control_path,
      }
    } else {
      ServerMessage::AuthenticationRequired
    }
  } else {
    ServerMessage::AuthenticationRequired
  };
  ctl_ipc::write_frame(stream, &message).await?;
  Ok(())
}

async fn disconnect_master(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
) -> Result<(), RequestError> {
  let operation = HistoryOperation::connection(
    "af8df1fa-7a96-4e3a-84f7-8c1c505b5453",
    HistoryEvent::Disconnect,
    &target_key(target),
    history_endpoint(target),
    state
      .existing_endpoint(target)?
      .map(|endpoint| state.correlation(&endpoint)),
  );
  let result = disconnect_master_inner(stream, state, target).await;
  operation.finish(
    if result.is_ok() {
      HistoryOutcome::Succeeded
    } else {
      HistoryOutcome::Failed
    },
    result.as_ref().err().map(RequestError::code),
    None,
  );
  result
}

async fn disconnect_master_inner(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
) -> Result<(), RequestError> {
  validate_target(target)?;
  let lifecycle = state.target(target);
  // Publish cancellation before waiting for the lock held by authentication,
  // including an unanswered password or credential-save prompt.
  lifecycle.pause();
  #[cfg(target_os = "macos")]
  if let Some(approvals) = &state.approvals {
    let connection =
      state
        .endpoint(target)
        .map(|endpoint| ctl_core::observability::ConnectionContext {
          subject: target_key(target),
          endpoint: history_endpoint(target),
          correlation_id: state.correlation(&endpoint),
        });
    approvals.revoke_target(
      &keychain::approval_scope::prefix(target),
      connection.as_ref(),
    );
  }
  let _target_guard = lifecycle.lock.lock().await;
  // Releasing our local client allows finite OpenSSH idle cleanup even if a
  // later control command fails. Existing user channels remain unaffected.
  #[cfg(unix)]
  state.release_private_master(target)?;
  let mut forwards = state.forwards.lock().await;
  forwards
    .disconnect(&SshForwardControl { state }, target)
    .await?;
  state.udp_forwards.lock().await.cancel_target(target).await;
  state.agent_transports.cancel_target(target);
  let endpoint = state.existing_endpoint(target)?;
  if let Some(endpoint) = &endpoint {
    // Pin the recovered endpoint while its durable record is removed. A
    // failed disconnect must not restore discovery.
    state.remember_endpoint(target, endpoint, None);
  }
  state
    .endpoint_registry
    .remove(&state.private_control_path(target))?;
  if let Some(endpoint) = endpoint
    && !endpoint.shared
  {
    exit_master(target, &endpoint.control_path).await?;
    state.forget_correlation(&endpoint);
  }
  state
    .configured_connections
    .lock()
    .unwrap()
    .remove(&target_key(target));
  ctl_ipc::write_frame(stream, &ServerMessage::MasterDisconnected).await?;
  Ok(())
}

/// Observes our local control master, without contacting the remote host.
/// A successful observation does not prove the SSH transport or remote service
/// is healthy; an unsuccessful observation must not imply disconnection.
async fn connection_status(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
) -> Result<(), RequestError> {
  validate_target(target)?;
  let lifecycle = state.target(target);
  let message = master_observation::connection_status(&lifecycle, async {
    if let Some(endpoint) = state.existing_endpoint(target)? {
      master_observation::observe(target, &endpoint.control_path).await
    } else {
      Ok(false)
    }
  })
  .await?;
  ctl_ipc::write_frame(stream, &message).await?;
  Ok(())
}

fn exit_master_command(target: &SshTarget, control_path: &Path) -> Command {
  let mut command = ctl_core::process::background_command(SSH_PROGRAM);
  command
    .args(["-F", "none"])
    .arg("-S")
    .arg(control_path)
    .args(["-O", "exit"]);
  append_target_arguments(&mut command, target);
  command
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
  command
}

async fn exit_master(target: &SshTarget, control_path: &Path) -> Result<(), RequestError> {
  if !control_path.exists() {
    return Ok(());
  }
  let output = tokio::time::timeout(
    MASTER_CHECK_TIMEOUT,
    exit_master_command(target, control_path).output(),
  )
  .await
  .map_err(|_| RequestError::DisconnectFailed("control command timed out".into()))?
  .map_err(|error| RequestError::DisconnectFailed(error.to_string()))?;
  if output.status.success() || !control_path.exists() {
    return Ok(());
  }
  let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
  Err(RequestError::DisconnectFailed(if message.is_empty() {
    output.status.to_string()
  } else {
    message
  }))
}

async fn delete_credentials(
  stream: &mut ctl_ipc::Stream,
  target: &SshTarget,
) -> Result<(), RequestError> {
  validate_target(target)?;
  #[cfg(target_os = "macos")]
  {
    let target = target.clone();
    tokio::task::spawn_blocking(move || keychain::delete(&target))
      .await
      .map_err(|_| RequestError::InvalidRequest("keychain worker stopped"))?
      .map_err(|_| RequestError::InvalidRequest("could not delete Keychain credential"))?;
  }
  ctl_ipc::write_frame(stream, &ServerMessage::CredentialsDeleted).await?;
  Ok(())
}

async fn configure_port_forward(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: SshTarget,
  forward: LocalPortForward,
  enabled: bool,
  protocol: ProtocolVersion,
) -> Result<(), RequestError> {
  validate_target(&target)?;
  validate_forward(&forward)?;
  // No target lock here: ensure_master holds its target lock before activating
  // forwards. The registry lock serializes all listener ownership changes.
  let mut forwards = state.forwards.lock().await;
  if state.target(&target).is_paused() {
    forwards.pause(&target);
  }
  let control = SshForwardControl { state };
  let configure = forwards.configure(&control, target, forward, enabled);
  #[cfg(windows)]
  let status = tokio::select! {
    biased;
    incoming = ctl_ipc::read_frame::<_, ClientMessage>(stream) => {
      return Err(match incoming? {
        None => RequestError::ClientClosed,
        Some(_) => RequestError::InvalidRequest("unexpected message during forwarding configuration"),
      });
    },
    result = configure => result?,
  };
  #[cfg(not(windows))]
  let status = configure.await?;
  let status = status.for_protocol(protocol);
  ctl_ipc::write_frame(stream, &ServerMessage::PortForwardConfigured { status }).await?;
  Ok(())
}

async fn list_port_forwards(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
  protocol: ProtocolVersion,
) -> Result<(), RequestError> {
  validate_target(target)?;
  let mut statuses = state
    .forwards
    .lock()
    .await
    .list(&SshForwardControl { state }, target)
    .await;
  if !ctl_ipc::forwarding_protocol_supported(protocol) {
    statuses.retain(|status| status.forward.protocol.is_tcp());
  }
  let statuses = statuses
    .into_iter()
    .map(|status| status.for_protocol(protocol))
    .collect();
  ctl_ipc::write_frame(stream, &ServerMessage::PortForwards { statuses }).await?;
  Ok(())
}

async fn list_remote_listeners(
  stream: &mut ctl_ipc::Stream,
  state: &State,
  target: &SshTarget,
  protocol: ctl_ipc::PortForwardProtocol,
  passive: bool,
) -> Result<(), RequestError> {
  validate_target(target)?;
  let lifecycle = state.target(target);
  let mut attempt = lifecycle.attempt();
  lifecycle.require_connected()?;
  let _target_guard = attempt.run(lifecycle.lock.lock()).await?;
  lifecycle.require_connected()?;
  let Some(endpoint) = state.existing_endpoint(target)? else {
    ctl_ipc::write_frame(stream, &ServerMessage::AuthenticationRequired).await?;
    return Ok(());
  };
  // BatchMode cannot suppress a sharing prompt from an ask/autoask master.
  if passive && endpoint.startup == SharedMasterStartup::ExternalOnly {
    ctl_ipc::write_frame(stream, &ServerMessage::AuthenticationRequired).await?;
    return Ok(());
  }
  let control_path = endpoint.control_path;
  if !attempt
    .run(control_master_is_ready(target, &control_path))
    .await??
  {
    ctl_ipc::write_frame(stream, &ServerMessage::AuthenticationRequired).await?;
    return Ok(());
  }

  let catalog = attempt
    .run(run_listener_discovery(target, &control_path, protocol))
    .await??;
  ctl_ipc::write_frame(stream, &ServerMessage::RemoteListeners { catalog }).await?;
  Ok(())
}

fn listener_discovery_command(
  target: &SshTarget,
  control_path: &Path,
  protocol: ctl_ipc::PortForwardProtocol,
) -> Command {
  let mut command = ctl_core::process::background_command(SSH_PROGRAM);
  command
    // The route is already selected. Avoid running Match exec during refresh.
    .args(["-F", "none"])
    .arg("-S")
    .arg(control_path)
    .arg("-T")
    .args(["-o", "ControlMaster=no"])
    // The master can disappear after its readiness check. Never fall back to
    // a new direct or gateway connection during this noninteractive request.
    .args(["-o", "ProxyCommand=false"])
    .args(["-o", "ClearAllForwardings=yes"])
    .args(["-o", "ForwardAgent=no"])
    .args(["-o", "ForwardX11=no"])
    .args(["-o", "PermitLocalCommand=no"])
    .args(["-o", "RemoteCommand=none"])
    .args(["-o", "BatchMode=yes"])
    .args(["-o", "ForkAfterAuthentication=no"]);
  append_target_arguments(&mut command, target);
  command
    .arg(match protocol {
      ctl_ipc::PortForwardProtocol::Tcp => REMOTE_LISTENERS_COMMAND.to_owned(),
      ctl_ipc::PortForwardProtocol::Udp => format!("{REMOTE_LISTENERS_COMMAND} --protocol udp"),
      ctl_ipc::PortForwardProtocol::Any => format!("{REMOTE_LISTENERS_COMMAND} --protocol any"),
    })
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
  command
}

async fn run_listener_discovery(
  target: &SshTarget,
  control_path: &Path,
  protocol: ctl_ipc::PortForwardProtocol,
) -> Result<ctl_proto::TcpListenerCatalog, RequestError> {
  let mut child = listener_discovery_command(target, control_path, protocol)
    .spawn()
    .map_err(RequestError::StartMaster)?;
  let mut stdout = child.stdout.take().ok_or(RequestError::InvalidRequest(
    "listener stdout was not piped",
  ))?;
  let mut stderr = child.stderr.take().ok_or(RequestError::InvalidRequest(
    "listener stderr was not piped",
  ))?;
  let output =
    tokio::spawn(async move { read_bounded(&mut stdout, MAX_LISTENER_CATALOG_BYTES).await });
  let diagnostics = tokio::spawn(async move { read_bounded(&mut stderr, MAX_DIAGNOSTICS).await });
  let status =
    if let Ok(result) = tokio::time::timeout(LISTENER_DISCOVERY_TIMEOUT, child.wait()).await {
      result.map_err(RequestError::StartMaster)?
    } else {
      let _ = child.kill().await;
      return Err(RequestError::RemoteListenerFailed(
        "request timed out".into(),
      ));
    };
  let (output, output_overflowed) = output
    .await
    .map_err(|_| RequestError::InvalidRequest("listener output worker stopped"))?
    .map_err(RequestError::StartMaster)?;
  let (diagnostics, _) = diagnostics
    .await
    .map_err(|_| RequestError::InvalidRequest("listener diagnostics worker stopped"))?
    .map_err(RequestError::StartMaster)?;
  let diagnostics = String::from_utf8_lossy(&diagnostics).trim().to_owned();
  if output_overflowed {
    return Err(RequestError::RemoteListenerFailed(
      "ctl-agent returned too much listener data".into(),
    ));
  }
  if !status.success() {
    if listener_discovery_requires_agent_update(&diagnostics) {
      return Err(RequestError::RemoteAgentUpdateRequired);
    }
    return Err(RequestError::RemoteListenerFailed(
      if diagnostics.is_empty() {
        status.to_string()
      } else {
        diagnostics
      },
    ));
  }
  let catalog: ctl_proto::TcpListenerCatalog =
    serde_json::from_slice(&output).map_err(|error| {
      RequestError::RemoteListenerFailed(format!("invalid ctl-agent output: {error}"))
    })?;
  validate_listener_catalog(&catalog)?;
  Ok(catalog)
}

fn listener_discovery_requires_agent_update(diagnostics: &str) -> bool {
  let diagnostics = diagnostics.to_ascii_lowercase();
  diagnostics == "ctl-agent is not installed"
    || diagnostics.contains("usage: ctl-agent")
      && [
        "unrecognized subcommand 'listeners'",
        "unrecognized subcommand `listeners`",
        "unexpected argument 'listeners'",
        "unexpected argument `listeners`",
        "unexpected argument '--protocol'",
        "unexpected argument `--protocol`",
      ]
      .iter()
      .any(|message| diagnostics.contains(message))
}

async fn read_bounded(
  reader: &mut (impl tokio::io::AsyncRead + Unpin),
  maximum: usize,
) -> io::Result<(Vec<u8>, bool)> {
  use tokio::io::AsyncReadExt as _;

  let mut retained = Vec::new();
  let mut overflowed = false;
  let mut buffer = [0_u8; 4096];
  loop {
    let count = reader.read(&mut buffer).await?;
    if count == 0 {
      return Ok((retained, overflowed));
    }
    let keep = count.min(maximum.saturating_sub(retained.len()));
    retained.extend_from_slice(&buffer[..keep]);
    overflowed |= keep < count;
  }
}

fn validate_listener_catalog(catalog: &ctl_proto::TcpListenerCatalog) -> Result<(), RequestError> {
  if catalog.listeners.len() > 4096
    || catalog.warnings.len() > 32
    || catalog.listeners.iter().any(|listener| {
      listener.port == 0 || listener.bind_address.parse::<std::net::IpAddr>().is_err()
    })
    || catalog.warnings.iter().any(|warning| {
      warning.is_empty() || warning.len() > 1024 || warning.chars().any(char::is_control)
    })
  {
    return Err(RequestError::RemoteListenerFailed(
      "ctl-agent returned an invalid listener catalog".into(),
    ));
  }
  Ok(())
}

fn remote_forward_host(host: &str) -> String {
  if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
    format!("[{host}]")
  } else {
    host.to_owned()
  }
}

#[cfg(test)]
fn master_command(target: &SshTarget, endpoint: &MasterEndpoint) -> Command {
  master_command_with_identities(
    target,
    endpoint,
    #[cfg(target_os = "macos")]
    None,
  )
}

fn master_command_with_identities(
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  #[cfg(target_os = "macos")] identities: Option<&identity_connection::PreparedIdentities>,
) -> Command {
  let mut command = ctl_core::process::background_command(SSH_PROGRAM);
  #[cfg(target_os = "macos")]
  if let Some(identities) = identities {
    identities.append_options(&mut command);
  }
  if endpoint.shared {
    ssh_config_master::append_session_options(&mut command);
  } else {
    command
      .args(["-f", "-M", "-N", "-T"])
      // OpenSSH retains stderr after -f only in debug mode. Keep a bounded
      // in-memory tail so later master loss can emit a fixed, nonsecret reason.
      .arg("-v")
      .args(["-o", "ControlMaster=yes"])
      // The committed native lease suspends this timer while ctld owns the
      // connection. Keep a finite fallback after shutdown or process death.
      .args([
        "-o",
        &format!("ControlPersist={MASTER_ORPHAN_IDLE_SECONDS}"),
      ])
      // A responsive local mux socket does not prove a live remote transport.
      // Bound silent network failures so existing channels can disconnect and
      // reconnect instead of indefinitely reusing a blackholed master.
      .args(["-o", "ServerAliveInterval=10"])
      .args(["-o", "ServerAliveCountMax=3"])
      .arg("-S")
      .arg(&endpoint.control_path)
      .args(["-o", "ClearAllForwardings=yes"])
      .args(["-o", "ForwardAgent=no"])
      .args(["-o", "ForwardX11=no"])
      .args(["-o", "PermitLocalCommand=no"])
      .args(["-o", "RemoteCommand=none"])
      .args(["-o", "BatchMode=no"])
      .args(["-o", "StrictHostKeyChecking=ask"]);
  }
  append_target_arguments(&mut command, target);
  if endpoint.shared {
    command.arg(ssh_config_master::SHARED_SESSION_COMMAND);
  }
  command
}

fn start_master(
  target: &SshTarget,
  endpoint: &MasterEndpoint,
  token: &str,
  broker_socket: &Path,
  #[cfg(target_os = "macos")] identities: Option<&identity_connection::PreparedIdentities>,
) -> Result<Child, RequestError> {
  if endpoint.shared && endpoint.startup != SharedMasterStartup::Create {
    return Err(RequestError::SshConfig(
      "The configured SSH master disappeared before it could be reused. Connect again to reevaluate its configuration.".into(),
    ));
  }
  let current_executable = helper_executable::current().map_err(RequestError::StartMaster)?;
  let mut command = master_command_with_identities(
    target,
    endpoint,
    #[cfg(target_os = "macos")]
    identities,
  );
  command
    .env("CTLD_SOCKET_PATH", broker_socket)
    .env("SSH_ASKPASS", current_executable)
    .env("SSH_ASKPASS_REQUIRE", "force")
    .env("DISPLAY", "ctld-askpass")
    .env("CTLD_ASKPASS", "1")
    .env("CTLD_ASKPASS_TOKEN", token)
    .stdin(if endpoint.shared {
      Stdio::piped()
    } else {
      Stdio::null()
    })
    .stdout(if endpoint.shared {
      Stdio::piped()
    } else {
      Stdio::null()
    })
    .stderr(Stdio::piped())
    .kill_on_drop(!endpoint.shared)
    .spawn()
    .map_err(RequestError::StartMaster)
}

fn release_shared_process(mut child: Child) {
  drop(child.stdin.take());
  // Socket publication can race with cancellation. Even a missing path cannot
  // prove that killing this process is safe for other clients. Close only our
  // session and let OpenSSH apply its configured lifetime and network timeouts.
  if let Ok(runtime) = tokio::runtime::Handle::try_current() {
    runtime.spawn(async move {
      let _ = child.wait().await;
    });
  }
}

fn shared_session_ready(child: &mut Child, shared: bool) -> Option<oneshot::Receiver<()>> {
  if !shared {
    return None;
  }
  let stdout = child.stdout.take()?;
  let (ready, receiver) = oneshot::channel();
  tokio::spawn(async move {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
    let mut lines = BufReader::new(stdout.take(MAX_DIAGNOSTICS as u64)).lines();
    while let Ok(Some(line)) = lines.next_line().await {
      if line == "ctld-master-ready" {
        let _ = ready.send(());
        return;
      }
    }
  });
  Some(receiver)
}

fn prepare_control_path(control_path: &Path) -> Result<(), RequestError> {
  if let Some(parent) = control_path.parent() {
    #[cfg(unix)]
    {
      let base = parent.parent().ok_or(RequestError::InvalidRequest(
        "control path has no private base",
      ))?;
      prepare_private_directory(base).map_err(RequestError::StartMaster)?;
      prepare_private_directory(parent).map_err(RequestError::StartMaster)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(parent).map_err(RequestError::StartMaster)?;
  }
  if control_path.exists() {
    std::fs::remove_file(control_path).map_err(RequestError::StartMaster)?;
  }
  Ok(())
}

async fn control_master_is_ready(target: &SshTarget, path: &Path) -> Result<bool, RequestError> {
  master_observation::observe(target, path).await
}

fn append_target_arguments(command: &mut Command, target: &SshTarget) {
  if target
    .gateways
    .iter()
    .any(SshGateway::requires_proxy_command)
  {
    let proxy = std::env::current_exe().map_or_else(
      |_| "false".into(),
      |executable| ctl_ipc::proxy_command_with_executable(&target.gateways, &executable),
    );
    command.arg("-o").arg(format!("ProxyCommand={proxy}"));
  } else if !target.gateways.is_empty() {
    // -o respects a prior fail-closed ProxyCommand; -J rejects that combination.
    command.arg("-o").arg(format!(
      "ProxyJump={}",
      target
        .gateways
        .iter()
        .map(gateway_jump_specification)
        .collect::<Vec<_>>()
        .join(","),
    ));
  }
  if let Some(port) = target.port {
    command.args(["-p", &port.to_string()]);
  }
  if let Some(user) = &target.user {
    command.args(["-l", user]);
  }
  if let Some(identity_file) = &target.identity_file {
    command.arg("-i").arg(identity_file);
  }
  if let Some(alias) = &target.ssh_config_alias {
    if let Some(hostname) = &target.hostname {
      command.arg("-o").arg(format!("HostName={hostname}"));
    }
    command.arg("--").arg(alias);
  } else {
    command
      .arg("--")
      .arg(target.hostname.as_deref().unwrap_or(&target.destination));
  }
}

fn gateway_jump_specification(gateway: &SshGateway) -> String {
  let host = gateway.hostname.as_deref().unwrap_or(&gateway.destination);
  let host = if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
    format!("[{host}]")
  } else {
    host.to_owned()
  };
  format!(
    "{}{}{}",
    gateway
      .user
      .as_ref()
      .map(|user| format!("{user}@"))
      .unwrap_or_default(),
    host,
    gateway
      .port
      .map(|port| format!(":{port}"))
      .unwrap_or_default(),
  )
}

fn control_path(target: &SshTarget) -> PathBuf {
  control_path_for_socket(target, &ctl_ipc::socket_path())
}

fn control_path_for_socket(target: &SshTarget, daemon_socket: &Path) -> PathBuf {
  control_directory().join(control_name_for_key(&target_key(target), daemon_socket))
}

fn control_name_for_key(key: &str, daemon_socket: &Path) -> String {
  // OpenSSH adds a random suffix while binding a control socket. Keep the
  // entire path independent of potentially long runtime-directory paths.
  // Including the daemon endpoint prevents normal and development brokers
  // from sharing a master for the same destination.
  let mut hasher = Sha256::new();
  hasher.update(daemon_socket.to_string_lossy().as_bytes());
  hasher.update([0]);
  hasher.update(key.as_bytes());
  let digest = hasher.finalize();
  let mut name = String::with_capacity(32);
  for byte in &digest[..16] {
    write!(name, "{byte:02x}").expect("writing to a String cannot fail");
  }
  name
}

fn control_directory() -> PathBuf {
  #[cfg(unix)]
  return PathBuf::from("/tmp")
    .join(format!("ctld-{}", rustix::process::getuid().as_raw()))
    .join("masters");
  #[cfg(not(unix))]
  std::env::temp_dir().join("ctld-masters")
}

fn validate_target(target: &SshTarget) -> Result<(), RequestError> {
  if target.ssh_config_alias.as_ref().is_some_and(|alias| {
    alias != &target.destination
      || alias.starts_with(['-', '!'])
      || alias
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '*' | '?'))
  }) || target.destination.trim().is_empty()
    || target.destination.chars().any(char::is_control)
    || target.hostname.as_ref().is_some_and(|value| {
      value.trim().is_empty()
        || value
          .chars()
          .any(|character| character.is_control() || character.is_whitespace())
    })
    || target.user.as_ref().is_some_and(|value| {
      value.trim().is_empty()
        || value
          .chars()
          .any(|character| character.is_control() || character.is_whitespace())
    })
    || target.port == Some(0)
    || target
      .identity_file
      .as_ref()
      .is_some_and(|path| path.as_os_str().is_empty())
  {
    return Err(RequestError::InvalidRequest("invalid SSH target"));
  }
  if !ctl_ipc::has_valid_gateway_route(&target.gateways)
    || target.gateways.iter().any(invalid_gateway)
  {
    return Err(RequestError::InvalidRequest("invalid SSH gateway route"));
  }
  Ok(())
}

fn invalid_gateway(gateway: &SshGateway) -> bool {
  !gateway.has_valid_vpn_configuration()
    || gateway.destination.trim().is_empty()
    || gateway.destination.chars().any(char::is_control)
    || gateway
      .destination
      .chars()
      .any(|value| matches!(value, ',' | '@'))
    || gateway.hostname.as_ref().is_some_and(|value| {
      value.trim().is_empty()
        || value.chars().any(|value| matches!(value, ',' | '@'))
        || value
          .chars()
          .any(|character| character.is_control() || character.is_whitespace())
    })
    || gateway.user.as_ref().is_some_and(|value| {
      value.trim().is_empty()
        || value.chars().any(|value| matches!(value, ',' | '@'))
        || value
          .chars()
          .any(|character| character.is_control() || character.is_whitespace())
    })
    || gateway.port == Some(0)
    || gateway.identity_file.is_some()
    || gateway.mode == SshGatewayMode::AgentRelayOnly
    || (gateway.kind == GatewayKind::Socks5 && gateway.port.is_none())
}

fn history_endpoint(target: &SshTarget) -> ctl_core::observability::ConnectionEndpoint {
  ctl_core::observability::ConnectionEndpoint {
    destination: target.destination.clone(),
    hostname: target.hostname.clone(),
    user: target.user.clone(),
    port: target.port,
  }
}

fn target_key(target: &SshTarget) -> String {
  let bytes = serde_json::to_vec(target).expect("SSH targets are always serializable");
  Sha256::digest(bytes)
    .iter()
    .fold(String::with_capacity(64), |mut encoded, byte| {
      write!(encoded, "{byte:02x}").expect("writing to a String cannot fail");
      encoded
    })
}

fn validate_forward(forward: &LocalPortForward) -> Result<(), RequestError> {
  let valid_host = |value: &str| {
    !value.trim().is_empty()
      && value.len() <= 255
      && !value
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
  };
  if forward.forward_id.is_empty()
    || forward.forward_id.len() > 128
    || forward.forward_id.chars().any(char::is_control)
    || !matches!(forward.bind_address.as_str(), "127.0.0.1" | "::1")
    || forward.local_port == 0
    || forward.remote_port == 0
    || !valid_host(&forward.remote_host)
  {
    return Err(RequestError::InvalidRequest("invalid local port forward"));
  }
  Ok(())
}

fn cacheable_prompt(message: &str) -> bool {
  let lower = message.to_lowercase();
  lower.contains("password:") || lower.starts_with("enter passphrase for key")
}

fn is_host_confirmation(message: &str) -> bool {
  let message = message.trim_end();
  message.ends_with("Are you sure you want to continue connecting (yes/no/[fingerprint])?")
    || message.ends_with("Are you sure you want to continue connecting (yes/no)?")
}

#[cfg(unix)]
fn prepare_runtime_directory(socket_path: &Path) -> io::Result<()> {
  let directory = socket_path
    .parent()
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ctld socket has no parent"))?;
  prepare_private_directory(directory)
}

#[cfg(unix)]
fn prepare_private_directory(directory: &Path) -> io::Result<()> {
  let existed = directory.exists();
  std::fs::create_dir_all(directory)?;
  let mut metadata = std::fs::symlink_metadata(directory)?;
  if metadata.file_type().is_symlink()
    || !metadata.is_dir()
    || metadata.uid() != rustix::process::getuid().as_raw()
  {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "ctld runtime directory is not an owner-controlled directory",
    ));
  }
  if !existed {
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    metadata = std::fs::symlink_metadata(directory)?;
  }
  if metadata.permissions().mode() & 0o077 != 0 {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "ctld runtime directory is not private and owner-only",
    ));
  }
  Ok(())
}

#[cfg(unix)]
async fn bind_listener(path: &Path) -> Result<UnixListener, DaemonError> {
  let listener = match UnixListener::bind(path) {
    Ok(listener) => listener,
    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
      if tokio::net::UnixStream::connect(path).await.is_ok() {
        return Err(DaemonError::Bind {
          path: path.to_path_buf(),
          source: io::Error::new(io::ErrorKind::AddrInUse, "ctld is already running"),
        });
      }
      std::fs::remove_file(path).map_err(|source| DaemonError::Bind {
        path: path.to_path_buf(),
        source,
      })?;
      UnixListener::bind(path).map_err(|source| DaemonError::Bind {
        path: path.to_path_buf(),
        source,
      })?
    }
    Err(source) => {
      return Err(DaemonError::Bind {
        path: path.to_path_buf(),
        source,
      });
    }
  };
  std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|source| {
    DaemonError::Bind {
      path: path.to_path_buf(),
      source,
    }
  })?;
  let metadata = std::fs::symlink_metadata(path).map_err(|source| DaemonError::Bind {
    path: path.to_path_buf(),
    source,
  })?;
  if !metadata.file_type().is_socket()
    || metadata.uid() != rustix::process::getuid().as_raw()
    || metadata.permissions().mode() & 0o077 != 0
  {
    return Err(DaemonError::Bind {
      path: path.to_path_buf(),
      source: io::Error::new(io::ErrorKind::PermissionDenied, "insecure ctld endpoint"),
    });
  }
  Ok(listener)
}

#[cfg(windows)]
fn bind_listener(path: &Path) -> std::future::Ready<Result<ctl_ipc::Listener, DaemonError>> {
  std::future::ready(
    ctl_ipc::Listener::bind(path).map_err(|source| DaemonError::Bind {
      path: path.to_path_buf(),
      source,
    }),
  )
}

struct SocketGuard(PathBuf);

impl Drop for SocketGuard {
  fn drop(&mut self) {
    #[cfg(unix)]
    let _ = std::fs::remove_file(&self.0);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(unix)]
  #[tokio::test]
  async fn negotiated_persistent_requests_reuse_the_socket_and_old_contracts_close_it() {
    for protocol in [ctl_ipc::CONTRACT_V1_1_14, ctl_ipc::CONTRACT_V1_1_15] {
      let (mut client, server) = ctl_ipc::Stream::pair().unwrap();
      let worker = tokio::spawn(handle_connection(server, Arc::new(State::default())));
      ctl_ipc::write_frame(
        &mut client,
        &ClientMessage::Handshake {
          protocol: ctl_core::protocol::ProtocolOffer::new(protocol.build, protocol, &[protocol]),
        },
      )
      .await
      .unwrap();
      assert!(
        matches!(ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
        Some(ServerMessage::HandshakeAccepted { protocol_version }) if protocol_version == protocol)
      );
      let count = if ctl_ipc::persistent_requests_supported(protocol) {
        4
      } else {
        1
      };
      for _ in 0..count {
        ctl_ipc::write_frame(
          &mut client,
          &ClientMessage::MasterStatus { target: target() },
        )
        .await
        .unwrap();
        assert!(matches!(
          ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
            .await
            .unwrap(),
          Some(ServerMessage::AuthenticationRequired)
        ));
      }
      if count == 1 {
        assert!(
          ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
            .await
            .unwrap()
            .is_none()
        );
      }
      drop(client);
      tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn vpn_request_failures_are_reported_over_ipc() {
    let (mut client, server) = ctl_ipc::Stream::pair().unwrap();
    let server = tokio::spawn(handle_connection(server, Arc::new(State::default())));
    handshake(&mut client).await.unwrap();
    ctl_ipc::write_frame(
      &mut client,
      &ClientMessage::StartVpn {
        env_file: PathBuf::from("/missing/vpn.env"),
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      ctl_ipc::read_frame(&mut client).await.unwrap(),
      Some(ServerMessage::Error { code, .. }) if code == "vpn_failed"
    ));
    assert!(server.await.unwrap().is_err());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn openvpn_provider_starts_and_inventory_use_only_the_new_contract() {
    let (service, mut owner) = vpn_service::spawn();
    let state = Arc::new(State {
      vpn_service: Some(service),
      ..State::default()
    });
    for selected in [ctl_ipc::CONTRACT_V1_3_19, ctl_ipc::CONTRACT_V1_3_20] {
      let (mut client, server) = ctl_ipc::Stream::pair().unwrap();
      let server = tokio::spawn(handle_connection(server, Arc::clone(&state)));
      ctl_ipc::write_frame(
        &mut client,
        &ClientMessage::Handshake {
          protocol: ctl_core::protocol::ProtocolOffer::new(selected.build, selected, &[selected]),
        },
      )
      .await
      .unwrap();
      assert!(matches!(
        ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
        Some(ServerMessage::HandshakeAccepted { protocol_version }) if protocol_version == selected
      ));
      ctl_ipc::write_frame(&mut client, &ClientMessage::VpnStatus)
        .await
        .unwrap();
      let Some(ServerMessage::VpnStatus {
        snapshot: Some(snapshot),
        ..
      }) = ctl_ipc::read_frame(&mut client).await.unwrap()
      else {
        panic!("expected a VPN inventory");
      };
      assert_eq!(
        snapshot
          .supported_providers
          .contains(&ctl_ipc::VpnProvider::Openvpn),
        selected == ctl_ipc::CONTRACT_V1_3_20,
      );
      drop(client);
      server.await.unwrap().unwrap();
    }
    owner.shutdown().await;
    let request = ClientMessage::StartVpnConnection {
      connection: ctl_ipc::VpnConnection {
        connection_id: "fixture".into(),
        name: "Fixture".into(),
        settings: ctl_ipc::VpnSettings::Openvpn {
          config: zeroize::Zeroizing::new("fixture profile".into()),
          username: None,
          password: None,
        },
      },
    };
    assert!(validate_request_contract(&request, ctl_ipc::CONTRACT_V1_3_19).is_err());
    assert!(validate_request_contract(&request, ctl_ipc::CONTRACT_V1_3_20).is_ok());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn handshake_accepts_the_current_protocol() {
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let server = tokio::spawn(async move { handshake_server(&mut server).await });
    ctl_ipc::write_frame(
      &mut client,
      &ClientMessage::Handshake {
        protocol: ctl_ipc::protocol_offer(),
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
      Some(ServerMessage::HandshakeAccepted { protocol_version })
        if protocol_version == ctl_ipc::PROTOCOL_VERSION
    ));
    server.await.unwrap().unwrap();
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn handshake_selects_an_explicit_common_contract_below_the_client_latest() {
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let server = tokio::spawn(async move { handshake_server(&mut server).await });
    let newer = ctl_core::protocol::ProtocolVersion::new(
      ctl_ipc::PROTOCOL_VERSION.major,
      ctl_ipc::PROTOCOL_VERSION.minor,
      ctl_ipc::PROTOCOL_BUILD + 1,
    );
    ctl_ipc::write_frame(
      &mut client,
      &ClientMessage::Handshake {
        protocol: ctl_core::protocol::ProtocolOffer::new(
          ctl_ipc::PROTOCOL_BUILD + 1,
          newer,
          &[ctl_ipc::PROTOCOL_VERSION, newer],
        ),
      },
    )
    .await
    .unwrap();
    assert!(
      matches!(ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(), Some(ServerMessage::HandshakeAccepted { protocol_version }) if protocol_version == ctl_ipc::PROTOCOL_VERSION)
    );
    server.await.unwrap().unwrap();
  }

  #[cfg(unix)]
  fn compatibility_gateway(kind: GatewayKind) -> SshGateway {
    SshGateway {
      kind,
      vpn: (kind == GatewayKind::Vpn).then(|| ctl_ipc::VpnGateway {
        connection_id: "work".into(),
        socket_path: PathBuf::from("/tmp/test-vpn.sock"),
        expected_remote_id: None,
      }),
      destination: if kind == GatewayKind::Vpn {
        "work"
      } else {
        "bastion"
      }
      .into(),
      hostname: None,
      user: None,
      port: None,
      identity_file: None,
      mode: SshGatewayMode::Automatic,
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn negotiated_contract_guards_remote_routes_before_dispatch_and_retains_historical_routes()
  {
    let ssh = compatibility_gateway(GatewayKind::Ssh);
    let vpn = compatibility_gateway(GatewayKind::Vpn);
    for (protocol, gateways, supported) in [
      (ctl_ipc::CONTRACT_V1_0_12, vec![], true),
      (ctl_ipc::CONTRACT_V1_0_12, vec![ssh.clone()], true),
      (
        ctl_ipc::CONTRACT_V1_0_12,
        vec![vpn.clone(), ssh.clone()],
        true,
      ),
      (
        ctl_ipc::CONTRACT_V1_0_12,
        vec![ssh.clone(), vpn.clone()],
        false,
      ),
      (ctl_ipc::CONTRACT_V1_1_13, vec![ssh, vpn], true),
    ] {
      let (mut client, server) = ctl_ipc::Stream::pair().unwrap();
      let state = Arc::new(State::default());
      let server = tokio::spawn(handle_connection(server, state.clone()));
      ctl_ipc::write_frame(
        &mut client,
        &ClientMessage::Handshake {
          protocol: ctl_core::protocol::ProtocolOffer::new(protocol.build, protocol, &[protocol]),
        },
      )
      .await
      .unwrap();
      assert!(
        matches!(ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
        Some(ServerMessage::HandshakeAccepted {protocol_version}) if protocol_version == protocol)
      );
      ctl_ipc::write_frame(
        &mut client,
        &ClientMessage::MasterStatus {
          target: SshTarget {
            destination: format!("contract-test-{}", uuid::Uuid::new_v4()),
            gateways,
            ..target()
          },
        },
      )
      .await
      .unwrap();
      let response = ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap();
      if supported {
        assert!(matches!(
          response,
          Some(ServerMessage::AuthenticationRequired)
        ));
        server.await.unwrap().unwrap();
      } else {
        assert!(
          matches!(response, Some(ServerMessage::Error {code, message})
          if code == "ctld_protocol_feature_unsupported" && message.contains("1.1.13"))
        );
        assert!(
          matches!(server.await.unwrap(), Err(RequestError::UnsupportedGatewayRoute(selected)) if selected == protocol)
        );
        assert!(
          state.targets.lock().unwrap().is_empty(),
          "unsupported routes must never enter target lifecycle"
        );
      }
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn handshake_rejection_reports_both_protocol_versions() {
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let server = tokio::spawn(async move { handshake_server(&mut server).await });
    let old_version = ctl_core::protocol::ProtocolVersion::new(1, 0, 11);
    ctl_ipc::write_frame(
      &mut client,
      &ClientMessage::Handshake {
        protocol: ctl_core::protocol::ProtocolOffer::new(11, old_version, &[old_version]),
      },
    )
    .await
    .unwrap();
    let Some(ServerMessage::Error { code, message }) =
      ctl_ipc::read_frame(&mut client).await.unwrap()
    else {
      panic!("expected a structured handshake rejection");
    };
    assert_eq!(code, "ctld_protocol_version_mismatch");
    assert!(message.contains(&format!(
      "requires local protocol {}",
      ctl_ipc::PROTOCOL_VERSION
    )));
    assert!(message.contains(&format!("client requested {old_version}")));
    assert!(matches!(
      server.await.unwrap(),
      Err(RequestError::ProtocolVersionMismatch { expected, actual })
        if expected == ctl_ipc::PROTOCOL_VERSION && actual == old_version
    ));
  }

  fn target() -> SshTarget {
    SshTarget {
      ssh_config_alias: None,
      use_ssh_config_master: None,
      destination: "work".into(),
      hostname: Some("example.test".into()),
      user: Some("alice".into()),
      port: Some(2222),
      identity_file: Some(PathBuf::from("/keys/work key")),
      gateways: Vec::new(),
    }
  }

  fn protocol_forward(protocol: ctl_ipc::PortForwardProtocol) -> LocalPortForward {
    LocalPortForward {
      forward_id: format!("contract-{protocol:?}"),
      protocol,
      bind_address: "127.0.0.1".into(),
      local_port: 15432,
      remote_host: "localhost".into(),
      remote_port: 5432,
    }
  }

  #[test]
  fn file_services_require_the_selected_contract() {
    for selected in ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS.iter().copied() {
      for service in [
        ctl_proto::transport::Service::Ctmux,
        ctl_proto::transport::Service::Files,
      ] {
        let request = ClientMessage::OpenService {
          target: target(),
          control_path: PathBuf::from("/fixture/shared-master"),
          service,
        };
        let result = validate_request_contract(&request, selected);
        let required = if service == ctl_proto::transport::Service::Files {
          ctl_ipc::CONTRACT_V1_3_19
        } else {
          ctl_ipc::CONTRACT_V1_2_18
        };
        assert_eq!(result.is_ok(), selected >= required);
      }
    }
  }

  #[test]
  fn peer_discovery_requires_its_selected_contract() {
    for &protocol in ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS {
      assert_eq!(
        validate_request_contract(&ClientMessage::ListTailscalePeers, protocol).is_ok(),
        protocol >= ctl_ipc::CONTRACT_V1_5_23
      );
    }
  }

  #[test]
  fn forwarding_requests_require_the_selected_protocol_contract() {
    for selected in ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS.iter().copied() {
      for request in [
        ClientMessage::ListWslPortForwards,
        ClientMessage::ConfigureWslPortForward {
          forward: protocol_forward(ctl_ipc::PortForwardProtocol::Tcp),
          enabled: true,
        },
      ] {
        assert_eq!(
          validate_request_contract(&request, selected).is_ok(),
          selected >= ctl_ipc::CONTRACT_V1_5_22,
        );
      }
      let passive = ClientMessage::ListRemoteListeners {
        target: target(),
        protocol: ctl_ipc::PortForwardProtocol::Tcp,
        passive: true,
      };
      assert_eq!(
        validate_request_contract(&passive, selected).is_ok(),
        selected >= ctl_ipc::CONTRACT_V1_4_21
      );
      for protocol in [
        ctl_ipc::PortForwardProtocol::Tcp,
        ctl_ipc::PortForwardProtocol::Udp,
        ctl_ipc::PortForwardProtocol::Any,
      ] {
        for request in [
          ClientMessage::ConfigurePortForward {
            target: target(),
            forward: protocol_forward(protocol),
            enabled: true,
          },
          ClientMessage::ListRemoteListeners {
            target: target(),
            passive: false,
            protocol,
          },
        ] {
          let result = validate_request_contract(&request, selected);
          if protocol == ctl_ipc::PortForwardProtocol::Tcp || selected >= ctl_ipc::CONTRACT_V1_2_17
          {
            result.unwrap();
          } else {
            assert!(matches!(
              result,
              Err(RequestError::InvalidRequest(message)) if message.contains("1.2.17")
            ));
          }
        }
      }
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn old_forwarding_contracts_reject_udp_before_dispatch() {
    for selected in ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS
      .iter()
      .copied()
      .filter(|selected| *selected < ctl_ipc::CONTRACT_V1_2_17)
    {
      for protocol in [
        ctl_ipc::PortForwardProtocol::Udp,
        ctl_ipc::PortForwardProtocol::Any,
      ] {
        for request in [
          ClientMessage::ConfigurePortForward {
            target: target(),
            forward: protocol_forward(protocol),
            enabled: true,
          },
          ClientMessage::ListRemoteListeners {
            target: target(),
            passive: false,
            protocol,
          },
        ] {
          let state = Arc::new(State::default());
          let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
          assert!(matches!(
            handle_request(&mut server, &state, request, selected).await,
            Err(RequestError::InvalidRequest(message)) if message.contains("1.2.17")
          ));
          assert!(matches!(
            ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
            Some(ServerMessage::Error { code, message })
              if code == "ctld_protocol_error" && message.contains("1.2.17")
          ));
          assert!(
            state.targets.lock().unwrap().is_empty(),
            "unsupported forwarding must not enter the target lifecycle"
          );
        }
      }
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn forwarding_lists_keep_udp_and_any_out_of_historical_contracts() {
    let state = State::default();
    let target = target();
    {
      let mut forwards = state.forwards.lock().await;
      forwards.pause(&target);
      for protocol in [
        ctl_ipc::PortForwardProtocol::Tcp,
        ctl_ipc::PortForwardProtocol::Udp,
        ctl_ipc::PortForwardProtocol::Any,
      ] {
        let status = forwards
          .configure(
            &SshForwardControl { state: &state },
            target.clone(),
            protocol_forward(protocol),
            true,
          )
          .await
          .unwrap();
        assert_eq!(
          status.state,
          ctl_ipc::PortForwardState::WaitingForAuthentication
        );
      }
    }
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    for selected in ctl_ipc::SUPPORTED_PROTOCOL_VERSIONS.iter().copied() {
      list_port_forwards(&mut server, &state, &target, selected)
        .await
        .unwrap();
      let Some(ServerMessage::PortForwards { statuses }) =
        ctl_ipc::read_frame(&mut client).await.unwrap()
      else {
        panic!("expected a forwarding list");
      };
      let protocols: Vec<_> = statuses
        .iter()
        .map(|status| status.forward.protocol)
        .collect();
      if selected >= ctl_ipc::CONTRACT_V1_2_17 {
        assert_eq!(protocols.len(), 3);
        assert!(protocols.contains(&ctl_ipc::PortForwardProtocol::Tcp));
        assert!(protocols.contains(&ctl_ipc::PortForwardProtocol::Udp));
        assert!(protocols.contains(&ctl_ipc::PortForwardProtocol::Any));
      } else {
        assert_eq!(protocols, [ctl_ipc::PortForwardProtocol::Tcp]);
      }
    }
  }

  #[test]
  fn disconnect_exits_only_the_requested_control_master() {
    let path = Path::new("/private/tmp/ctld-test/master.sock");
    let command = exit_master_command(&target(), path);
    let args: Vec<_> = command.as_std().get_args().collect();
    assert_eq!(
      &args[..6],
      ["-F", "none", "-S", path.to_str().unwrap(), "-O", "exit"]
    );
    assert_eq!(*args.last().unwrap(), "example.test");
    assert_eq!(command.as_std().get_program(), "ssh");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn listener_discovery_missing_master_never_contacts_the_host_or_gateway() {
    for through_gateway in [false, true] {
      let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let port = listener.local_addr().unwrap().port();
      let target = SshTarget {
        hostname: Some("127.0.0.1".into()),
        port: Some(port),
        identity_file: None,
        gateways: if through_gateway {
          vec![SshGateway {
            kind: ctl_ipc::GatewayKind::Ssh,
            vpn: None,
            destination: "127.0.0.1".into(),
            hostname: None,
            user: None,
            port: Some(port),
            identity_file: None,
            mode: SshGatewayMode::Automatic,
          }]
        } else {
          Vec::new()
        },
        ..target()
      };
      let path = PathBuf::from(format!("/tmp/ctld-mux-{}", uuid::Uuid::new_v4().simple()));
      assert!(!path.exists());
      let mut command =
        listener_discovery_command(&target, &path, ctl_ipc::PortForwardProtocol::Tcp);
      assert!(command.as_std().get_args().take(2).eq(["-F", "none"]));
      let output = tokio::select! {
        biased;
        accepted = listener.accept() => {
          drop(accepted);
          panic!("listener discovery attempted fresh SSH (gateway={through_gateway})");
        }
        output = tokio::time::timeout(Duration::from_secs(5), command.output()) => output.unwrap().unwrap(),
      };
      // ProxyCommand=false may report a closed connection or a broken pipe,
      // depending on whether its exit races with OpenSSH writing its banner.
      // The listener above checks the no-fallback guarantee directly.
      let diagnostics = String::from_utf8_lossy(&output.stderr);
      assert_eq!(output.status.code(), Some(255), "{diagnostics}");
      assert!(!diagnostics.contains("Cannot specify -J with ProxyCommand"));
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn disconnect_is_idempotent_and_noninteractive_work_stays_paused() {
    let state = State::default();
    let target = SshTarget {
      destination: uuid::Uuid::new_v4().to_string(),
      ..target()
    };
    assert!(!control_path(&target).exists());
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    for _ in 0..2 {
      disconnect_master(&mut server, &state, &target)
        .await
        .unwrap();
      assert!(matches!(
        ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
          .await
          .unwrap(),
        Some(ServerMessage::MasterDisconnected)
      ));
    }
    assert!(matches!(
      master_status(&mut server, &state, &target).await,
      Err(RequestError::HostDisconnected)
    ));
    assert!(matches!(
      list_remote_listeners(
        &mut server,
        &state,
        &target,
        ctl_ipc::PortForwardProtocol::Tcp,
        false,
      )
      .await,
      Err(RequestError::HostDisconnected)
    ));
    connection_status(&mut server, &state, &target)
      .await
      .unwrap();
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap(),
      Some(ServerMessage::ConnectionStatus {
        connected: false,
        manually_disconnected: true
      })
    ));
    let other = SshTarget {
      destination: "another-host".into(),
      ..target.clone()
    };
    assert!(!state.target(&other).is_paused());
    let lifecycle = state.target(&target);
    lifecycle.resume(&mut lifecycle.attempt()).unwrap();
    master_status(&mut server, &state, &target).await.unwrap();
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap(),
      Some(ServerMessage::AuthenticationRequired)
    ));
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn disconnect_interrupts_an_unanswered_ssh_prompt_and_releases_the_target_lock() {
    let lifecycle = Arc::new(TargetLifecycle::default());
    let worker_lifecycle = Arc::clone(&lifecycle);
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let (response, response_rx) = oneshot::channel();
    let worker = tokio::spawn(async move {
      let mut attempt = worker_lifecycle.attempt();
      let _guard = worker_lifecycle.lock.lock().await;
      attempt
        .run(answer_prompt(
          &mut server,
          &target(),
          PromptRequest {
            message: "Trust host?".into(),
            confirm: true,
            response,
          },
          None,
          &mut ConnectionAuthentication::fresh(true),
        ))
        .await
    });
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap(),
      Some(ServerMessage::Prompt { .. })
    ));
    lifecycle.pause();
    assert!(matches!(
      tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .unwrap()
        .unwrap(),
      Err(RequestError::HostDisconnected)
    ));
    assert!(response_rx.await.is_err());
    assert!(lifecycle.lock.try_lock().is_ok());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn unanswered_ssh_prompt_times_out_and_releases_the_target_lock() {
    let state = State::default();
    let target = target();
    let lifecycle = state.target(&target);
    let target_guard = Arc::clone(&lifecycle.lock).lock_owned().await;
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let (prompt_tx, mut prompt_rx) = mpsc::channel(1);
    let (response, response_rx) = oneshot::channel();
    prompt_tx
      .send(PromptRequest {
        message: "Trust host?".into(),
        confirm: true,
        response,
      })
      .await
      .unwrap();

    // Stay pending while the prompt is open without running SSH or a remote shell.
    let child = Command::new("/bin/cat")
      .stdin(Stdio::piped())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .kill_on_drop(true)
      .spawn()
      .unwrap();
    let endpoint = MasterEndpoint {
      control_path: PathBuf::from(format!("ctld-auth-{}.sock", uuid::Uuid::new_v4())),
      shared: false,
      startup: SharedMasterStartup::PrivateFallback,
    };
    let worker = tokio::spawn(async move {
      let cleanup = master_ownership::CleanupBarrier::default();
      let mut process =
        master_ownership::StartupOwner::new(target_guard, &cleanup).attach(child, &endpoint);
      let result = wait_for_master(
        &mut server,
        &state,
        &target,
        &endpoint,
        &mut process,
        &mut prompt_rx,
        &mut ConnectionAuthentication::fresh(true),
      )
      .await;
      drop(process);
      cleanup.wait().await.unwrap();
      if let Err(error) = &result {
        respond_to_request_error(&mut server, error).await;
      }
      result
    });

    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap(),
      Some(ServerMessage::Prompt { .. })
    ));
    assert!(lifecycle.lock.try_lock().is_err());
    tokio::time::pause();
    tokio::time::advance(MASTER_START_TIMEOUT).await;
    tokio::time::resume();
    assert!(matches!(
      tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .expect("an unanswered prompt must time out")
        .unwrap(),
      Err(RequestError::MasterTimeout)
    ));
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
      Some(ServerMessage::Error { code, .. }) if code == "ssh_timeout"
    ));
    assert!(response_rx.await.is_err());
    assert!(lifecycle.lock.try_lock().is_ok());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn quiet_connect_is_gated_by_the_negotiated_contract_before_dispatch() {
    for protocol in [
      ctl_ipc::CONTRACT_V1_0_12,
      ctl_ipc::CONTRACT_V1_1_13,
      ctl_ipc::CONTRACT_V1_1_14,
    ] {
      let state = Arc::new(State::default());
      let target = target();
      let supported = protocol == ctl_ipc::CONTRACT_V1_1_14;
      if supported {
        state.target(&target).pause();
      }
      let (mut client, server) = ctl_ipc::Stream::pair().unwrap();
      let worker = tokio::spawn(handle_connection(server, Arc::clone(&state)));
      ctl_ipc::write_frame(
        &mut client,
        &ClientMessage::Handshake {
          protocol: ctl_core::protocol::ProtocolOffer::new(protocol.build, protocol, &[protocol]),
        },
      )
      .await
      .unwrap();
      assert!(matches!(
        ctl_ipc::read_frame::<_, ServerMessage>(&mut client).await.unwrap(),
        Some(ServerMessage::HandshakeAccepted { protocol_version }) if protocol_version == protocol
      ));
      ctl_ipc::write_frame(&mut client, &ClientMessage::EnsureMasterQuiet { target })
        .await
        .unwrap();
      let response = ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        .await
        .unwrap();
      if supported {
        assert!(
          matches!(response, Some(ServerMessage::Error { code, .. }) if code == "ssh_host_disconnected")
        );
        assert!(matches!(
          worker.await.unwrap(),
          Err(RequestError::HostDisconnected)
        ));
      } else {
        assert!(
          matches!(response, Some(ServerMessage::Error { code, .. }) if code == "ctld_protocol_error")
        );
        assert!(matches!(
          worker.await.unwrap(),
          Err(RequestError::InvalidRequest(_))
        ));
        assert_eq!(state.targets.lock().unwrap().len(), 0);
      }
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn quiet_connect_never_resumes_an_explicitly_disconnected_host() {
    let state = Arc::new(State::default());
    let target = target();
    let lifecycle = state.target(&target);
    lifecycle.pause();
    let (_client, mut server) = ctl_ipc::Stream::pair().unwrap();
    assert!(matches!(
      ensure_master_with_interaction(&mut server, state, target, false).await,
      Err(RequestError::HostDisconnected)
    ));
    assert!(lifecycle.is_paused());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn quiet_authentication_requires_user_action_without_emitting_a_prompt() {
    for (message, confirm) in [
      ("Trust host?", true),
      ("Verification code:", false),
      ("Enter passphrase for key '/keys/synthetic':", false),
    ] {
      let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
      let (response, answer) = oneshot::channel();
      let mut authentication = ConnectionAuthentication::fresh(false);
      assert!(matches!(
        answer_prompt(
          &mut server,
          &target(),
          PromptRequest {
            message: message.into(),
            confirm,
            response
          },
          None,
          &mut authentication,
        )
        .await,
        Err(RequestError::AuthenticationRequired)
      ));
      assert!(answer.await.unwrap().is_none());
      assert_eq!(authentication.captured.len(), 0);
      assert!(
        tokio::time::timeout(
          Duration::from_millis(20),
          ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        )
        .await
        .is_err()
      );
    }
  }

  #[cfg(target_os = "macos")]
  fn failed_retained_authentication() -> ConnectionAuthentication {
    let authorization = keychain::approval::Attempt::failed_retained_fixture();
    ConnectionAuthentication {
      _guard: authorization.guard(),
      authorization,
      ..ConnectionAuthentication::fresh(true)
    }
  }

  #[cfg(target_os = "macos")]
  #[tokio::test]
  async fn retained_identity_failure_requires_authentication_without_an_askpass_request() {
    let state = State::default();
    let target = target();
    let endpoint = MasterEndpoint {
      control_path: std::env::temp_dir().join(format!("ctld-unpublished-{}", uuid::Uuid::new_v4())),
      shared: false,
      startup: SharedMasterStartup::PrivateFallback,
    };
    // Model public-key-only SSH exiting after its agent refuses a signature.
    // This process never runs SSH, opens a host connection, or requests input.
    let mut child = Command::new("/bin/sh")
      .args(["-c", "exit 255"])
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::piped())
      .kill_on_drop(true)
      .spawn()
      .unwrap();
    assert_eq!(child.wait().await.unwrap().code(), Some(255));
    let cleanup = master_ownership::CleanupBarrier::default();
    let mut process = master_ownership::PendingMaster::new(
      child,
      &endpoint,
      Arc::clone(&state.target(&target).lock).lock_owned().await,
      &cleanup,
    );
    let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
    let (_prompts, mut prompt_rx) = mpsc::channel(1);
    let mut authentication = failed_retained_authentication();
    assert!(matches!(
      wait_for_master(
        &mut server,
        &state,
        &target,
        &endpoint,
        &mut process,
        &mut prompt_rx,
        &mut authentication,
      )
      .await,
      Err(RequestError::AuthenticationRequired)
    ));
    assert!(authentication.captured.is_empty());
    assert!(
      tokio::time::timeout(
        Duration::from_millis(20),
        ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
      )
      .await
      .is_err()
    );
  }

  #[cfg(target_os = "macos")]
  #[tokio::test]
  async fn failed_retained_approval_blocks_password_key_and_trust_prompt_fallbacks() {
    for (message, confirm) in [
      ("alice@example.test's password:", false),
      ("Enter passphrase for key '/keys/synthetic':", false),
      ("Trust host?", true),
    ] {
      let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
      let (response, answer) = oneshot::channel();
      let mut authentication = failed_retained_authentication();
      assert!(matches!(
        answer_prompt(
          &mut server,
          &target(),
          PromptRequest {
            message: message.into(),
            confirm,
            response,
          },
          None,
          &mut authentication,
        )
        .await,
        Err(RequestError::AuthenticationRequired)
      ));
      assert!(answer.await.unwrap_or(None).is_none());
      assert!(authentication.authorization.reuse_failed());
      assert!(authentication.attempted_stored.is_empty());
      assert!(authentication.captured.is_empty());
      assert!(
        tokio::time::timeout(
          Duration::from_millis(20),
          ctl_ipc::read_frame::<_, ServerMessage>(&mut client)
        )
        .await
        .is_err()
      );
    }
  }

  #[test]
  fn only_passwords_and_private_key_passphrases_are_cacheable() {
    assert!(cacheable_prompt("alice@example.test's password:"));
    assert!(cacheable_prompt("Enter passphrase for key '/keys/work':"));
    assert!(!cacheable_prompt("Verification code:"));
    assert!(!cacheable_prompt(
      "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
    ));
  }

  #[test]
  fn host_confirmation_detection_is_narrow() {
    assert!(is_host_confirmation(
      "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
    ));
    assert!(is_host_confirmation(
      "Are you sure you want to continue connecting (yes/no)?"
    ));
    assert!(!is_host_confirmation("Continue connecting?"));
  }

  #[cfg(target_os = "macos")]
  #[tokio::test]
  async fn unavailable_keychain_skips_saving_without_waiting_for_user_input() {
    for policy in [None, Some(false)] {
      let (_client, mut server) = ctl_ipc::Stream::pair().unwrap();
      let mut captured = HashMap::from([
        (
          "alice@example.test's password:".into(),
          Zeroizing::new("synthetic-password".into()),
        ),
        (
          "Enter passphrase for key '/keys/work key':".into(),
          Zeroizing::new("synthetic-passphrase".into()),
        ),
      ]);
      let mut identities = identity_connection::PreparedIdentities::default();
      tokio::time::timeout(
        Duration::from_secs(1),
        handle_save_offer_with_policy(
          &mut server,
          &target(),
          &mut captured,
          &mut identities,
          policy,
        ),
      )
      .await
      .unwrap()
      .unwrap();
      assert!(captured.is_empty());
    }
  }

  #[cfg(target_os = "macos")]
  #[test]
  fn password_fallback_distinguishes_missing_credential_and_keychain_failure() {
    let missing = password_fallback_warning(None);
    assert!(missing.contains("No saved password"));
    for (code, expected) in [
      (-34_018, "not authorized"),
      (-25_291, "unavailable"),
      (-25_308, "locked"),
    ] {
      let warning = password_fallback_warning(Some(ctl_keychain_client::Error(code).into()));
      assert!(warning.contains(expected));
      assert!(warning.contains("Enter the password manually"));
      assert!(!warning.contains("No saved password"));
    }
  }

  #[test]
  fn control_paths_are_stable_short_and_target_specific() {
    let daemon_socket = Path::new(
      "/var/folders/very/long/runtime/directory/that/must/not/affect/control/paths/ctld.sock",
    );
    let first = control_path_for_socket(&target(), daemon_socket);
    let second = control_path_for_socket(&target(), daemon_socket);
    let mut other = target();
    other.destination = "personal".into();
    let other = control_path_for_socket(&other, daemon_socket);

    assert_eq!(first, second);
    assert_ne!(first, other);
    let mut same_alias = target();
    same_alias.hostname = None;
    same_alias.user = None;
    same_alias.port = None;
    same_alias.identity_file = None;
    assert_ne!(first, control_path_for_socket(&same_alias, daemon_socket));
    let mut routed = target();
    routed.gateways.push(SshGateway {
      kind: ctl_ipc::GatewayKind::Ssh,
      vpn: None,
      destination: "edge.example".into(),
      hostname: None,
      user: None,
      port: None,
      identity_file: None,
      mode: SshGatewayMode::Automatic,
    });
    assert_ne!(first, control_path_for_socket(&routed, daemon_socket));
    assert_ne!(
      first,
      control_path_for_socket(&target(), Path::new("/tmp/another-ctld.sock"))
    );
    assert_eq!(first.file_name().unwrap().len(), 32);
    assert_eq!(first.parent(), Some(control_directory().as_path()));
    // Unix control sockets have a short path limit. Windows brokers reject mux
    // requests and do not impose this limit on the user's temporary directory.
    #[cfg(unix)]
    assert!(first.as_os_str().len() < 80);
  }

  #[test]
  fn unsafe_or_ambiguous_targets_are_rejected() {
    for invalid in [
      SshTarget {
        destination: String::new(),
        ..target()
      },
      SshTarget {
        hostname: Some("host with spaces".into()),
        ..target()
      },
      SshTarget {
        user: Some("bad\nuser".into()),
        ..target()
      },
      SshTarget {
        port: Some(0),
        ..target()
      },
      SshTarget {
        identity_file: Some(PathBuf::new()),
        ..target()
      },
    ] {
      assert!(validate_target(&invalid).is_err());
    }
  }

  #[test]
  fn old_listener_commands_require_an_agent_update_without_masking_other_failures() {
    assert!(listener_discovery_requires_agent_update(
      "error: unrecognized subcommand 'listeners'\n\nUsage: ctl-agent <COMMAND>"
    ));
    assert!(listener_discovery_requires_agent_update(
      "ctl-agent is not installed"
    ));
    assert!(!listener_discovery_requires_agent_update(
      "Permission denied (publickey)."
    ));
    assert!(!listener_discovery_requires_agent_update(
      "error: unrecognized subcommand 'connect'\nUsage: ctl-agent <COMMAND>"
    ));
  }

  #[test]
  fn local_forwards_are_structured_and_loopback_only() {
    let valid = LocalPortForward {
      protocol: ctl_ipc::PortForwardProtocol::Tcp,
      forward_id: "database".into(),
      bind_address: "127.0.0.1".into(),
      local_port: 15432,
      remote_host: "database.internal".into(),
      remote_port: 5432,
    };
    assert!(validate_forward(&valid).is_ok());
    assert!(
      validate_forward(&LocalPortForward {
        bind_address: "0.0.0.0".into(),
        ..valid.clone()
      })
      .is_err()
    );
    assert!(
      validate_forward(&LocalPortForward {
        remote_host: "host name".into(),
        ..valid
      })
      .is_err()
    );
    assert_eq!(remote_forward_host("127.0.0.1"), "127.0.0.1");
    assert_eq!(remote_forward_host("::1"), "[::1]");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn owner_endpoint_handshakes_and_returns_structured_request_errors() {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let directory = PathBuf::from("/tmp").join(format!("ctld-test-{}", &id[..8]));
    let socket = directory.join("ctld.sock");
    let daemon_socket = socket.clone();
    let mut daemon = tokio::spawn(async move { run(daemon_socket).await });
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
      let connected = tokio::select! {
        result = tokio::net::UnixStream::connect(&socket) => result,
        result = &mut daemon => match result {
          Ok(Err(DaemonError::Bind { source, .. }))
            if source.kind() == io::ErrorKind::PermissionDenied =>
          {
            // Some test sandboxes prohibit Unix socket creation entirely.
            let _ = std::fs::remove_dir(&directory);
            return;
          }
          result => panic!("ctld stopped during startup: {result:?}"),
        },
      };
      match connected {
        Ok(stream) => break stream,
        Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(10)).await,
        Err(error) => panic!("ctld did not start: {error}"),
      }
    };
    assert_eq!(
      std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
      0o600
    );
    ctl_ipc::write_frame(
      &mut stream,
      &ClientMessage::Handshake {
        protocol: ctl_ipc::protocol_offer(),
      },
    )
    .await
    .unwrap();
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut stream)
        .await
        .unwrap(),
      Some(ServerMessage::HandshakeAccepted { .. })
    ));
    let mut invalid = target();
    invalid.port = Some(0);
    ctl_ipc::write_frame(
      &mut stream,
      &ClientMessage::MasterStatus { target: invalid },
    )
    .await
    .unwrap();
    assert!(matches!(
      ctl_ipc::read_frame::<_, ServerMessage>(&mut stream)
        .await
        .unwrap(),
      Some(ServerMessage::Error { code, .. }) if code == "ctld_protocol_error"
    ));

    daemon.abort();
    let _ = daemon.await;
    assert!(!socket.exists());
    std::fs::remove_dir(directory).unwrap();
  }
}
