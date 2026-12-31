//! One launch frame on a private pipe. A closed pipe always ends the session,
//! including while waiting for a login or provider startup.

use std::io::{self, BufRead as _, Read as _};
use std::net::Ipv4Addr;
use std::time::Duration;

use anyhow::{Result, bail};
use ctl_ipc::vpnd::{Event, Failure, Launch, MAX_EVENT_BYTES, MAX_LAUNCH_BYTES, REQUEST_PEERS};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use zeroize::Zeroizing;

use crate::{Network, Profile};

pub(super) fn send(event: &Event) -> io::Result<()> {
  let mut message = Zeroizing::new(serde_json::to_vec(event)?);
  if message.len() > MAX_EVENT_BYTES {
    return Err(io::Error::other("VPN event too large"));
  }
  message.push(b'\n');
  crate::publish(&message)
}

fn read() -> Result<Launch, Failure> {
  let mut line = Zeroizing::new(Vec::new());
  io::stdin()
    .lock()
    .take((MAX_LAUNCH_BYTES + 2) as u64)
    .read_until(b'\n', &mut line)
    .map_err(|_| Failure::InvalidProfile)?;
  if line.pop() != Some(b'\n') || line.len() > MAX_LAUNCH_BYTES {
    return Err(Failure::InvalidProfile);
  }
  serde_json::from_slice(&line).map_err(|_| Failure::InvalidProfile)
}

fn prepare(launch: Launch) -> Result<(Profile, Option<Ipv4Addr>), Failure> {
  match (launch.settings, launch.identity) {
    #[cfg(all(unix, feature = "openconnect"))]
    (
      ctl_ipc::VpnSettings::Openconnect {
        url,
        username,
        password,
        auth_method,
        target_ip,
      },
      None,
    ) => {
      let profile = crate::openconnect::Profile::array(url, username, password, auth_method);
      profile.validate().map_err(|_| Failure::InvalidProfile)?;
      let target = target_ip
        .filter(|value| !value.is_empty())
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Failure::InvalidProfile)?;
      Ok((Profile::Openconnect(profile), target))
    }
    #[cfg(feature = "openvpn")]
    (
      ctl_ipc::VpnSettings::Openvpn {
        config,
        username,
        password,
      },
      None,
    ) => {
      let profile = crate::openvpn::Profile {
        config,
        username,
        password,
      };
      profile.validate().map_err(|_| Failure::InvalidProfile)?;
      Ok((Profile::Openvpn(profile), None))
    }
    #[cfg(feature = "tailscale")]
    (
      ctl_ipc::VpnSettings::Tailscale {
        hostname,
        accept_routes,
      },
      Some(identity),
    ) => {
      let profile = crate::tailnet::Profile::managed(hostname, accept_routes, identity);
      profile.validate().map_err(|_| Failure::Identity)?;
      Ok((Profile::Tailscale(profile), None))
    }
    _ => Err(Failure::InvalidProfile),
  }
}

pub(super) async fn run() -> Result<()> {
  if let Err(reason) = start().await {
    send(&Event::Failed { reason })?;
    bail!("managed VPN stopped");
  }
  Ok(())
}

async fn start() -> Result<(), Failure> {
  let (profile, target) = prepare(read()?)?;
  let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
    .await
    .map_err(|_| Failure::Listen)?;
  let (ready, started) = oneshot::channel();
  // Blocking stdin on Tokio's blocking pool would keep the runtime alive on
  // provider failure. The pipe reader exits on EOF or with this one-shot process.
  let (requests, mut input) = mpsc::channel(1);
  std::thread::Builder::new()
    .name("vpnd-control".into())
    .spawn(move || {
      let mut byte = [0];
      let mut pipe = io::stdin().lock();
      while pipe.read_exact(&mut byte).is_ok() && byte[0] == REQUEST_PEERS {
        if requests.blocking_send(()).is_err() {
          break;
        }
      }
    })
    .map_err(|_| Failure::Connect)?;

  let provider = profile.run(ready);
  tokio::pin!(provider);
  let network = tokio::select! {
    biased;
    _ = input.recv() => return Ok(()),
    Ok(()) = crate::shutdown_signal() => return Ok(()),
    _ = &mut provider => return Err(Failure::Connect),
    result = timeout(Duration::from_secs(300), started) =>
      result.map_err(|_| Failure::Timeout)?.map_err(|_| Failure::Connect)?,
  };
  let endpoint = format!(
    "socks5h://{}",
    listener.local_addr().map_err(|_| Failure::Listen)?
  );
  #[cfg(feature = "tailscale")]
  let device = match &network {
    Network::Tailnet { node, .. } => Some(device_info(
      &node.status(false).await.map_err(|_| Failure::Connect)?,
    )),
    Network::Packets(_) => None,
  };
  #[cfg(not(feature = "tailscale"))]
  let device = None;
  send(&Event::Ready { endpoint, device }).map_err(|_| Failure::Listen)?;
  tokio::select! {
    biased;
    Ok(()) = crate::shutdown_signal() => Ok(()),
    _ = provider => Err(Failure::Connect),
    _ = crate::socks::serve(listener, network.clone()) => Err(Failure::Listen),
    _ = commands(&network, &mut input) => Ok(()),
    () = probe(&network, target) => Ok(()),
  }
}

async fn probe(network: &Network, target: Option<Ipv4Addr>) {
  if let Some(ip) = target {
    let reachable = matches!(
      timeout(Duration::from_secs(10), network.ssh_banner(ip)).await,
      Ok(Ok(()))
    );
    if send(&Event::Probe { reachable }).is_err() {
      return;
    }
  }
  std::future::pending::<()>().await;
}

async fn commands(network: &Network, input: &mut mpsc::Receiver<()>) -> io::Result<()> {
  match network {
    Network::Packets(_) => {
      // Packet tunnels accept no commands. EOF ends the session.
      let _ = input.recv().await;
    }
    #[cfg(feature = "tailscale")]
    Network::Tailnet { node, .. } => {
      while input.recv().await.is_some() {
        let peers = node
          .status(true)
          .await
          .ok()
          .as_ref()
          .and_then(ctl_ipc::tailscale::running_peers);
        let Some(mut list) = peers else {
          send(&Event::Peers {
            peers: Vec::new(),
            incomplete: true,
          })?;
          continue;
        };
        let limit = ctl_ipc::tailscale::MAX_MANAGED_PEERS;
        list.incomplete |= list.peers.len() > limit;
        list.peers.truncate(limit);
        send(&Event::Peers {
          peers: list.peers,
          incomplete: list.incomplete,
        })?;
      }
    }
  }
  Ok(())
}

#[cfg(feature = "tailscale")]
fn device_info(status: &serde_json::Value) -> ctl_ipc::vpnd::Device {
  let field = |path: &str| {
    status
      .pointer(path)?
      .as_str()
      .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
      .map(str::to_owned)
  };
  ctl_ipc::vpnd::Device {
    hostname: field("/Self/HostName"),
    username: status
      .pointer("/Self/UserID")
      .and_then(serde_json::Value::as_u64)
      .and_then(|id| field(&format!("/User/{id}/LoginName"))),
    tailnet: field("/CurrentTailnet/Name"),
  }
}
