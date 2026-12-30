//! Shared userspace sockets. There is deliberately no direct host transport here.

mod device;

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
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
pub struct Network(Arc<Inner>);

struct Inner {
  backend: Backend,
  addresses: Vec<IpAddr>,
  ports: Arc<Mutex<HashSet<u16>>>,
}

enum Backend {
  Packets {
    channel: Channel,
    dns: Vec<IpAddr>,
    routes: Routes,
    runner: tokio::task::JoinHandle<()>,
  },
  #[cfg(feature = "tailscale")]
  Tailnet {
    device: tailscale::Device,
    accept_routes: bool,
  },
}

impl Drop for Inner {
  fn drop(&mut self) {
    match &self.backend {
      Backend::Packets { runner, .. } => runner.abort(),
      #[cfg(feature = "tailscale")]
      Backend::Tailnet { .. } => {}
    }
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
  _port: Option<Port>,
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
    let network = Self::new(
      Backend::Packets {
        channel: channel.clone(),
        dns: interface.dns,
        routes: interface.routes,
        runner: stack.spawn_tokio(),
      },
      interface.addresses,
    );
    channel.set_ips(network.0.addresses.iter().copied()).await?;
    Ok(network)
  }

  #[cfg(feature = "tailscale")]
  pub fn tailnet(device: tailscale::Device, addresses: Vec<IpAddr>, accept_routes: bool) -> Self {
    Self::new(
      Backend::Tailnet {
        device,
        accept_routes,
      },
      addresses,
    )
  }

  fn new(backend: Backend, addresses: Vec<IpAddr>) -> Self {
    Self(Arc::new(Inner {
      backend,
      addresses,
      ports: Arc::default(),
    }))
  }

  pub fn addresses(&self) -> &[IpAddr] {
    &self.0.addresses
  }

  fn reserve(&self) -> Result<Port> {
    let mut used = self.0.ports.lock().expect("port table poisoned");
    let start = rand::random::<u16>();
    for offset in 0..16384 {
      let number = 49152 + start.wrapping_add(offset) % 16384;
      if used.insert(number) {
        return Ok(Port {
          number,
          used: self.0.ports.clone(),
        });
      }
    }
    bail!("no VPN source ports available")
  }

  pub async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>> {
    if let Ok(ip) = host.parse() {
      return Ok(vec![ip]);
    }
    match &self.0.backend {
      Backend::Packets { dns: servers, .. } => dns::lookup(self, host, servers).await,
      #[cfg(feature = "tailscale")]
      Backend::Tailnet { device, .. } => {
        let peer = device
          .peer_by_name(host.trim_end_matches('.'))
          .await?
          .context("unknown tailnet peer")?;
        Ok(vec![
          peer.tailnet_address.ipv4.addr().into(),
          peer.tailnet_address.ipv6.addr().into(),
        ])
      }
    }
  }

  #[cfg_attr(
    not(feature = "tailscale"),
    expect(
      clippy::unused_async,
      clippy::unused_async_trait_impl,
      reason = "only the live Tailscale peer and route checks require await"
    )
  )]
  pub async fn source(&self, ip: IpAddr) -> Result<IpAddr> {
    ensure!(is_unicast(ip), "invalid VPN destination");
    let local = self
      .addresses()
      .iter()
      .copied()
      .find(|addr| addr.is_ipv4() == ip.is_ipv4())
      .context("address family unavailable")?;
    match &self.0.backend {
      Backend::Packets { routes, .. } => ensure!(routes.permits(ip), "outside VPN routes"),
      #[cfg(feature = "tailscale")]
      Backend::Tailnet {
        device,
        accept_routes,
      } => ensure!(
        device.peer_by_tailnet_ip(ip).await?.is_some()
          || (*accept_routes && !device.peers_with_route(ip).await?.is_empty()),
        "unknown tailnet destination"
      ),
    }
    Ok(local)
  }

  pub async fn connect(&self, remote: SocketAddr) -> Result<Socket<TcpStream>> {
    let local = self.source(remote.ip()).await?;
    match &self.0.backend {
      Backend::Packets { channel, .. } => {
        let port = self.reserve()?;
        let io = channel
          .tcp_connect(SocketAddr::new(local, port.number), remote)
          .await?;
        Ok(Socket {
          io,
          _port: Some(port),
        })
      }
      #[cfg(feature = "tailscale")]
      Backend::Tailnet { device, .. } => Ok(Socket {
        io: device.tcp_connect(remote).await?,
        _port: None,
      }),
    }
  }

  pub async fn bind(&self, local: IpAddr) -> Result<Socket<UdpSocket>> {
    let port = self.reserve()?;
    let addr = SocketAddr::new(local, port.number);
    let io = match &self.0.backend {
      Backend::Packets { channel, .. } => channel.udp_bind(addr).await?,
      #[cfg(feature = "tailscale")]
      Backend::Tailnet { device, .. } => device.udp_bind(addr).await?,
    };
    Ok(Socket {
      io,
      _port: Some(port),
    })
  }
}
