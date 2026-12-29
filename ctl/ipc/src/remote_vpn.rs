//! Narrow VPN control and byte streams through an authenticated SSH account.
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use ctl_core::protocol::{ProtocolOffer, ProtocolVersion};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, BufReader, ReadBuf};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::{SshTarget, VpnConnection, VpnProvider, VpnSnapshot, VpnStatus};

pub const PROTOCOL_BUILD: u16 = 3;
pub const CONTRACT_V1_0_1: ProtocolVersion = ProtocolVersion::new(1, 0, 1);
pub const CONTRACT_V1_1_2: ProtocolVersion = ProtocolVersion::new(1, 1, 2);
pub const CONTRACT_V1_2_3: ProtocolVersion = ProtocolVersion::new(1, 2, 3);
pub const PROTOCOL_VERSION: ProtocolVersion = CONTRACT_V1_2_3;
pub const SUPPORTED_PROTOCOL_VERSIONS: &[ProtocolVersion] =
  &[CONTRACT_V1_0_1, CONTRACT_V1_1_2, CONTRACT_V1_2_3];
pub const CONTRACT: ctl_core::component::ProtocolContract =
  ctl_core::component::ProtocolContract::new(
    "ctl_remote_vpn",
    PROTOCOL_BUILD,
    PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
  );
/// Stable framing marker; the published contract is negotiated separately.
pub const PREFACE: &[u8] = b"ctl-vpn\n";
const REMOTE_COMMAND: &str = concat!(
  r#"PATH="$HOME/.tokn/ctl/bin:$HOME/.tokn/ctl/current:$PATH"; export PATH; "#,
  r#"command -v ctl-agent >/dev/null 2>&1 || { printf 'ctl-ssh-nf\n'; exit 127; }; "#,
  "exec ctl-agent vpn",
);
/// Shared startup budget for the SSH client and the remote agent's handshake.
/// Established byte streams have no startup or idle deadline.
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_DIAGNOSTICS: usize = 8192;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolSelection {
  pub protocol_version: ProtocolVersion,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub client_identity: Option<ctl_core::presence::ClientIdentity>,
}

#[must_use]
pub fn protocol_offer() -> ProtocolOffer {
  ProtocolOffer::new(
    PROTOCOL_BUILD,
    PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
  )
}

/// `OpenVPN` profiles are supported only on the new remote VPN contract.
#[must_use]
pub fn openvpn_supported(protocol: ProtocolVersion) -> bool {
  SUPPORTED_PROTOCOL_VERSIONS.contains(&protocol) && protocol >= CONTRACT_V1_2_3
}

/// Selects an explicitly implemented contract before identity or VPN input.
///
/// # Errors
/// Rejects malformed offers and peers without a common published contract.
pub async fn negotiate_contract(
  reader: &mut (impl AsyncRead + Unpin),
  writer: &mut (impl AsyncWrite + Unpin),
) -> Result<ProtocolVersion, Error> {
  let offer: ProtocolOffer = crate::read_frame(reader)
    .await?
    .ok_or(Error::ConnectionClosed("protocol offer"))?;
  let selected = offer
    .negotiate(SUPPORTED_PROTOCOL_VERSIONS)
    .ok_or(Error::UnsupportedProtocol)?;
  crate::write_frame(
    writer,
    &ProtocolSelection {
      protocol_version: selected,
      client_identity: (selected >= CONTRACT_V1_1_2)
        .then(|| ctl_core::presence::process_identity(env!("CARGO_PKG_VERSION"))),
    },
  )
  .await?;
  Ok(selected)
}

/// Advertises implemented contracts and verifies the client's explicit selection.
///
/// # Errors
/// Rejects malformed frames and selections absent from the published set.
pub async fn accept_contract(
  reader: &mut (impl AsyncRead + Unpin),
  writer: &mut (impl AsyncWrite + Unpin),
) -> Result<ProtocolVersion, Error> {
  Ok(
    accept_contract_with_client(reader, writer)
      .await?
      .protocol_version,
  )
}

/// Accepts bounded client labels only under the explicitly selected contract.
///
/// # Errors
/// Rejects malformed frames, labels and unsupported selections.
pub async fn accept_contract_with_client(
  reader: &mut (impl AsyncRead + Unpin),
  writer: &mut (impl AsyncWrite + Unpin),
) -> Result<ProtocolSelection, Error> {
  let offer = protocol_offer();
  crate::write_frame(writer, &offer).await?;
  let selection: ProtocolSelection = crate::read_frame(reader)
    .await?
    .ok_or(Error::ConnectionClosed("protocol selection"))?;
  if !offer.accepts(selection.protocol_version) {
    return Err(Error::UnsupportedProtocol);
  }
  if selection
    .client_identity
    .as_ref()
    .is_some_and(|client| !client.validate() || selection.protocol_version < CONTRACT_V1_1_2)
  {
    return Err(Error::UnsupportedProtocol);
  }
  Ok(selection)
}

/// One request per authenticated channel. Connect switches to raw bytes.
/// Intentionally omits Debug because Start contains a password.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
  List,
  Start {
    connection: VpnConnection,
  },
  Stop {
    vpn_id: String,
  },
  Connect {
    connection_id: String,
    host: String,
    port: u16,
  },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
  Snapshot { snapshot: VpnSnapshot },
  Status { status: VpnStatus },
  Connected,
  Error { code: String, message: String },
}

impl Request {
  /// Check whether these request fields belong to the negotiated contract.
  #[must_use]
  pub fn supported_by(&self, protocol: ProtocolVersion) -> bool {
    !matches!(self, Self::Start { connection } if connection.provider() == VpnProvider::Openvpn)
      || openvpn_supported(protocol)
  }

  /// Validate without returning profile secrets or supplied addresses in errors.
  ///
  /// # Errors
  /// Returns a field-only diagnostic for an invalid request.
  pub fn validate(&self) -> Result<(), String> {
    match self {
      Self::List => Ok(()),
      Self::Start { connection } => connection.validate(),
      Self::Stop { vpn_id } => validate_id(vpn_id),
      Self::Connect {
        connection_id,
        host,
        port,
      } => {
        validate_id(connection_id)?;
        if host.is_empty()
          || host.len() > 255
          || host.chars().any(|c| c.is_control() || c.is_whitespace())
          || *port == 0
        {
          return Err("Invalid VPN TCP destination".into());
        }
        Ok(())
      }
    }
  }
}

fn validate_id(id: &str) -> Result<(), String> {
  if id.is_empty() || id.len() > 128 || id.chars().any(|c| c.is_control() || c.is_whitespace()) {
    Err("Invalid VPN connection ID".into())
  } else {
    Ok(())
  }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("remote VPN I/O failed: {0}")]
  Io(#[from] io::Error),
  #[error(transparent)]
  Codec(#[from] crate::CodecError),
  #[error(transparent)]
  Daemon(#[from] crate::ConnectError),
  #[error("remote VPN request is invalid: {0}")]
  InvalidRequest(String),
  #[error("remote VPN operation failed ({code}): {message}")]
  Remote { code: String, message: String },
  #[error("Remote identity changed; no VPN credentials or requests were sent")]
  IdentityMismatch,
  #[error("The remote agent does not support VPN control; update its components")]
  UnsupportedAgent,
  #[cfg(windows)]
  #[error("{}", crate::wsl::AGENT_REQUIRED)]
  WslAgentRequired,
  #[error("No shared published remote VPN contract; update the remote components")]
  UnsupportedProtocol,
  #[error("Remote VPN operation timed out")]
  Timeout,
  #[error("remote VPN SSH channel closed during {0}")]
  ConnectionClosed(&'static str),
  #[error("Unexpected remote VPN response")]
  UnexpectedResponse,
  #[error("Remote VPN SSH channel exited unsuccessfully")]
  SshFailed,
  #[error("remote VPN SSH master disappeared; reconnect its owner")]
  MasterUnavailable,
  #[error("{source}: {diagnostics}")]
  SshDiagnostics {
    #[source]
    source: Box<Self>,
    diagnostics: String,
  },
}

impl Error {
  /// Whether a fresh channel may recover after a network interruption.
  /// Identity, protocol, SSH authentication, and configuration errors are fatal.
  #[must_use]
  pub fn is_retryable_connection(&self) -> bool {
    match self {
      Self::Io(error) | Self::Codec(crate::CodecError::Io(error)) => {
        ctl_core::connection::is_transient_io_error(error)
      }
      Self::Timeout | Self::ConnectionClosed(_) | Self::MasterUnavailable => true,
      Self::SshDiagnostics { source, .. } => source.is_retryable_connection(),
      Self::Remote { code, .. } => matches!(
        code.as_str(),
        "request_timeout" | "vpn_connection_timeout" | "vpn_timeout"
      ),
      _ => false,
    }
  }
}

#[derive(Clone, Debug)]
enum AgentTarget {
  Ssh(SshTarget),
  #[cfg(windows)]
  LocalWsl,
}

#[derive(Clone, Debug)]
pub struct Client {
  target: AgentTarget,
  expected_remote_id: Option<String>,
  control_path: Option<PathBuf>,
  proxy_executable: Option<PathBuf>,
  terminal_interaction: bool,
}

impl Client {
  #[must_use]
  pub fn new(target: SshTarget, expected_remote_id: Option<String>) -> Self {
    Self {
      target: AgentTarget::Ssh(target),
      expected_remote_id,
      control_path: None,
      proxy_executable: None,
      terminal_interaction: true,
    }
  }

  /// Run VPN operations through the Linux agent in the default distribution.
  #[cfg(windows)]
  #[must_use]
  pub fn local_wsl(expected_remote_id: Option<String>) -> Self {
    Self {
      target: AgentTarget::LocalWsl,
      expected_remote_id,
      control_path: None,
      proxy_executable: None,
      terminal_interaction: false,
    }
  }

  /// Pin to an existing master. Its disappearance cannot create a fresh SSH connection.
  #[must_use]
  pub fn with_control_path(mut self, control_path: PathBuf) -> Self {
    self.control_path = Some(control_path);
    self
  }

  /// Pin nested proxy routes to the already verified helper executable.
  #[must_use]
  pub fn with_proxy_executable(mut self, executable: PathBuf) -> Self {
    self.proxy_executable = Some(executable);
    self
  }

  /// Keep authentication and SSH diagnostics away from a UI-owned terminal.
  /// Headless failures retain bounded diagnostics in the returned error.
  #[must_use]
  pub fn with_terminal_interaction(mut self, interactive: bool) -> Self {
    self.terminal_interaction = interactive;
    self
  }

  /// # Errors
  /// Returns SSH, identity, protocol, or VPN operation failures.
  pub async fn list(&self) -> Result<VpnSnapshot, Error> {
    self
      .list_with_identity()
      .await
      .map(|(snapshot, _)| snapshot)
  }

  /// Return the inventory and the account authenticated on the same SSH channel.
  ///
  /// # Errors
  /// Returns SSH, identity, protocol, or VPN operation failures.
  pub async fn list_with_identity(
    &self,
  ) -> Result<(VpnSnapshot, ctl_proto::RemoteIdentity), Error> {
    match self.request(Request::List, Duration::from_secs(30)).await? {
      (Response::Snapshot { snapshot }, identity) => Ok((snapshot, identity)),
      _ => Err(Error::UnexpectedResponse),
    }
  }

  /// # Errors
  /// Returns SSH, identity, configuration, or VPN startup failures.
  pub async fn start_connection(&self, connection: VpnConnection) -> Result<VpnStatus, Error> {
    match self
      .request(Request::Start { connection }, Duration::from_secs(180))
      .await?
    {
      (Response::Status { status }, _) => Ok(status),
      _ => Err(Error::UnexpectedResponse),
    }
  }

  /// # Errors
  /// Returns SSH, identity, protocol, or targeted stop failures.
  pub async fn stop_id(&self, vpn_id: &str) -> Result<VpnStatus, Error> {
    match self
      .request(
        Request::Stop {
          vpn_id: vpn_id.into(),
        },
        Duration::from_secs(30),
      )
      .await?
    {
      (Response::Status { status }, _) => Ok(status),
      _ => Err(Error::UnexpectedResponse),
    }
  }

  /// Opens one TCP destination through the selected remote VPN, resolving DNS remotely.
  ///
  /// # Errors
  /// Returns SSH, identity, protocol, disconnected-VPN, or SOCKS connection failures.
  pub async fn open_connection(
    &self,
    connection_id: &str,
    host: &str,
    port: u16,
  ) -> Result<RemoteStream, Error> {
    let request = Request::Connect {
      connection_id: connection_id.into(),
      host: host.into(),
      port,
    };
    request.validate().map_err(Error::InvalidRequest)?;
    let mut stream = self.open().await?;
    match send_request(&mut stream, &request, Duration::from_secs(30)).await? {
      Response::Connected => Ok(stream),
      _ => Err(Error::UnexpectedResponse),
    }
  }

  async fn request(
    &self,
    request: Request,
    deadline: Duration,
  ) -> Result<(Response, ctl_proto::RemoteIdentity), Error> {
    request.validate().map_err(Error::InvalidRequest)?;
    let mut stream = self.open().await?;
    let response = send_request(&mut stream, &request, deadline).await?;
    Ok((response, stream.finish().await?))
  }

  async fn open(&self) -> Result<RemoteStream, Error> {
    self.open_command(self.command().await?).await
  }

  async fn open_command(&self, mut command: Command) -> Result<RemoteStream, Error> {
    command
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(if self.terminal_interaction {
        Stdio::inherit()
      } else {
        Stdio::piped()
      })
      .kill_on_drop(true);
    let mut child = command.spawn()?;
    let input = child
      .stdin
      .take()
      .ok_or_else(|| io::Error::other("SSH stdin is missing"))?;
    let output = child
      .stdout
      .take()
      .ok_or_else(|| io::Error::other("SSH stdout is missing"))?;
    let diagnostics = child.stderr.take().map(Diagnostics::start);
    let (cancel, cancelled) = oneshot::channel();
    let waiter = tokio::spawn(async move {
      tokio::select! {
        result = child.wait() => result,
        _ = cancelled => { let _ = child.start_kill(); child.wait().await }
      }
    });
    let mut stream = RemoteStream {
      input: Some(input),
      output: BufReader::new(output),
      cancel: Some(cancel),
      waiter: Some(waiter),
      identity: None,
      protocol_version: None,
      diagnostics,
    };
    let negotiated = tokio::time::timeout(STARTUP_TIMEOUT, async {
      if let Err(error) = read_preface(&mut stream).await {
        if matches!(error, Error::UnsupportedAgent)
          && let Some(Ok(status)) = stream.wait(Duration::from_secs(1)).await
          && status.code() == Some(255)
        {
          // Failed SSH setup must not offer a component update. Older agents
          // reject the VPN command with exit 2; missing agents send a marker.
          return Err(
            if self
              .control_path
              .as_ref()
              .is_some_and(|path| path.try_exists().is_ok_and(|exists| !exists))
            {
              Error::MasterUnavailable
            } else {
              Error::SshFailed
            },
          );
        }
        return Err(error);
      }
      let input = stream.input.as_mut().expect("SSH input is present");
      let protocol_version = negotiate_contract(&mut stream.output, input).await?;
      let identity = ctl_proto::read_identity(&mut stream)
        .await
        .map_err(Error::Io)?;
      Ok::<_, Error>((protocol_version, identity))
    })
    .await
    .map_err(|_| Error::Timeout)
    .and_then(std::convert::identity);
    let (protocol_version, identity) = match negotiated {
      Ok(negotiated) => negotiated,
      Err(error) => {
        stream.terminate().await;
        // WSL can print unrelated startup warnings on stderr. Preserve the
        // missing-agent result before diagnostics wrap it as a channel error.
        #[cfg(windows)]
        if matches!(self.target, AgentTarget::LocalWsl) && matches!(error, Error::UnsupportedAgent)
        {
          return Err(Error::WslAgentRequired);
        }
        return Err(stream.with_diagnostics(error).await);
      }
    };
    if self
      .expected_remote_id
      .as_ref()
      .is_some_and(|expected| expected != &identity.remote_id)
    {
      stream.terminate().await;
      return Err(stream.with_diagnostics(Error::IdentityMismatch).await);
    }
    stream.identity = Some(identity);
    stream.protocol_version = Some(protocol_version);
    Ok(stream)
  }

  async fn command(&self) -> Result<Command, Error> {
    match &self.target {
      AgentTarget::Ssh(target) => self.ssh_command(target).await,
      #[cfg(windows)]
      AgentTarget::LocalWsl => Ok(crate::wsl::agent_command(&["vpn"])),
    }
  }

  async fn ssh_command(&self, target: &SshTarget) -> Result<Command, Error> {
    validate_target(target)?;
    let mut command = if self.terminal_interaction {
      Command::new("ssh")
    } else {
      ctl_core::process::background_command("ssh")
    };
    command.args([
      "-T",
      "-o",
      "ClearAllForwardings=yes",
      "-o",
      "ForwardAgent=no",
      "-o",
      "ForwardX11=no",
      "-o",
      "PermitLocalCommand=no",
      "-o",
      "RemoteCommand=none",
      "-o",
      "ForkAfterAuthentication=no",
      "-o",
      "StdinNull=no",
    ]);
    if let Some(control_path) = &self.control_path {
      command.arg("-S").arg(control_path).args([
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPersist=no",
        "-o",
        "BatchMode=yes",
        "-o",
        "ProxyCommand=false",
      ]);
    } else {
      command.args([
        "-o",
        "ControlPath=none",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPersist=no",
      ]);
      if !self.terminal_interaction {
        command.args(["-o", "BatchMode=yes"]);
      }
      if !target.gateways.is_empty() {
        let proxy = if let Some(executable) = &self.proxy_executable {
          crate::proxy_command_with_executable(&target.gateways, executable)
        } else {
          crate::prepare_proxy_command(&target.gateways).await?
        };
        command.arg("-o").arg(format!("ProxyCommand={proxy}"));
      }
    }
    if let Some(port) = target.port {
      command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = &target.user {
      command.arg("-l").arg(user);
    }
    if let Some(identity) = &target.identity_file {
      command.arg("-i").arg(identity);
    }
    if let Some(hostname) = &target.hostname {
      command.arg("-o").arg(format!("HostName={hostname}"));
    }
    command
      .arg("--")
      .arg(
        target
          .ssh_config_alias
          .as_deref()
          .unwrap_or(&target.destination),
      )
      .arg(REMOTE_COMMAND);
    Ok(command)
  }
}

fn validate_target(target: &SshTarget) -> Result<(), Error> {
  let valid = |value: &str| {
    !value.is_empty()
      && !value.starts_with('-')
      && !value.chars().any(|c| c.is_control() || c.is_whitespace())
  };
  if !valid(&target.destination)
    || target
      .ssh_config_alias
      .as_deref()
      .is_some_and(|value| !valid(value))
    || target
      .hostname
      .as_deref()
      .is_some_and(|value| !valid(value))
    || target.user.as_deref().is_some_and(|value| !valid(value))
    || target.port == Some(0)
    || !crate::has_valid_gateway_route(&target.gateways)
  {
    return Err(Error::InvalidRequest(
      "Invalid remote VPN SSH target".into(),
    ));
  }
  Ok(())
}

async fn send_request(
  stream: &mut RemoteStream,
  request: &Request,
  deadline: Duration,
) -> Result<Response, Error> {
  if !request.supported_by(stream.protocol_version()) {
    return Err(Error::Remote {
      code: "remote_vpn_components_update_required".into(),
      message: "The remote agent does not support OpenVPN; update the remote components".into(),
    });
  }
  tokio::time::timeout(deadline, async {
    crate::write_frame(stream, request).await?;
    match crate::read_frame(stream).await? {
      Some(Response::Error { code, message }) => Err(Error::Remote { code, message }),
      Some(response) => Ok(response),
      None => Err(Error::ConnectionClosed("request response")),
    }
  })
  .await
  .map_err(|_| Error::Timeout)?
}

async fn read_preface(reader: &mut (impl AsyncRead + Unpin)) -> Result<(), Error> {
  let mut suffix = Vec::with_capacity(32);
  for _ in 0..64 * 1024 {
    let byte = match reader.read_u8().await {
      Ok(byte) => byte,
      Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
        return Err(Error::UnsupportedAgent);
      }
      Err(error) => return Err(error.into()),
    };
    suffix.push(byte);
    if suffix.ends_with(PREFACE) {
      return Ok(());
    }
    if suffix.ends_with(b"ctl-ssh-nf\n")
      || (byte == b'\n'
        && suffix
          .windows(b"ctl-vpn-".len())
          .any(|window| window == b"ctl-vpn-"))
    {
      return Err(Error::UnsupportedAgent);
    }
    if suffix.len() > 32 {
      suffix.remove(0);
    }
  }
  Err(Error::UnsupportedAgent)
}

/// A connection-owned SSH process. Dropping it kills and reaps that process.
pub struct RemoteStream {
  input: Option<ChildStdin>,
  output: BufReader<ChildStdout>,
  cancel: Option<oneshot::Sender<()>>,
  waiter: Option<JoinHandle<io::Result<ExitStatus>>>,
  identity: Option<ctl_proto::RemoteIdentity>,
  protocol_version: Option<ProtocolVersion>,
  diagnostics: Option<Diagnostics>,
}

impl RemoteStream {
  /// Published contract selected for this channel, separate from advertisements.
  ///
  /// # Panics
  /// Panics if the private verified-stream construction invariant is violated.
  #[must_use]
  pub fn protocol_version(&self) -> ProtocolVersion {
    self
      .protocol_version
      .expect("contract is negotiated before returning a remote stream")
  }
  /// The authenticated account identity checked before opening this stream.
  ///
  /// # Panics
  /// Panics if the private verified-stream construction invariant is violated.
  #[must_use]
  pub fn identity(&self) -> &ctl_proto::RemoteIdentity {
    self
      .identity
      .as_ref()
      .expect("identity is verified before returning a remote stream")
  }

  async fn terminate(&mut self) {
    self.input.take();
    if let Some(cancel) = self.cancel.take() {
      let _ = cancel.send(());
    }
    let _ = self.wait(Duration::from_secs(3)).await;
  }

  async fn wait(&mut self, deadline: Duration) -> Option<io::Result<ExitStatus>> {
    let waiter = self.waiter.as_mut()?;
    match tokio::time::timeout(deadline, waiter).await {
      Ok(result) => {
        self.waiter = None;
        Some(
          result
            .map_err(io::Error::other)
            .and_then(std::convert::identity),
        )
      }
      Err(_) => None,
    }
  }

  async fn with_diagnostics(&mut self, error: Error) -> Error {
    let Some(diagnostics) = self.diagnostics.as_mut() else {
      return error;
    };
    let diagnostics = diagnostics.finish().await;
    if diagnostics.is_empty() {
      error
    } else {
      Error::SshDiagnostics {
        source: Box::new(error),
        diagnostics,
      }
    }
  }

  async fn finish(mut self) -> Result<ctl_proto::RemoteIdentity, Error> {
    self.input.take();
    match self.wait(Duration::from_secs(5)).await {
      Some(result) => {
        let status = result?;
        if status.success() {
          self.identity.take().ok_or(Error::UnexpectedResponse)
        } else {
          Err(self.with_diagnostics(Error::SshFailed).await)
        }
      }
      None => Err(self.with_diagnostics(Error::Timeout).await),
    }
  }
}

/// Drain for the channel's whole lifetime, retaining only a bounded prefix.
/// Dropping a cancelled startup or live stream also cancels its drain task.
struct Diagnostics {
  bytes: Arc<Mutex<Vec<u8>>>,
  task: Option<JoinHandle<()>>,
}

impl Diagnostics {
  fn start(mut stderr: ChildStderr) -> Self {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let retained = Arc::clone(&bytes);
    let task = tokio::spawn(async move {
      let mut buffer = [0; 4096];
      while let Ok(count) = stderr.read(&mut buffer).await {
        if count == 0 {
          break;
        }
        let mut bytes = retained
          .lock()
          .unwrap_or_else(std::sync::PoisonError::into_inner);
        let keep = count.min(MAX_DIAGNOSTICS.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..keep]);
      }
    });
    Self {
      bytes,
      task: Some(task),
    }
  }

  async fn finish(&mut self) -> String {
    if let Some(task) = self.task.as_mut() {
      let timed_out = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .is_err();
      if let Some(task) = self.task.take()
        && timed_out
      {
        task.abort();
      }
    }
    let bytes = self
      .bytes
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    String::from_utf8_lossy(&bytes)
      .chars()
      .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
      .collect::<String>()
      .trim()
      .to_owned()
  }
}

impl Drop for Diagnostics {
  fn drop(&mut self) {
    if let Some(task) = &self.task {
      task.abort();
    }
  }
}

impl Drop for RemoteStream {
  fn drop(&mut self) {
    if let Some(cancel) = self.cancel.take() {
      let _ = cancel.send(());
    }
  }
}

impl AsyncRead for RemoteStream {
  fn poll_read(
    mut self: Pin<&mut Self>,
    cx: &mut Context<'_>,
    buf: &mut ReadBuf<'_>,
  ) -> Poll<io::Result<()>> {
    Pin::new(&mut self.output).poll_read(cx, buf)
  }
}

impl AsyncWrite for RemoteStream {
  fn poll_write(
    mut self: Pin<&mut Self>,
    cx: &mut Context<'_>,
    bytes: &[u8],
  ) -> Poll<io::Result<usize>> {
    match &mut self.input {
      Some(input) => Pin::new(input).poll_write(cx, bytes),
      None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
    }
  }
  fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    match &mut self.input {
      Some(input) => Pin::new(input).poll_flush(cx),
      None => Poll::Ready(Ok(())),
    }
  }
  fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    // Tokio ChildStdin::shutdown is a no-op on Unix; dropping the pipe sends EOF.
    match self.as_mut().poll_flush(cx) {
      Poll::Ready(Ok(())) => {
        self.input.take();
        Poll::Ready(Ok(()))
      }
      result => result,
    }
  }
}

#[cfg(test)]
mod tests;
