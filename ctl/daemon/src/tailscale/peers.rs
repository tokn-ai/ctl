//! On-demand peer discovery is separate from the frequent, peer-free health probe.

use std::io;
use std::process::Stdio;

use ctl_ipc::ServerMessage;
use ctl_ipc::tailscale::{BATCH_SIZE, MAX_MANAGED_PEERS, ManagedPeers, PeerList, running_peers};
use tokio::io::{AsyncReadExt as _, AsyncWrite};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{COMMAND_TIMEOUT, ContainerEngine, ManagedVpn};
use crate::{RequestError, vpn_service::VpnService};

const MAX_STATUS_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PeerSource {
  pub connection_id: String,
  pub engine: ContainerEngine,
  pub container_id: String,
}

impl ManagedVpn {
  pub(crate) fn peer_source(&self) -> Option<PeerSource> {
    self.status().is_route_ready().then(|| PeerSource {
      connection_id: self.container.metadata.connection_id.clone(),
      engine: self.container.engine.clone(),
      container_id: self.container.id.clone(),
    })
  }
}

impl PeerSource {
  async fn read(&self) -> io::Result<PeerList> {
    let mut child = self
      .engine
      .command()
      .args([
        "exec",
        &self.container_id,
        "tailscale",
        "--socket=/run/tailscale/tailscaled.sock",
        "status",
        "--json",
        "--peers=true",
      ])
      .stdout(Stdio::piped())
      .spawn()?;
    let stdout = child
      .stdout
      .take()
      .ok_or_else(|| io::Error::other("Missing Tailscale stdout"))?;
    let mut bytes = Vec::new();
    stdout
      .take(MAX_STATUS_BYTES + 1)
      .read_to_end(&mut bytes)
      .await?;
    if bytes.len() as u64 > MAX_STATUS_BYTES || !child.wait().await?.success() {
      return Err(io::Error::other("Cannot read Tailscale peer status"));
    }
    serde_json::from_slice(&bytes)
      .ok()
      .as_ref()
      .and_then(running_peers)
      .ok_or_else(|| io::Error::other("Invalid Tailscale peer status"))
  }
}

async fn discover(service: &VpnService) -> Result<ManagedPeers, RequestError> {
  let mut pending = JoinSet::new();
  for source in service
    .tailscale_sources()
    .await
    .map_err(RequestError::VpnFailed)?
  {
    pending.spawn(async move {
      let result = timeout(COMMAND_TIMEOUT, source.read()).await;
      (source, result)
    });
  }
  let mut result = ManagedPeers::default();
  if pending.is_empty() {
    return Ok(result);
  }
  let mut observations = Vec::new();
  while let Some(item) = pending.join_next().await {
    if let Ok((source, Ok(Ok(peers)))) = item {
      observations.push((source, peers));
    } else {
      result.incomplete = true;
    }
  }
  // Ignore a released or replaced lease, even if its shared container still
  // answered. The original engine and immutable container ID must both match.
  let current = service
    .tailscale_sources()
    .await
    .map_err(RequestError::VpnFailed)?;
  // If the aggregate limit is reached, keep the same devices across refreshes
  // regardless of the order in which the containers answered.
  observations.sort_by(|(a, _), (b, _)| a.connection_id.cmp(&b.connection_id));
  let mut remaining = MAX_MANAGED_PEERS;
  for (source, mut list) in observations {
    if !current.contains(&source) {
      continue;
    }
    result.incomplete |= list.incomplete || list.peers.len() > remaining;
    list.peers.truncate(remaining);
    remaining -= list.peers.len();
    result.profiles.insert(source.connection_id, list.peers);
  }
  Ok(result)
}

pub(crate) async fn write_peers(
  service: &VpnService,
  stream: &mut (impl AsyncWrite + Unpin),
) -> Result<(), RequestError> {
  let result = discover(service).await?;
  for (connection_id, peers) in result.profiles {
    // An empty batch distinguishes a connected, empty tailnet from no VPN.
    let mut peers = peers.into_iter();
    loop {
      let batch = peers.by_ref().take(BATCH_SIZE).collect();
      ctl_ipc::write_frame(
        stream,
        &ServerMessage::TailscalePeers {
          connection_id: connection_id.clone(),
          peers: batch,
        },
      )
      .await?;
      if peers.len() == 0 {
        break;
      }
    }
  }
  ctl_ipc::write_frame(
    stream,
    &ServerMessage::TailscalePeersComplete {
      incomplete: result.incomplete,
    },
  )
  .await?;
  Ok(())
}
