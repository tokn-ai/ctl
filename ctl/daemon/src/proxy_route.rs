//! OpenSSH `ProxyCommand` helper for ordered SSH, SOCKS5, and managed VPN routes.
use std::ffi::OsStr;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::Duration;

use ctl_ipc::{ClientMessage, GatewayKind, ServerMessage, SshGateway, SshTarget, VpnGateway};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use zeroize::Zeroizing;

trait ProxyStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> ProxyStream for T {}
type Stream = Box<dyn ProxyStream>;

#[cfg(test)]
mod vpn_tests;

/// Only fixed, locally generated details may be printed by the proxy helper.
/// Underlying I/O and daemon errors can include private configuration.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct RouteFailure(&'static str);

fn failure(detail: &'static str) -> io::Error {
  io::Error::other(RouteFailure(detail))
}

/// Safe diagnostic for the SSH client's stderr, separate from the byte stream.
#[must_use]
pub fn diagnostic(error: &io::Error) -> &'static str {
  if let Some(detail) = error
    .get_ref()
    .and_then(|cause| cause.downcast_ref::<RouteFailure>())
  {
    return detail.0;
  }
  match error.kind() {
    io::ErrorKind::ConnectionRefused => "The proxy refused the connection.",
    io::ErrorKind::TimedOut => "The proxy connection timed out.",
    io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof => {
      "The proxy closed the connection."
    }
    _ => "The SSH proxy connection failed. Check the VPN or gateway.",
  }
}

struct ChildPipe {
  child: Child,
  stdin: Option<ChildStdin>,
  stdout: ChildStdout,
}

impl AsyncRead for ChildPipe {
  fn poll_read(
    mut self: Pin<&mut Self>,
    context: &mut Context<'_>,
    buffer: &mut ReadBuf<'_>,
  ) -> Poll<io::Result<()>> {
    Pin::new(&mut self.stdout).poll_read(context, buffer)
  }
}

impl AsyncWrite for ChildPipe {
  fn poll_write(
    mut self: Pin<&mut Self>,
    context: &mut Context<'_>,
    buffer: &[u8],
  ) -> Poll<io::Result<usize>> {
    match &mut self.stdin {
      Some(input) => Pin::new(input).poll_write(context, buffer),
      None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
    }
  }
  fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
    match &mut self.stdin {
      Some(input) => Pin::new(input).poll_flush(context),
      None => Poll::Ready(Ok(())),
    }
  }
  fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
    if let Some(input) = &mut self.stdin {
      match Pin::new(input).poll_flush(context) {
        Poll::Pending => return Poll::Pending,
        Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
        Poll::Ready(Ok(())) => {}
      }
    }
    self.stdin.take();
    Poll::Ready(Ok(()))
  }
}

impl Drop for ChildPipe {
  fn drop(&mut self) {
    let _ = self.child.start_kill();
  }
}

fn child_pipe(mut child: Child) -> io::Result<Stream> {
  let stdin = child
    .stdin
    .take()
    .ok_or_else(|| io::Error::other("proxy stdin missing"))?;
  let stdout = child
    .stdout
    .take()
    .ok_or_else(|| io::Error::other("proxy stdout missing"))?;
  Ok(Box::new(ChildPipe {
    child,
    stdin: Some(stdin),
    stdout,
  }))
}

fn host_port(host: &str, port: u16) -> String {
  if host.contains(':') && !host.starts_with('[') {
    format!("[{host}]:{port}")
  } else {
    format!("{host}:{port}")
  }
}

async fn connect(gateways: &[SshGateway], host: &str, port: u16) -> io::Result<Stream> {
  let Some((gateway, prefix)) = gateways.split_last() else {
    return Ok(Box::new(
      tokio::net::TcpStream::connect(host_port(host, port)).await?,
    ));
  };
  if super::invalid_gateway(gateway) {
    return Err(io::Error::other("invalid proxy gateway"));
  }
  let endpoint = gateway.hostname.as_deref().unwrap_or(&gateway.destination);
  match gateway.kind {
    GatewayKind::Ssh => {
      let mut command = Command::new("ssh");
      command
        .args(["-T", "-W", &host_port(host, port)])
        .args(["-o", "ControlPath=none"])
        .args(["-o", "ControlMaster=no"])
        .args(["-o", "ControlPersist=no"])
        .args(["-o", "ForkAfterAuthentication=no"])
        .args(["-o", "StdinNull=no"])
        .args(["-o", "ClearAllForwardings=yes"])
        .args(["-o", "ForwardAgent=no"])
        .args(["-o", "ForwardX11=no"])
        .args(["-o", "PermitLocalCommand=no"])
        .args(["-o", "RemoteCommand=none"]);
      gateway_prompt_policy(
        &mut command,
        std::env::var_os("SSH_ASKPASS_REQUIRE").as_deref(),
      );
      if !prefix.is_empty() {
        let executable = crate::helper_executable::current()?;
        let proxy = ctl_ipc::proxy_command_with_executable(prefix, &executable);
        command.arg("-o").arg(format!("ProxyCommand={proxy}"));
      }
      if let Some(port) = gateway.port {
        command.args(["-p", &port.to_string()]);
      }
      if let Some(user) = &gateway.user {
        command.args(["-l", user]);
      }
      if let Some(hostname) = &gateway.hostname {
        command.arg("-o").arg(format!("HostName={hostname}"));
      }
      command
        .arg("--")
        .arg(&gateway.destination)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
      child_pipe(command.spawn()?)
    }
    GatewayKind::Socks5 => {
      let mut stream = Box::pin(connect(prefix, endpoint, gateway.port.unwrap_or(1080))).await?;
      socks_connect(&mut stream, gateway, host, port).await?;
      Ok(stream)
    }
    GatewayKind::Vpn => {
      let vpn = gateway
        .vpn
        .as_ref()
        .ok_or_else(|| io::Error::other("VPN gateway reference is missing"))?;
      if !prefix.is_empty() {
        let owner = ctl_ipc::vpn_owner_target(gateways, gateways.len() - 1)
          .ok_or_else(|| io::Error::other("VPN must be first or follow an SSH host"))?;
        let control_path = prepared_vpn_owner_master(&owner).await?;
        let client = ctl_ipc::remote_vpn::Client::new(owner, vpn.expected_remote_id.clone())
          .with_control_path(control_path);
        return Ok(Box::new(
          client
            .open_connection(&vpn.connection_id, host, port)
            .await
            .map_err(io::Error::other)?,
        ));
      }
      let endpoint = vpn_endpoint(vpn).await?;
      let mut stream: Stream = Box::new(tokio::net::TcpStream::connect(endpoint).await.map_err(
        |_| failure("Could not reach the local VPN proxy. Check the VPN status and reconnect."),
      )?);
      socks_connect(&mut stream, gateway, host, port).await?;
      Ok(stream)
    }
  }
}

/// Reuse only the owner's explicitly prepared connection on this helper's broker.
/// A proxy carries target SSH bytes, so it cannot prompt or start another owner.
async fn prepared_vpn_owner_master(owner: &SshTarget) -> io::Result<PathBuf> {
  tokio::time::timeout(Duration::from_secs(15), async {
    // CTLD_SOCKET_PATH is inherited from the broker that launched this helper.
    // Querying MasterStatus also respects its disconnect policy and registry.
    let mut broker = ctl_ipc::connect_existing().await.map_err(|error| {
      io::Error::other(format!(
        "Could not find the VPN SSH host's prepared connection: {error}"
      ))
    })?;
    ctl_ipc::write_frame(
      &mut broker,
      &ClientMessage::Handshake {
        protocol: ctl_ipc::protocol_offer(),
      },
    )
    .await
    .map_err(io::Error::other)?;
    match ctl_ipc::read_frame::<_, ServerMessage>(&mut broker)
      .await
      .map_err(io::Error::other)?
    {
      Some(ServerMessage::HandshakeAccepted { protocol_version })
        if ctl_ipc::protocol_offer().accepts(protocol_version)
          && ctl_ipc::gateway_route_supported(&owner.gateways, protocol_version) => {}
      Some(ServerMessage::Error { message, .. }) => return Err(io::Error::other(message)),
      _ => {
        return Err(io::Error::other(
          "The VPN SSH host's broker returned an incompatible handshake",
        ));
      }
    }
    ctl_ipc::write_frame(
      &mut broker,
      &ClientMessage::MasterStatus {
        target: owner.clone(),
      },
    )
    .await
    .map_err(io::Error::other)?;
    match ctl_ipc::read_frame::<_, ServerMessage>(&mut broker)
      .await
      .map_err(io::Error::other)?
    {
      Some(ServerMessage::MasterReady { control_path }) if control_path.is_absolute() => {
        Ok(control_path)
      }
      Some(ServerMessage::AuthenticationRequired) => Err(io::Error::new(
        io::ErrorKind::NotConnected,
        "The VPN SSH host needs authentication. Reconnect the host before using its VPN route.",
      )),
      Some(ServerMessage::Error { message, .. }) => Err(io::Error::other(message)),
      _ => Err(io::Error::other(
        "The VPN SSH host's broker closed or returned an invalid connection status",
      )),
    }
  })
  .await
  .map_err(|_| {
    io::Error::new(
      io::ErrorKind::TimedOut,
      "Checking the VPN SSH host's prepared connection timed out",
    )
  })?
}

async fn vpn_endpoint(vpn: &VpnGateway) -> io::Result<SocketAddr> {
  let snapshot = ctl_ipc::vpn::Client::new(vpn.socket_path.clone())
    .list()
    .await
    .map_err(|_| failure("Could not read VPN status from ctld."))?;
  let mut matches = snapshot
    .connections
    .iter()
    .filter(|status| status.connection_id.as_deref() == Some(&vpn.connection_id));
  let unavailable = || failure("The selected VPN is not connected. Reconnect it and try again.");
  let status = matches.next().ok_or_else(unavailable)?;
  if matches.next().is_some() || !status.is_route_ready() {
    return Err(unavailable());
  }
  status
    .endpoint
    .as_deref()
    .and_then(ctl_ipc::vpn::parse_loopback_endpoint)
    .ok_or_else(|| failure("The selected VPN has an invalid loopback SOCKS5 endpoint."))
}

async fn socks_connect(
  stream: &mut Stream,
  gateway: &SshGateway,
  host: &str,
  port: u16,
) -> io::Result<()> {
  let authenticated = gateway.user.is_some();
  stream
    .write_all(if authenticated {
      &[5, 1, 2]
    } else {
      &[5, 1, 0]
    })
    .await?;
  let mut reply = [0; 2];
  stream.read_exact(&mut reply).await?;
  if reply[0] != 5 || reply[1] != if authenticated { 2 } else { 0 } {
    return Err(failure("SOCKS5 proxy rejected the authentication method"));
  }
  if let Some(user) = &gateway.user {
    let password = askpass(gateway).await?;
    if user.len() > 255 || password.len() > 255 {
      return Err(io::Error::other("SOCKS5 credentials exceed 255 bytes"));
    }
    let user_len =
      u8::try_from(user.len()).map_err(|_| io::Error::other("SOCKS5 username is too long"))?;
    let password_len =
      u8::try_from(password.len()).map_err(|_| io::Error::other("SOCKS5 password is too long"))?;
    let mut request = vec![1, user_len];
    request.extend_from_slice(user.as_bytes());
    request.push(password_len);
    request.extend_from_slice(password.as_bytes());
    stream.write_all(&request).await?;
    request.fill(0);
    stream.read_exact(&mut reply).await?;
    if reply != [1, 0] {
      return Err(failure("SOCKS5 authentication failed"));
    }
  }
  let address = if let Ok(ip) = host.parse::<IpAddr>() {
    match ip {
      IpAddr::V4(ip) => {
        let mut bytes = vec![1];
        bytes.extend_from_slice(&ip.octets());
        bytes
      }
      IpAddr::V6(ip) => {
        let mut bytes = vec![4];
        bytes.extend_from_slice(&ip.octets());
        bytes
      }
    }
  } else {
    if host.is_empty() || host.len() > 255 {
      return Err(io::Error::other("invalid SOCKS5 destination"));
    }
    let host_len =
      u8::try_from(host.len()).map_err(|_| io::Error::other("SOCKS5 destination is too long"))?;
    let mut bytes = vec![3, host_len];
    bytes.extend_from_slice(host.as_bytes());
    bytes
  };
  let mut request = vec![5, 1, 0];
  request.extend_from_slice(&address);
  request.extend_from_slice(&port.to_be_bytes());
  stream.write_all(&request).await?;
  let mut header = [0; 4];
  stream.read_exact(&mut header).await?;
  if header[0] != 5 {
    return Err(failure("Invalid reply from the SOCKS5 proxy."));
  }
  if header[1] != 0 {
    return Err(failure(match header[1] {
      2 => "The proxy policy denied access to the SSH destination.",
      3 => "The destination network is unreachable through the proxy.",
      4 => "The SSH host is unreachable through the proxy.",
      5 => "The destination refused the connection from the proxy. Check the SSH port.",
      6 => "The connection to the SSH host expired at the proxy.",
      7 => "The SOCKS5 proxy does not support TCP connections.",
      8 => "The SOCKS5 proxy does not support this address type.",
      _ => "The proxy could not reach the SSH destination. Check the host and SSH port.",
    }));
  }
  let address_len = match header[3] {
    1 => 4,
    4 => std::mem::size_of::<Ipv6Addr>(),
    3 => {
      let mut len = [0];
      stream.read_exact(&mut len).await?;
      usize::from(len[0])
    }
    _ => return Err(io::Error::other("invalid SOCKS5 response address")),
  };
  let mut discard = vec![0; address_len + 2];
  stream.read_exact(&mut discard).await?;
  Ok(())
}

async fn askpass(gateway: &SshGateway) -> io::Result<Zeroizing<String>> {
  let requirement = std::env::var_os("SSH_ASKPASS_REQUIRE");
  let program = std::env::var_os("SSH_ASKPASS");
  askpass_with_policy(gateway, requirement.as_deref(), program.as_deref()).await
}

fn prompts_disabled(requirement: Option<&OsStr>) -> bool {
  requirement == Some(OsStr::new("never"))
}

fn gateway_prompt_policy(command: &mut Command, requirement: Option<&OsStr>) {
  // Desktop askpass runs through the app's private pipe and needs no console.
  if prompts_disabled(requirement) || requirement == Some(OsStr::new("force")) {
    ctl_core::process::configure_background(command.as_std_mut());
  }
  if prompts_disabled(requirement) {
    // BatchMode is an SSH option, so an outer SSH process cannot pass it to a
    // fresh gateway child through its environment. Preserve the same policy
    // explicitly, before config can enable password/keyboard interaction.
    command.args(["-o", "BatchMode=yes"]);
  }
}

async fn askpass_with_policy(
  gateway: &SshGateway,
  requirement: Option<&OsStr>,
  program: Option<&OsStr>,
) -> io::Result<Zeroizing<String>> {
  if prompts_disabled(requirement) {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "SOCKS5 authentication is required, but prompts are disabled for this connection",
    ));
  }
  let user = gateway.user.as_deref().unwrap_or_default();
  let message = format!("SOCKS5 {user}@{} password:", gateway.destination);
  let Some(program) = program else {
    return tokio::task::spawn_blocking(move || rpassword::prompt_password(message))
      .await
      .map_err(io::Error::other)?
      .map(Zeroizing::new);
  };
  let output = ctl_core::process::background_command(program)
    .arg(message)
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .output()
    .await?;
  if !output.status.success() || output.stdout.len() > 256 {
    return Err(io::Error::other("SOCKS5 password prompt was cancelled"));
  }
  Ok(Zeroizing::new(
    String::from_utf8(output.stdout)
      .map_err(io::Error::other)?
      .trim_end_matches(['\r', '\n'])
      .to_owned(),
  ))
}

/// Runs a proxy route from process stdin to stdout.
///
/// # Errors
/// Returns an error for an invalid route, connection failure, or interrupted relay.
pub async fn run(route: &str, host: &str, port: u16) -> io::Result<()> {
  let (pairs, remainder) = route.as_bytes().as_chunks::<2>();
  if !remainder.is_empty() {
    return Err(io::Error::other("invalid proxy route encoding"));
  }
  let bytes = pairs
    .iter()
    .map(|pair| {
      let text = std::str::from_utf8(pair).map_err(io::Error::other)?;
      u8::from_str_radix(text, 16).map_err(io::Error::other)
    })
    .collect::<io::Result<Vec<_>>>()?;
  let gateways: Vec<SshGateway> = serde_json::from_slice(&bytes)?;
  if !ctl_ipc::has_valid_gateway_route(&gateways)
    || gateways.iter().any(super::invalid_gateway)
    || port == 0
    || host.is_empty()
  {
    return Err(io::Error::other("invalid proxy route"));
  }
  let mut stream = connect(&gateways, host, port).await?;
  #[cfg(unix)]
  let (input, output) = ctl_ipc::stdio::take()?;
  #[cfg(not(unix))]
  let (input, output) = (tokio::io::stdin(), tokio::io::stdout());
  let mut stdio = StdioPipe { input, output };
  tokio::io::copy_bidirectional(&mut stdio, &mut stream).await?;
  Ok(())
}

struct StdioPipe<R, W> {
  input: R,
  output: W,
}
impl<R: AsyncRead + Unpin, W: Unpin> AsyncRead for StdioPipe<R, W> {
  fn poll_read(
    mut self: Pin<&mut Self>,
    context: &mut Context<'_>,
    buffer: &mut ReadBuf<'_>,
  ) -> Poll<io::Result<()>> {
    Pin::new(&mut self.input).poll_read(context, buffer)
  }
}
impl<R: Unpin, W: AsyncWrite + Unpin> AsyncWrite for StdioPipe<R, W> {
  fn poll_write(
    mut self: Pin<&mut Self>,
    context: &mut Context<'_>,
    buffer: &[u8],
  ) -> Poll<io::Result<usize>> {
    Pin::new(&mut self.output).poll_write(context, buffer)
  }
  fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(&mut self.output).poll_flush(context)
  }
  fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(&mut self.output).poll_shutdown(context)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctl_ipc::SshGatewayMode;
  use tokio::net::TcpListener;

  #[test]
  fn proxy_diagnostics_expose_only_local_messages() {
    let untrusted = io::Error::other("private network configuration\nlogin token");
    assert!(!diagnostic(&untrusted).contains("private"));
    assert!(!diagnostic(&untrusted).contains("token"));
  }

  #[tokio::test]
  async fn socks_rejection_explains_why_the_ssh_route_closed() {
    for (reply, expected) in [(2, "policy denied"), (4, "unreachable"), (5, "refused")] {
      let (client, mut proxy) = tokio::io::duplex(1024);
      let mut stream: Stream = Box::new(client);
      let gateway = SshGateway {
        kind: GatewayKind::Socks5,
        vpn: None,
        destination: "localhost".into(),
        hostname: None,
        user: None,
        port: Some(1080),
        identity_file: None,
        mode: SshGatewayMode::Automatic,
      };
      proxy
        .write_all(&[5, 0, 5, reply, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
        .unwrap();
      let error = socks_connect(&mut stream, &gateway, "host.example", 22)
        .await
        .unwrap_err();
      assert!(diagnostic(&error).contains(expected));
    }
  }

  #[test]
  fn nested_ssh_propagates_noninteractive_authentication_without_changing_interactive_routes() {
    for requirement in [None, Some("force"), Some("prefer"), Some("never")] {
      let mut command = Command::new("ssh");
      gateway_prompt_policy(&mut command, requirement.map(OsStr::new));
      let arguments: Vec<_> = command.as_std().get_args().collect();
      if requirement == Some("never") {
        assert_eq!(arguments, [OsStr::new("-o"), OsStr::new("BatchMode=yes")]);
      } else {
        assert_eq!(arguments, [] as [&OsStr; 0]);
      }
    }
  }

  #[tokio::test]
  async fn noninteractive_socks_authentication_never_starts_a_helper_or_reads_a_terminal() {
    let gateway = SshGateway {
      kind: GatewayKind::Socks5,
      vpn: None,
      destination: "gateway.example.test".into(),
      hostname: None,
      user: Some("operator".into()),
      port: Some(1080),
      identity_file: None,
      mode: SshGatewayMode::Automatic,
    };
    for program in [None, Some(OsStr::new("nonexistent-askpass-must-not-start"))] {
      let error = askpass_with_policy(&gateway, Some(OsStr::new("never")), program)
        .await
        .unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
      assert!(error.to_string().contains("authentication is required"));
      assert!(error.to_string().contains("prompts are disabled"));
    }
  }

  #[tokio::test]
  async fn two_socks5_hops_preserve_route_order() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
      let (mut first, _) = listener.accept().await.unwrap();
      let first_hop = tokio::spawn(async move {
        let mut greeting = [0; 3];
        first.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        first.write_all(&[5, 0]).await.unwrap();
        let mut request = [0; 10];
        first.read_exact(&mut request).await.unwrap();
        assert_eq!(&request[..8], &[5, 1, 0, 1, 127, 0, 0, 1]);
        assert_eq!(u16::from_be_bytes([request[8], request[9]]), proxy_port);
        let mut upstream = tokio::net::TcpStream::connect(("127.0.0.1", proxy_port))
          .await
          .unwrap();
        first
          .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
          .await
          .unwrap();
        tokio::io::copy_bidirectional(&mut first, &mut upstream)
          .await
          .unwrap();
      });
      let (mut second, _) = listener.accept().await.unwrap();
      let mut greeting = [0; 3];
      second.read_exact(&mut greeting).await.unwrap();
      assert_eq!(greeting, [5, 1, 0]);
      second.write_all(&[5, 0]).await.unwrap();
      let mut request = [0; 5];
      second.read_exact(&mut request).await.unwrap();
      assert_eq!(request, [5, 1, 0, 3, 15]);
      let mut rest = [0; 17];
      second.read_exact(&mut rest).await.unwrap();
      assert_eq!(&rest[..15], b"target.internal");
      assert_eq!(u16::from_be_bytes([rest[15], rest[16]]), 2222);
      second
        .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
        .await
        .unwrap();
      second.write_all(b"ok").await.unwrap();
      drop(second);
      first_hop.await.unwrap();
    });
    let gateway = SshGateway {
      kind: GatewayKind::Socks5,
      vpn: None,
      destination: "127.0.0.1".into(),
      hostname: None,
      user: None,
      port: Some(proxy_port),
      identity_file: None,
      mode: SshGatewayMode::Automatic,
    };
    let mut connection = connect(&[gateway.clone(), gateway], "target.internal", 2222)
      .await
      .unwrap();
    let mut response = [0; 2];
    connection.read_exact(&mut response).await.unwrap();
    assert_eq!(&response, b"ok");
    drop(connection);
    server.await.unwrap();
  }

  #[tokio::test]
  async fn socks5_passes_destination_name_to_proxy_and_relays_bytes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
      let (mut stream, _) = listener.accept().await.unwrap();
      let mut greeting = [0; 3];
      stream.read_exact(&mut greeting).await.unwrap();
      assert_eq!(greeting, [5, 1, 0]);
      stream.write_all(&[5, 0]).await.unwrap();
      let mut request = [0; 5];
      stream.read_exact(&mut request).await.unwrap();
      assert_eq!(request, [5, 1, 0, 3, 15]);
      let mut name = [0; 15];
      stream.read_exact(&mut name).await.unwrap();
      assert_eq!(&name, b"target.internal");
      let mut port = [0; 2];
      stream.read_exact(&mut port).await.unwrap();
      assert_eq!(u16::from_be_bytes(port), 2222);
      stream
        .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
        .await
        .unwrap();
      let mut payload = [0; 4];
      stream.read_exact(&mut payload).await.unwrap();
      assert_eq!(&payload, b"ping");
      stream.write_all(b"pong").await.unwrap();
    });
    let gateway = SshGateway {
      kind: GatewayKind::Socks5,
      vpn: None,
      destination: "127.0.0.1".into(),
      hostname: None,
      user: None,
      port: Some(port),
      identity_file: None,
      mode: SshGatewayMode::Automatic,
    };
    let mut connection = connect(&[gateway], "target.internal", 2222).await.unwrap();
    connection.write_all(b"ping").await.unwrap();
    let mut response = [0; 4];
    connection.read_exact(&mut response).await.unwrap();
    assert_eq!(&response, b"pong");
    server.await.unwrap();
  }
}
