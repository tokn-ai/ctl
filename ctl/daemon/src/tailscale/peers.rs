//! On-demand peer discovery is separate from the frequent, peer-free health probe.

use std::time::Duration;

use ctl_ipc::ServerMessage;
use ctl_ipc::tailscale::{BATCH_SIZE, MAX_MANAGED_PEERS, ManagedPeers, PeerList};
use tokio::io::AsyncWrite;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::{RequestError, vpn_service::VpnService};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub(crate) struct PeerSource {
  pub connection_id: String,
  pub requests: mpsc::Sender<oneshot::Sender<PeerList>>,
}

impl PeerSource {
  async fn read(&self) -> Result<PeerList, ()> {
    let (reply, rx) = oneshot::channel();
    self.requests.send(reply).await.map_err(|_| ())?;
    rx.await.map_err(|_| ())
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
  // Discard late results from an old worker, even if a new connection
  // has already been started for the same profile.
  let current = service
    .tailscale_sources()
    .await
    .map_err(RequestError::VpnFailed)?;
  // If the aggregate limit is reached, keep the same devices across refreshes
  // regardless of the order in which the workers answered.
  observations.sort_by(|(a, _), (b, _)| a.connection_id.cmp(&b.connection_id));
  let mut remaining = MAX_MANAGED_PEERS;
  for (source, mut list) in observations {
    if !current
      .iter()
      .any(|other| other.requests.same_channel(&source.requests))
    {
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
