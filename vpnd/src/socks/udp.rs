use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UdpSocket};
use ts_netstack_smoltcp::netsock;

use super::{DENIED, EMPTY, FAILURE, Host, SUCCESS, Target, append_address, reply};
use crate::network::{Network, Socket};

struct Association {
  relay: UdpSocket,
  client: OnceLock<SocketAddr>,
  destinations: Mutex<HashSet<SocketAddr>>,
  sockets: Vec<(IpAddr, Socket<netsock::UdpSocket>)>,
}

pub(super) async fn associate(
  mut control: TcpStream,
  network: Network,
  target: Target,
) -> Result<()> {
  let peer = control.peer_addr()?.ip();
  if !matches!(target.host, Host::Ip(ip) if ip.is_unspecified() || ip == peer) {
    return reply(&mut control, DENIED, EMPTY).await;
  }
  let Ok(association) = Association::bind(control.local_addr()?.ip(), &network).await else {
    return reply(&mut control, FAILURE, EMPTY).await;
  };
  reply(&mut control, SUCCESS, association.relay.local_addr()?).await?;

  // Lifetime follows the TCP control connection, including while resolving a name.
  // Keep one uninterrupted receive future per address family.
  tokio::select! {
    _ = control.read_u8() => Ok(()),
    result = association.relay_requests(&network, peer, target.port) => result,
    result = association.to_client(0) => result,
    result = association.to_client(1), if association.sockets.len() > 1 => result,
  }
}

impl Association {
  async fn bind(ip: IpAddr, network: &Network) -> Result<Self> {
    let mut sockets = Vec::new();
    for &addr in network.addresses() {
      sockets.push((addr, network.bind(addr).await?));
    }
    Ok(Self {
      relay: UdpSocket::bind((ip, 0)).await?,
      client: OnceLock::new(),
      destinations: Mutex::default(),
      sockets,
    })
  }

  async fn relay_requests(&self, network: &Network, peer: IpAddr, port: u16) -> Result<()> {
    let mut buf = vec![0; 65_535];
    loop {
      let (len, client) = self.relay.recv_from(&mut buf).await?;
      if client.ip() != peer
        || (port != 0 && client.port() != port)
        || self.client.get().is_some_and(|addr| *addr != client)
      {
        continue;
      }
      // RSV must be zero. Fragmented datagrams are unsupported.
      let Some(mut data) = buf[..len].strip_prefix(&[0, 0, 0]) else {
        continue;
      };
      let Ok(target) = Target::read(&mut data).await else {
        continue;
      };
      if target.port == 0 {
        continue;
      }
      let Ok(addresses) = target.resolve(network).await else {
        continue;
      };
      for ip in addresses {
        let Ok(local) = network.source(ip).await else {
          continue;
        };
        let Some((_, socket)) = self.sockets.iter().find(|(addr, _)| *addr == local) else {
          continue;
        };
        let dest = SocketAddr::new(ip, target.port);
        self.client.get_or_init(|| client);
        {
          let mut allowed = self.destinations.lock().expect("UDP peers poisoned");
          if allowed.len() >= 256 && !allowed.contains(&dest) {
            break;
          }
          allowed.insert(dest);
        }
        let _ = socket.io.send_to(dest, data).await;
        break;
      }
    }
  }

  async fn to_client(&self, index: usize) -> Result<()> {
    let socket = &self.sockets[index].1.io;
    loop {
      let (source, data) = socket.recv_from_bytes().await?;
      let Some(client) = self.client.get() else {
        continue;
      };
      if !self
        .destinations
        .lock()
        .expect("UDP peers poisoned")
        .contains(&source)
      {
        continue;
      }
      let mut packet = vec![0, 0, 0];
      append_address(&mut packet, source);
      packet.extend_from_slice(&data);
      self.relay.send_to(&packet, client).await?;
    }
  }
}
