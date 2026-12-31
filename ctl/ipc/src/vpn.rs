//! Shared local VPN client for the CLI and desktop application.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::{
  ClientMessage, ConnectError, ServerMessage, VpnConnection, VpnProvider, VpnSnapshot, VpnState,
  VpnStatus,
};

/// The passive status result for a missing or stale daemon socket. The current
/// remote VPN contract carries this condition as a discovery warning.
pub const DAEMON_NOT_RUNNING_WARNING: &str =
  "The selected ctld is not running. Connect a saved VPN or start ctld to check VPN status.";

// Older remote brokers use this exact text as the passive absence signal.
#[must_use]
pub fn daemon_not_running_warning(value: &str) -> bool {
  matches!(
    value,
    DAEMON_NOT_RUNNING_WARNING
      | "The selected ctld is not running; VPN container inventory is unavailable. Connect a saved VPN or start ctld to inspect it."
  )
}

impl VpnStatus {
  /// Whether this observation is ready to route traffic. A shared VPN can
  /// be ready even if a different daemon is keeping the container alive.
  /// Validate the address on the VPN host before opening a socket.
  #[must_use]
  pub fn is_route_ready(&self) -> bool {
    self.state == VpnState::Connected
      && self.running
      && self.endpoint.is_some()
      && !self.status_unavailable
  }
}

/// Accept only a numeric loopback SOCKS5 listener on the VPN host. Parsing
/// a socket address also excludes credentials, DNS names, paths and queries.
#[must_use]
pub fn parse_loopback_endpoint(endpoint: &str) -> Option<SocketAddr> {
  endpoint
    .strip_prefix("socks5h://")
    .and_then(|address| address.parse::<SocketAddr>().ok())
    .filter(|address| address.ip().is_loopback() && address.port() != 0)
}

/// Selects this client’s VPN daemon.
#[must_use]
pub fn socket_path() -> PathBuf {
  select_socket_path(
    std::env::var_os("CTLD_VPN_SOCKET_PATH").map(PathBuf::from),
    crate::socket_path(),
  )
}

fn select_socket_path(vpn_override: Option<PathBuf>, inherited: PathBuf) -> PathBuf {
  vpn_override.unwrap_or(inherited)
}

/// A VPN client pinned to one daemon endpoint for every operation.
#[derive(Clone, Debug)]
pub struct Client {
  socket_path: PathBuf,
  daemon_executable: Option<PathBuf>,
  allow_openvpn: bool,
}

impl Client {
  #[must_use]
  pub fn new(socket_path: PathBuf) -> Self {
    Self {
      socket_path,
      daemon_executable: None,
      allow_openvpn: true,
    }
  }

  /// Selects the helper used only when this endpoint has no running daemon.
  #[must_use]
  pub fn with_daemon_executable(mut self, executable: PathBuf) -> Self {
    self.daemon_executable = Some(executable);
    self
  }

  /// Limit the broker exchange to contracts without `OpenVPN` provider values.
  /// The remote VPN gateway uses this for older SSH VPN channels so the broker
  /// limits inventory and stops atomically to the providers the caller knows.
  #[must_use]
  pub fn without_openvpn(mut self) -> Self {
    self.allow_openvpn = false;
    self
  }

  /// Starts a VPN from an existing private env file, starting ctld if necessary.
  ///
  /// # Errors
  /// Returns connection, protocol, configuration, or daemon startup failures.
  pub async fn start(&self, env_file: PathBuf) -> Result<VpnStatus, VpnError> {
    self
      .request(
        ClientMessage::StartVpn {
          env_file: std::path::absolute(env_file).map_err(VpnError::EnvFile)?,
        },
        true,
        Duration::from_secs(100),
      )
      .await
      .map(|response| response.status)
  }

  /// Starts a saved connection, starting ctld on the selected endpoint if needed.
  ///
  /// # Errors
  /// Returns connection, protocol, configuration, or daemon startup failures.
  pub async fn start_connection(&self, connection: VpnConnection) -> Result<VpnStatus, VpnError> {
    self
      .start_connection_with_snapshot(connection)
      .await
      .map(|(status, _)| status)
  }

  /// Also return the daemon's post-start inventory when the owner supplies it.
  /// Older owners send just the affected status.
  ///
  /// # Errors
  /// Returns the same validation, connection and startup failures as `start_connection`.
  pub async fn start_connection_with_snapshot(
    &self,
    connection: VpnConnection,
  ) -> Result<(VpnStatus, Option<VpnSnapshot>), VpnError> {
    connection.validate().map_err(VpnError::InvalidConnection)?;
    let tailscale = connection.provider() == VpnProvider::Tailscale;
    if tailscale {
      let capabilities = self
        .request(ClientMessage::VpnStatus, true, Duration::from_secs(15))
        .await?
        .snapshot();
      if !capabilities
        .supported_providers
        .contains(&VpnProvider::Tailscale)
      {
        return Err(VpnError::TailscaleUnsupported);
      }
    }
    self
      .request(
        ClientMessage::StartVpnConnection { connection },
        true,
        Duration::from_secs(if tailscale { 150 } else { 100 }),
      )
      .await
      .map(|response| (response.status, response.snapshot))
  }

  /// Ensures the selected owner can safely clean up a cancelled Tailscale setup.
  ///
  /// # Errors
  /// Returns an update hint for older owners, or discovery/connection errors.
  pub async fn ensure_tailscale_enrollment_supported(&self) -> Result<(), VpnError> {
    let snapshot = self.enrollment_capabilities().await?;
    // Require a complete inventory before creating an identity for a draft.
    if let Some(message) = snapshot.discovery_warnings.into_iter().next() {
      return Err(VpnError::Daemon {
        code: "vpn_discovery_incomplete".into(),
        message,
      });
    }
    Ok(())
  }

  async fn enrollment_capabilities(&self) -> Result<VpnSnapshot, VpnError> {
    let snapshot = self
      .request(ClientMessage::VpnStatus, true, Duration::from_secs(15))
      .await?
      .snapshot();
    if snapshot.supports_tailscale_enrollment
      && snapshot
        .supported_providers
        .contains(&VpnProvider::Tailscale)
    {
      Ok(snapshot)
    } else {
      Err(VpnError::Daemon {
        code: "vpn_enrollment_unsupported".into(),
        message: "Update and restart ctld to sign in before saving a Tailscale connection".into(),
      })
    }
  }

  /// Removes a stopped Tailscale identity belonging to this local owner.
  ///
  /// # Errors
  /// Returns an error for active/in-use identities, old owners, or storage errors.
  pub async fn forget_tailscale_identity(&self, connection_id: &str) -> Result<(), VpnError> {
    if connection_id.is_empty()
      || connection_id.len() > 128
      || connection_id
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
      return Err(VpnError::InvalidConnection(
        "Invalid Tailscale connection ID".into(),
      ));
    }
    self.enrollment_capabilities().await?;
    self
      .request(
        ClientMessage::ForgetTailscaleIdentity {
          connection_id: connection_id.into(),
        },
        true,
        Duration::from_secs(30),
      )
      .await
      .map(|_| ())
  }

  /// Reads VPN status without starting a daemon or searching other endpoints.
  ///
  /// # Errors
  /// Returns an error for an inaccessible daemon or invalid/late response.
  pub async fn status(&self) -> Result<VpnStatus, VpnError> {
    self
      .request(ClientMessage::VpnStatus, false, Duration::from_secs(5))
      .await
      .map(|response| response.status)
  }

  /// Releases this daemon's VPN interest without starting or stopping ctld itself.
  /// A shared container can remain available to other daemons until its timeout.
  ///
  /// # Errors
  /// Returns an error for an inaccessible daemon or invalid/late response.
  pub async fn stop(&self) -> Result<VpnStatus, VpnError> {
    self
      .request(ClientMessage::StopVpn, false, Duration::from_secs(15))
      .await
      .map(|response| response.status)
  }

  /// Lists this daemon’s connections without starting it.
  ///
  /// # Errors
  /// Returns connection, protocol, or timeout failures.
  pub async fn list(&self) -> Result<VpnSnapshot, VpnError> {
    self
      .request(ClientMessage::VpnStatus, false, Duration::from_secs(5))
      .await
      .map(Response::snapshot)
  }

  /// Discover peers using only this endpoint's already connected local leases.
  /// A missing daemon is equivalent to having no connected profiles.
  ///
  /// # Errors
  /// Returns connection, protocol, or timeout failures.
  pub async fn tailscale_peers(&self) -> Result<crate::tailscale::ManagedPeers, VpnError> {
    tokio::time::timeout(Duration::from_secs(6), async {
      let mut stream = match crate::connect_existing_at(&self.socket_path).await {
        Ok(stream) => stream,
        Err(ConnectError::Connect(error))
          if matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
          ) =>
        {
          return Ok(crate::tailscale::ManagedPeers::default());
        }
        Err(error) => return Err(error.into()),
      };
      discover_peers(&mut stream, self.allow_openvpn).await
    })
    .await
    .map_err(|_| VpnError::Timeout)?
  }

  /// Releases exactly one local connection. Legacy owners cannot stop by ID atomically,
  /// so an active legacy connection requires an update or an explicit `stop()`.
  ///
  /// # Errors
  /// Returns unsupported targeting, a target mismatch, connection, protocol,
  /// or timeout failure.
  pub async fn stop_id(&self, vpn_id: &str) -> Result<VpnStatus, VpnError> {
    self
      .stop_id_with_snapshot(vpn_id)
      .await
      .map(|(status, _)| status)
  }

  /// Return the inventory observed after an ID-specific release. The initial
  /// capability check is never used as a substitute for a post-stop snapshot.
  ///
  /// # Errors
  /// Returns the same targeting, connection and protocol failures as `stop_id`.
  pub async fn stop_id_with_snapshot(
    &self,
    vpn_id: &str,
  ) -> Result<(VpnStatus, Option<VpnSnapshot>), VpnError> {
    let snapshot = self.list().await?;
    if snapshot.supports_multiple {
      return self
        .request(
          ClientMessage::StopVpnById {
            vpn_id: vpn_id.to_owned(),
          },
          false,
          Duration::from_secs(15),
        )
        .await
        .map(|response| (response.status, response.snapshot));
    }
    if snapshot.connections.is_empty() {
      return Ok((VpnStatus::default(), None));
    }
    if snapshot.connections.len() != 1 || snapshot.connections[0].vpn_id.as_deref() != Some(vpn_id)
    {
      return Err(VpnError::Daemon {
        code: "vpn_not_found".into(),
        message: "The selected VPN is not owned by this daemon".into(),
      });
    }
    Err(VpnError::Daemon {
      code: "vpn_targeted_stop_unsupported".into(),
      message: "This daemon cannot safely disconnect a VPN by ID; update ctld, or use `ctl vpn stop` to disconnect its current VPN".into(),
    })
  }

  async fn request(
    &self,
    message: ClientMessage,
    start_daemon: bool,
    deadline: Duration,
  ) -> Result<Response, VpnError> {
    // Preparing a signed bundled helper has its own bounded verification.
    // Keep it outside the VPN exchange deadline, particularly the short
    // capabilities request made before starting Tailscale. Existing-only
    // connections remain inside the passive request deadline.
    let started = if start_daemon {
      Some(
        crate::connect_or_start_daemon_at_with_executable(
          &self.socket_path,
          self.daemon_executable.as_deref(),
        )
        .await,
      )
    } else {
      None
    };
    tokio::time::timeout(deadline, async {
      let connected = if let Some(connected) = started {
        connected
      } else {
        crate::connect_existing_at(&self.socket_path).await
      };
      let mut stream = match connected {
        Ok(stream) => stream,
        Err(ConnectError::Connect(error))
          if !start_daemon
            && matches!(
              error.kind(),
              io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
          let mut snapshot = VpnSnapshot {
            discovery_warnings: vec![DAEMON_NOT_RUNNING_WARNING.into()],
            ..VpnSnapshot::default()
          };
          if !self.allow_openvpn {
            snapshot.omit_openvpn();
          }
          return Ok(Response {
            status: VpnStatus::default(),
            snapshot: Some(snapshot),
          });
        }
        Err(error) => return Err(error.into()),
      };
      exchange(&mut stream, &message, self.allow_openvpn).await
    })
    .await
    .map_err(|_| VpnError::Timeout)?
  }
}

impl Default for Client {
  fn default() -> Self {
    Self::new(socket_path())
  }
}

/// Starts a VPN through the environment-selected daemon, starting it if needed.
///
/// # Errors
/// Returns connection, protocol, configuration, or daemon startup failures.
pub async fn start(env_file: PathBuf) -> Result<VpnStatus, VpnError> {
  Client::default().start(env_file).await
}

/// Starts saved settings through the environment-selected daemon.
///
/// # Errors
/// Returns connection, protocol, configuration, or daemon startup failures.
pub async fn start_connection(connection: VpnConnection) -> Result<VpnStatus, VpnError> {
  Client::default().start_connection(connection).await
}

/// Reads VPN status from the environment-selected daemon without starting it.
///
/// # Errors
/// Returns an error for an inaccessible daemon or invalid/late response.
pub async fn status() -> Result<VpnStatus, VpnError> {
  Client::default().status().await
}

/// Releases the environment-selected daemon's VPN interest without starting it.
///
/// # Errors
/// Returns an error for an inaccessible daemon or invalid/late response.
pub async fn stop() -> Result<VpnStatus, VpnError> {
  Client::default().stop().await
}

/// Lists connections through the environment-selected daemon.
///
/// # Errors
/// Returns connection, protocol, or timeout failures.
pub async fn list() -> Result<VpnSnapshot, VpnError> {
  Client::default().list().await
}

/// Stops a selected connection through the environment-selected daemon.
/// Active legacy owners require an update or an explicit untargeted `stop()`.
///
/// # Errors
/// Returns unsupported targeting, a target mismatch, connection, protocol,
/// or timeout failure.
pub async fn stop_id(vpn_id: &str) -> Result<VpnStatus, VpnError> {
  Client::default().stop_id(vpn_id).await
}

#[derive(Debug)]
struct Response {
  status: VpnStatus,
  snapshot: Option<VpnSnapshot>,
}

impl Response {
  fn snapshot(self) -> VpnSnapshot {
    self.snapshot.unwrap_or_else(|| {
      let status = normalize_status(self.status);
      let active = status.running || status.state != VpnState::Stopped;
      VpnSnapshot {
        connections: if active { vec![status] } else { Vec::new() },
        supports_multiple: false,
        supported_providers: vec![VpnProvider::Openconnect],
        supports_tailscale_enrollment: false,
        discovery_warnings: Vec::new(),
      }
    })
  }
}

/// Only browser sign-in links issued by the supported Tailscale control plane.
#[must_use]
pub fn is_tailscale_auth_url(value: &str) -> bool {
  if value.len() > 2048 || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
    return false;
  }
  let Ok(url) = url::Url::parse(value) else {
    return false;
  };
  url.scheme() == "https"
    && url.host_str() == Some("login.tailscale.com")
    && url.username().is_empty()
    && url.password().is_none()
    && url.port().is_none()
    && url.query().is_none()
    && url.fragment().is_none()
    && url.path().strip_prefix("/a/").is_some_and(|token| {
      !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn normalize_status(mut status: VpnStatus) -> VpnStatus {
  if (status.running || status.state != VpnState::Stopped) && status.vpn_id.is_none() {
    status.vpn_id = Some(
      status
        .connection_id
        .clone()
        .or_else(|| status.container_name.clone())
        .unwrap_or_else(|| "legacy".into()),
    );
  }
  status
}

async fn negotiate<S>(
  stream: &mut S,
  allow_openvpn: bool,
) -> Result<ctl_core::protocol::ProtocolVersion, VpnError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let mut protocol = crate::protocol_offer();
  if !allow_openvpn {
    protocol.version = crate::CONTRACT_V1_3_19;
    protocol.build = protocol.version.build;
    protocol
      .supported_versions
      .retain(|version| !crate::openvpn_supported(*version));
  }
  crate::write_frame(
    stream,
    &ClientMessage::Handshake {
      protocol: protocol.clone(),
    },
  )
  .await?;
  match crate::read_frame::<_, ServerMessage>(stream).await? {
    Some(ServerMessage::HandshakeAccepted { protocol_version }) => {
      if !protocol.accepts(protocol_version) {
        return Err(VpnError::ProtocolVersionMismatch {
          expected: protocol.version,
          actual: protocol_version,
        });
      }
      Ok(protocol_version)
    }
    Some(ServerMessage::Error { code, message }) => Err(VpnError::Daemon { code, message }),
    None => Err(VpnError::ConnectionClosed),
    Some(_) => Err(VpnError::UnexpectedResponse),
  }
}

async fn discover_peers<S>(
  stream: &mut S,
  allow_openvpn: bool,
) -> Result<crate::tailscale::ManagedPeers, VpnError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  use crate::tailscale::{BATCH_SIZE, MAX_MANAGED_PEERS, ManagedPeers};

  if negotiate(stream, allow_openvpn).await? < crate::CONTRACT_V1_5_23 {
    return Err(VpnError::TailscaleDiscoveryUnsupported);
  }
  crate::write_frame(stream, &ClientMessage::ListTailscalePeers).await?;
  let mut result = ManagedPeers::default();
  let mut remaining = MAX_MANAGED_PEERS;
  loop {
    match crate::read_frame::<_, ServerMessage>(stream).await? {
      Some(ServerMessage::TailscalePeers {
        connection_id,
        peers,
      }) => {
        if peers.len() > BATCH_SIZE
          || peers.len() > remaining
          || connection_id.is_empty()
          || connection_id.len() > 128
          || (peers.is_empty() && result.profiles.contains_key(&connection_id))
          || (!result.profiles.contains_key(&connection_id) && result.profiles.len() >= 16)
        {
          return Err(VpnError::UnexpectedResponse);
        }
        remaining -= peers.len();
        result
          .profiles
          .entry(connection_id)
          .or_default()
          .extend(peers);
      }
      Some(ServerMessage::TailscalePeersComplete { incomplete }) => {
        result.incomplete = incomplete;
        return Ok(result);
      }
      Some(ServerMessage::Error { code, message }) => {
        return Err(VpnError::Daemon { code, message });
      }
      None => return Err(VpnError::ConnectionClosed),
      Some(_) => return Err(VpnError::UnexpectedResponse),
    }
  }
}

async fn exchange<S>(
  stream: &mut S,
  message: &ClientMessage,
  allow_openvpn: bool,
) -> Result<Response, VpnError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let protocol_version = negotiate(stream, allow_openvpn).await?;
  if matches!(message, ClientMessage::StartVpnConnection { connection } if connection.provider() == VpnProvider::Openvpn)
    && !crate::openvpn_supported(protocol_version)
  {
    return Err(VpnError::OpenvpnUnsupported);
  }
  crate::write_frame(stream, message).await?;
  match crate::read_frame::<_, ServerMessage>(stream).await? {
    Some(ServerMessage::VpnStatus { status, snapshot })
      if !matches!(message, ClientMessage::ForgetTailscaleIdentity { .. }) =>
    {
      Ok(Response {
        status: normalize_status(*status),
        snapshot,
      })
    }
    Some(ServerMessage::VpnIdentityForgotten)
      if matches!(message, ClientMessage::ForgetTailscaleIdentity { .. }) =>
    {
      Ok(Response {
        status: VpnStatus::default(),
        snapshot: None,
      })
    }
    Some(ServerMessage::Error { code, message }) => Err(VpnError::Daemon { code, message }),
    None => Err(VpnError::ConnectionClosed),
    Some(_) => Err(VpnError::UnexpectedResponse),
  }
}

#[derive(Debug, thiserror::Error)]
pub enum VpnError {
  #[error("Managed Tailscale device discovery requires ctld 1.5.23. Update and restart ctld.")]
  TailscaleDiscoveryUnsupported,
  #[error("This ctld does not support Tailscale; update and restart ctld")]
  TailscaleUnsupported,
  #[error("This ctld does not support OpenVPN; update and restart ctld")]
  OpenvpnUnsupported,
  #[error("could not resolve the VPN settings file: {0}")]
  EnvFile(#[source] io::Error),
  #[error("{0}")]
  InvalidConnection(String),
  #[error(transparent)]
  Connect(#[from] ConnectError),
  #[error(transparent)]
  Codec(#[from] crate::CodecError),
  #[error("ctld closed the VPN request; update ctld to match the client and restart it")]
  ConnectionClosed,
  #[error("ctld returned an unexpected response to the VPN request")]
  UnexpectedResponse,
  #[error(
    "ctld protocol mismatch: client requires {expected}, daemon accepted {actual}; update and restart ctld"
  )]
  ProtocolVersionMismatch {
    expected: ctl_core::protocol::ProtocolVersion,
    actual: ctl_core::protocol::ProtocolVersion,
  },
  #[error("ctld error {code}: {message}")]
  Daemon { code: String, message: String },
  #[error("VPN request timed out; check its status before trying again")]
  Timeout,
  #[error("VPN management requires macOS or Linux")]
  UnsupportedPlatform,
}

impl VpnError {
  #[must_use]
  pub fn code(&self) -> &str {
    match self {
      Self::TailscaleDiscoveryUnsupported => "tailscale_discovery_unsupported",
      Self::TailscaleUnsupported | Self::OpenvpnUnsupported => "vpn_provider_unsupported",
      Self::EnvFile(_) | Self::InvalidConnection(_) => "vpn_invalid_connection",
      Self::Connect(_) => "ctld_connection_failed",
      Self::Codec(_) | Self::UnexpectedResponse => "ctld_protocol_error",
      Self::ConnectionClosed => "ctld_connection_closed",
      Self::ProtocolVersionMismatch { .. } => "ctld_protocol_version_mismatch",
      Self::Daemon { code, .. } => code,
      Self::Timeout => "vpn_timeout",
      Self::UnsupportedPlatform => "vpn_unsupported",
    }
  }
}

#[cfg(test)]
mod tests;
