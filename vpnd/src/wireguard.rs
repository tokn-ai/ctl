mod config;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use boringtun::noise::{Tunn, TunnResult};
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::{MissedTickBehavior, interval, sleep};
use ts_netstack_smoltcp::WakingPipe;

pub use config::Config;

use crate::Ready;
use crate::network::{Network, Routes};

impl Config {
  pub async fn run(self, ready: Ready) -> Result<()> {
    // Only the outer peer address is resolved by the host.
    let remote = lookup_host(&self.endpoint)
      .await
      .context("resolving WireGuard peer")?
      .next()
      .context("WireGuard peer has no addresses")?;
    let bind_ip = if remote.is_ipv4() {
      IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
      IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    };
    let socket = UdpSocket::bind((bind_ip, self.listen_port))
      .await
      .context("binding WireGuard socket")?;
    socket
      .connect(remote)
      .await
      .context("connecting to WireGuard peer")?;
    let (stack, pipe) = WakingPipe::bounded(256);
    let routes = self.interface.routes.clone();
    let network = Network::start(self.interface, stack).await?;
    let tunnel = Box::new(Tunn::new(
      self.private,
      self.public,
      self.preshared.as_deref().copied(),
      self.keepalive,
      rand::random(),
      None,
    ));
    Peer {
      socket,
      remote,
      routes,
      tunnel,
      pipe,
    }
    .run(ready, network)
    .await
  }
}

struct Peer {
  socket: UdpSocket,
  remote: SocketAddr,
  routes: Routes,
  tunnel: Box<Tunn>,
  pipe: WakingPipe,
}

impl Peer {
  async fn run(mut self, ready: Ready, network: Network) -> Result<()> {
    let mut startup = Some((ready, network));
    let mut input = vec![0; 65_535];
    let mut output = vec![0; 65_535 + 64];
    let deadline = sleep(Duration::from_secs(25));
    tokio::pin!(deadline);
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let initial = self.tunnel.format_handshake_initiation(&mut output, false);
    send(&self.socket, initial).await?;
    loop {
      tokio::select! {
        () = &mut deadline, if startup.is_some() => bail!("WireGuard handshake timed out"),
        _ = tick.tick() => {
          let result = self.tunnel.update_timers(&mut output);
          send(&self.socket, result).await?;
        }
        packet = self.pipe.rx.recv_async() => {
          let packet = packet.context("WireGuard network stack stopped")?;
          if Tunn::dst_address(&packet).is_some_and(|ip| self.routes.permits(ip)) {
            let result = self.tunnel.encapsulate(&packet, &mut output);
            send(&self.socket, result).await?;
          }
        }
        len = self.socket.recv(&mut input) => {
          let len = len.context("receiving from WireGuard peer")?;
          self.receive(&input[..len], &mut output).await?;
          if self.tunnel.time_since_last_handshake().is_some()
            && let Some((ready, network)) = startup.take()
          {
            ready.send(network).map_err(|_| anyhow::anyhow!("SOCKS5 startup cancelled"))?;
          }
        }
      }
    }
  }

  async fn receive(&mut self, mut data: &[u8], output: &mut [u8]) -> Result<()> {
    loop {
      let (packet, source) = match self
        .tunnel
        .decapsulate(Some(self.remote.ip()), data, output)
      {
        TunnResult::Done | TunnResult::Err(_) => return Ok(()),
        TunnResult::WriteToTunnelV4(packet, source) => (packet, IpAddr::V4(source)),
        TunnResult::WriteToTunnelV6(packet, source) => (packet, IpAddr::V6(source)),
        TunnResult::WriteToNetwork(packet) => {
          self.socket.send(packet).await?;
          // BoringTun can have additional packets queued after a handshake.
          data = &[];
          continue;
        }
      };
      if self.routes.permits(source) {
        self.pipe.tx.try_send(packet);
      }
      return Ok(());
    }
  }
}

async fn send(socket: &UdpSocket, result: TunnResult<'_>) -> Result<()> {
  match result {
    TunnResult::WriteToNetwork(packet) => {
      socket
        .send(packet)
        .await
        .context("sending to WireGuard peer")?;
    }
    TunnResult::Done => (),
    _ => bail!("WireGuard session expired or could not send packet"),
  }
  Ok(())
}
