//! Shared userspace sockets. There is deliberately no direct host transport here.

mod device;

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use ipnet::IpNet;
use tokio::io::copy_bidirectional;
use ts_netstack_smoltcp::{
  CreateSocket, HasChannel, Netstack, WakingPipe,
  netcore::{Channel, Config, NetstackControl},
  netsock::{TcpStream, UdpSocket},
};

use crate::dns;

#[derive(Default, Clone)]
pub struct Routes {
  pub include: Vec<IpNet>,
  pub exclude: Vec<IpNet>,
}

impl Routes {
  pub fn permits(&self, ip: IpAddr) -> bool {
    (self.include.is_empty() || self.include.iter().any(|net| net.contains(&ip)))
      && !self.exclude.iter().any(|net| net.contains(&ip))
  }
}

pub struct Interface {
  pub addresses: Vec<IpAddr>,
  pub dns: Vec<IpAddr>,
  pub routes: Routes,
  pub mtu: usize,
}

impl Interface {
  pub fn validate(&self) -> Result<()> {
    ensure!(!self.addresses.is_empty(), "VPN has no assigned IP address");
    let mut families = HashSet::new();
    for ip in &self.addresses {
      ensure!(is_unicast(*ip), "invalid VPN interface address");
      ensure!(
        families.insert(ip.is_ipv4()),
        "only one address per family is supported"
      );
    }
    let min_mtu = if self.addresses.iter().any(IpAddr::is_ipv6) {
      1280
    } else {
      576
    };
    ensure!((min_mtu..=9000).contains(&self.mtu), "invalid tunnel MTU");
    ensure!(
      self.dns.iter().copied().all(is_unicast),
      "invalid VPN DNS address"
    );
    Ok(())
  }
}

fn is_unicast(ip: IpAddr) -> bool {
  !ip.is_unspecified()
    && !ip.is_loopback()
    && !ip.is_multicast()
    && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
    && !matches!(ip, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some())
}

#[derive(Clone)]
pub enum Network {
  Packets(Arc<Packets>),
  #[cfg(feature = "tailscale")]
  Tailnet {
    node: vpnd_tsnet::Node,
    addresses: Arc<[IpAddr]>,
  },
}

impl Network {
  pub async fn start(interface: Interface, pipe: WakingPipe) -> Result<Self> {
    interface.validate()?;
    let config = Config {
      mtu: interface.mtu,
      tcp_buffer_size: 64 * 1024,
      udp_buffer_size: 64 * 1024,
      ..Config::default()
    };
    let stack = Netstack::new(device::PacketDevice::new(pipe, config.mtu), config);
    let channel = stack.command_channel();
    let stack = Arc::new(Packets {
      interface,
      channel,
      ports: Arc::default(),
      runner: stack.spawn_tokio(),
    });
    stack
      .channel
      .set_ips(stack.interface.addresses.iter().copied())
      .await?;
    Ok(Self::Packets(stack))
  }

  pub fn addresses(&self) -> &[IpAddr] {
    match self {
      Self::Packets(stack) => &stack.interface.addresses,
      #[cfg(feature = "tailscale")]
      Self::Tailnet { addresses, .. } => addresses,
    }
  }

  pub async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>> {
    if let Ok(ip) = host.parse() {
      return Ok(vec![ip]);
    }
    match self {
      Self::Packets(stack) => dns::lookup(stack, host, &stack.interface.dns).await,
      #[cfg(feature = "tailscale")]
      Self::Tailnet { node, .. } => match node.lookup(host).await? {
        Some(peers) => Ok(peers),
        None => dns::lookup_exit(node, host).await,
      },
    }
  }

  #[cfg_attr(
    not(feature = "tailscale"),
    expect(
      clippy::unused_async,
      clippy::unused_async_trait_impl,
      reason = "only the live Tailscale route check requires await"
    )
  )]
  pub async fn source(&self, ip: IpAddr) -> Result<IpAddr> {
    match self {
      Self::Packets(stack) => stack.source(ip),
      #[cfg(feature = "tailscale")]
      Self::Tailnet { node, addresses } => {
        let local = source_address(addresses, ip)?;
        node.check_route(ip).await?;
        Ok(local)
      }
    }
  }

  pub async fn connect(&self, remote: SocketAddr) -> Result<Tcp> {
    match self {
      Self::Packets(stack) => Ok(Tcp::Packets(stack.connect(remote).await?)),
      #[cfg(feature = "tailscale")]
      Self::Tailnet { node, .. } => Ok(Tcp::Tailnet(node.connect(remote).await?)),
    }
  }

  // Keep the optional OpenConnect connectivity check on the VPN. It has
  // no effect on proxy readiness and never invokes the host SSH client.
  pub async fn ssh_banner(&self, ip: std::net::Ipv4Addr) -> Result<()> {
    use tokio::io::AsyncReadExt as _;
    let mut banner = [0; 4];
    match self.connect((ip, 22).into()).await? {
      Tcp::Packets(mut socket) => socket.io.read_exact(&mut banner).await?,
      #[cfg(feature = "tailscale")]
      Tcp::Tailnet(_) => bail!("unexpected connectivity probe"),
    };
    ensure!(&banner == b"SSH-", "invalid SSH banner");
    Ok(())
  }

  pub async fn bind(&self, local: IpAddr) -> Result<Udp> {
    match self {
      Self::Packets(stack) => Ok(Udp::Packets(stack.bind(local).await?)),
      #[cfg(feature = "tailscale")]
      Self::Tailnet { node, .. } => Ok(Udp::Tailnet(node.bind(local).await?)),
    }
  }
}

fn source_address(addresses: &[IpAddr], ip: IpAddr) -> Result<IpAddr> {
  ensure!(is_unicast(ip), "invalid VPN destination");
  addresses
    .iter()
    .copied()
    .find(|addr| addr.is_ipv4() == ip.is_ipv4())
    .context("address family unavailable")
}

pub enum Tcp {
  Packets(Socket<TcpStream>),
  #[cfg(feature = "tailscale")]
  Tailnet(vpnd_tsnet::Stream),
}

impl Tcp {
  pub fn local_addr(&self) -> SocketAddr {
    match self {
      Self::Packets(socket) => socket.io.local_addr(),
      #[cfg(feature = "tailscale")]
      Self::Tailnet(stream) => stream.local_addr(),
    }
  }

  pub async fn relay(self, client: &mut tokio::net::TcpStream) -> Result<()> {
    match self {
      Self::Packets(mut socket) => {
        copy_bidirectional(client, &mut socket.io).await?;
      }
      #[cfg(feature = "tailscale")]
      Self::Tailnet(stream) => stream.relay(client).await?,
    }
    Ok(())
  }
}

pub enum Udp {
  Packets(Socket<UdpSocket>),
  #[cfg(feature = "tailscale")]
  Tailnet(vpnd_tsnet::Datagram),
}

impl Udp {
  pub async fn send_to(&self, dest: SocketAddr, data: &[u8]) -> Result<()> {
    match self {
      Self::Packets(socket) => socket.io.send_to(dest, data).await?,
      #[cfg(feature = "tailscale")]
      Self::Tailnet(socket) => socket.send_to(dest, data).await?,
    }
    Ok(())
  }

  pub async fn recv_from(&self) -> Result<(SocketAddr, Bytes)> {
    match self {
      Self::Packets(socket) => Ok(socket.io.recv_from_bytes().await?),
      #[cfg(feature = "tailscale")]
      Self::Tailnet(socket) => {
        let (addr, data) = socket.recv_from().await?;
        Ok((addr, data.into()))
      }
    }
  }
}

// WireGuard, OpenVPN and OpenConnect exchange packets with this stack.
// Tailscale owns its own userspace sockets and never uses the packet DNS client.
pub struct Packets {
  pub interface: Interface,
  channel: Channel,
  runner: tokio::task::JoinHandle<()>,
  ports: Arc<Mutex<HashSet<u16>>>,
}

impl Drop for Packets {
  fn drop(&mut self) {
    self.runner.abort();
  }
}

// The stack requires explicit local ports, including for DNS queries. Keep the
// reservation until the socket drops, even across concurrent associations.
struct Port {
  number: u16,
  used: Arc<Mutex<HashSet<u16>>>,
}

impl Drop for Port {
  fn drop(&mut self) {
    self
      .used
      .lock()
      .expect("port table poisoned")
      .remove(&self.number);
  }
}

pub struct Socket<T> {
  pub io: T,
  _port: Port,
}

impl Packets {
  fn reserve(&self) -> Result<Port> {
    let mut used = self.ports.lock().expect("port table poisoned");
    let start = rand::random::<u16>();
    for offset in 0..16384 {
      let number = 49152 + start.wrapping_add(offset) % 16384;
      if used.insert(number) {
        return Ok(Port {
          number,
          used: self.ports.clone(),
        });
      }
    }
    bail!("no VPN source ports available")
  }

  pub fn source(&self, ip: IpAddr) -> Result<IpAddr> {
    ensure!(self.interface.routes.permits(ip), "outside VPN routes");
    source_address(&self.interface.addresses, ip)
  }

  pub async fn connect(&self, remote: SocketAddr) -> Result<Socket<TcpStream>> {
    let local = self.source(remote.ip())?;
    let port = self.reserve()?;
    let io = self
      .channel
      .tcp_connect(SocketAddr::new(local, port.number), remote)
      .await?;
    Ok(Socket { io, _port: port })
  }

  pub async fn bind(&self, local: IpAddr) -> Result<Socket<UdpSocket>> {
    let port = self.reserve()?;
    let io = self
      .channel
      .udp_bind(SocketAddr::new(local, port.number))
      .await?;
    Ok(Socket { io, _port: port })
  }
}
