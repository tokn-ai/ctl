//! Asynchronous bindings to the in-process Tailscale node used by vpnd.
//! The daemon owns the only SOCKS listener and all client policy.

mod ffi;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use ffi::{Handle, Response, request};

impl Response {
  fn resource(self) -> io::Result<Handle> {
    self
      .handle
      .ok_or_else(|| io::Error::other("missing tsnet handle"))
  }

  fn endpoint(&self) -> io::Result<SocketAddr> {
    self.address.parse().map_err(io::Error::other)
  }
}

/// The owner of the node's event stream.
pub struct Session(Arc<Handle>);

/// A sign-in request or the first usable connection.
pub enum Event {
  Login(String),
  Approval,
  Ready(Node, Vec<IpAddr>),
}

/// A running userspace Tailscale node.
#[derive(Clone)]
pub struct Node(Arc<Handle>);

/// A TCP stream that can only reach a tailnet destination.
pub struct Stream {
  handle: Handle,
  local_addr: SocketAddr,
}

/// A UDP socket on one of the node's Tailscale addresses.
pub struct Datagram(Handle);

impl Session {
  /// Start a node from a private, validated vpnd profile.
  ///
  /// # Errors
  /// Returns an error if the node or its state store cannot be initialized.
  pub async fn start(config: &[u8]) -> io::Result<Self> {
    let node = request(None, c"start", "", config).await?.resource()?;
    Ok(Self(Arc::new(node)))
  }

  /// Wait for the next login request, readiness or disconnection.
  ///
  /// # Errors
  /// Returns an error when the backend stops or authorization expires.
  pub async fn event(&mut self) -> io::Result<Event> {
    let response = request(Some(&self.0), c"next", "", &[]).await?;
    match response.address.as_str() {
      "login" => Ok(Event::Login(
        String::from_utf8(response.data).map_err(io::Error::other)?,
      )),
      "approval" => Ok(Event::Approval),
      "ready" => Ok(Event::Ready(
        Node(self.0.clone()),
        serde_json::from_slice(&response.data)?,
      )),
      _ => Err(io::Error::other("unexpected Tailscale event")),
    }
  }
}

impl Node {
  /// Read a snapshot from the embedded node for the managed status adapter.
  ///
  /// # Errors
  /// Returns an error if the backend is no longer running or cannot reply.
  pub async fn status(&self, peers: bool) -> io::Result<serde_json::Value> {
    let address = if peers { "peers" } else { "" };
    let response = request(Some(&self.0), c"status", address, &[]).await?;
    Ok(serde_json::from_slice(&response.data)?)
  }

  /// Resolve a peer name using the current `MagicDNS` index. Returns
  /// `None` only when the node permits a subsequent exit-node DNS query.
  ///
  /// # Errors
  /// Returns an error for an unknown or unroutable name.
  pub async fn lookup(&self, host: &str) -> io::Result<Option<Vec<IpAddr>>> {
    let response = request(Some(&self.0), c"lookup", host, &[]).await?;
    if response.address == "dns" {
      return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&response.data)?))
  }

  /// Exchange one DNS message using the selected exit node's DNS policy.
  ///
  /// # Errors
  /// Returns an error when no tailnet resolver can answer this query.
  pub async fn query_dns(&self, host: &str, packet: &[u8]) -> io::Result<Vec<u8>> {
    Ok(request(Some(&self.0), c"dns", host, packet).await?.data)
  }

  /// Check the current tailnet routing table.
  ///
  /// # Errors
  /// Returns an error if the node cannot route the destination.
  pub async fn check_route(&self, ip: IpAddr) -> io::Result<()> {
    request(Some(&self.0), c"route", &ip.to_string(), &[]).await?;
    Ok(())
  }

  /// Dial TCP in the userspace stack.
  ///
  /// # Errors
  /// Returns an error if the peer cannot be reached.
  pub async fn connect(&self, remote: SocketAddr) -> io::Result<Stream> {
    let response = request(Some(&self.0), c"connect", &remote.to_string(), &[]).await?;
    Ok(Stream {
      local_addr: response.endpoint()?,
      handle: response.resource()?,
    })
  }

  /// Bind a UDP socket on the Tailscale interface.
  ///
  /// # Errors
  /// Returns an error if the address is unavailable.
  pub async fn bind(&self, ip: IpAddr) -> io::Result<Datagram> {
    let local = SocketAddr::new(ip, 0).to_string();
    Ok(Datagram(
      request(Some(&self.0), c"bind", &local, &[])
        .await?
        .resource()?,
    ))
  }
}

impl Stream {
  /// Source address for the SOCKS CONNECT reply.
  #[must_use]
  pub fn local_addr(&self) -> SocketAddr {
    self.local_addr
  }

  /// Relay in both directions, preserving TCP half-closes.
  ///
  /// # Errors
  /// Returns the first I/O error on either connection.
  pub async fn relay(self, client: &mut TcpStream) -> io::Result<()> {
    let (mut reader, mut writer) = client.split();
    let upload = async {
      let mut buf = vec![0; 16384];
      loop {
        let size = reader.read(&mut buf).await?;
        if size == 0 {
          request(Some(&self.handle), c"finish", "", &[]).await?;
          return Ok::<_, io::Error>(());
        }
        request(Some(&self.handle), c"write", "", &buf[..size]).await?;
      }
    };
    let download = async {
      loop {
        let response = request(Some(&self.handle), c"read", "", &[]).await?;
        if response.data.is_empty() {
          return writer.shutdown().await;
        }
        writer.write_all(&response.data).await?;
      }
    };
    tokio::try_join!(upload, download)?;
    Ok(())
  }
}

impl Datagram {
  /// Send a datagram to the given tailnet destination.
  ///
  /// # Errors
  /// Returns a socket error on failure.
  pub async fn send_to(&self, destination: SocketAddr, data: &[u8]) -> io::Result<()> {
    request(Some(&self.0), c"send", &destination.to_string(), data).await?;
    Ok(())
  }

  /// Read one datagram and its original source.
  ///
  /// # Errors
  /// Returns a socket error on failure.
  pub async fn recv_from(&self) -> io::Result<(SocketAddr, Vec<u8>)> {
    let response = request(Some(&self.0), c"receive", "", &[]).await?;
    Ok((response.endpoint()?, response.data))
  }
}
