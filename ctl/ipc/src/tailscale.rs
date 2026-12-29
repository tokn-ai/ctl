//! Minimal, validated Tailscale device information shared by installed and managed clients.
//! Never forward raw status JSON, public keys, account data or sign-in URLs.

use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bound each broker frame even at the maximum permitted field lengths.
pub const BATCH_SIZE: usize = 16;
pub const MAX_MANAGED_PEERS: usize = 8192;

#[derive(Debug, Default)]
pub struct ManagedPeers {
  pub profiles: BTreeMap<String, Vec<Peer>>,
  pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
  pub node_id: String,
  pub name: String,
  pub dns_name: Option<String>,
  pub addresses: Vec<String>,
  pub online: Option<bool>,
  pub os: Option<String>,
}

#[derive(Default)]
pub struct PeerList {
  pub peers: Vec<Peer>,
  pub incomplete: bool,
}

/// Read only peers visible to a running Tailscale client. An empty tailnet is valid.
#[must_use]
pub fn running_peers(status: &Value) -> Option<PeerList> {
  if status.get("BackendState")?.as_str()? != "Running" {
    return None;
  }
  let Some(peers) = status.get("Peer").filter(|value| !value.is_null()) else {
    return Some(PeerList::default());
  };
  let peers = peers.as_object()?;
  let self_id = status.pointer("/Self/ID").and_then(Value::as_str);
  let mut seen = HashSet::new();
  let mut result = PeerList::default();
  for peer in peers.values() {
    // ShareeNode is an inbound-only sharing recipient, not a shared-in device.
    // Match the CLI's filtering: tailscale/ipn/ipnstate/ipnstate.go PeerStatus.
    if peer.get("ID").and_then(Value::as_str) == self_id && self_id.is_some()
      || peer.get("ShareeNode").and_then(Value::as_bool) == Some(true)
      || peer.get("Expired").and_then(Value::as_bool) == Some(true)
      || peer.get("InNetworkMap").and_then(Value::as_bool) == Some(false)
    {
      continue;
    }
    if let Some(device) = parse_peer(peer) {
      if seen.insert(device.node_id.clone()) {
        result.peers.push(device);
      }
    } else {
      result.incomplete = true;
    }
  }
  Some(result)
}

#[must_use]
pub fn valid_node_id(value: &str) -> bool {
  !value.is_empty()
    && value.len() <= 256
    && value
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_display_text(value: &str) -> bool {
  !value.trim().is_empty() && value.len() <= 255 && !value.chars().any(char::is_control)
}

fn valid_dns_name(value: &str) -> bool {
  value.len() <= 253
    && value.split('.').all(|label| {
      !label.is_empty()
        && label.len() <= 63
        && label.as_bytes()[0].is_ascii_alphanumeric()
        && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
        && label
          .bytes()
          .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn parse_peer(peer: &Value) -> Option<Peer> {
  let node_id = peer.get("ID")?.as_str().filter(|id| valid_node_id(id))?;
  let mut addresses: Vec<String> = peer
    .get("TailscaleIPs")
    .and_then(Value::as_array)
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .filter_map(|address| address.parse::<IpAddr>().ok())
    .filter(|address| {
      !address.is_unspecified() && !address.is_loopback() && !address.is_multicast()
    })
    .take(16)
    .map(|address| address.to_string())
    .collect();
  addresses.dedup();
  // Requiring an address avoids inventing a route from a display-only hostname.
  let address = addresses.first()?;
  let dns_name = peer
    .get("DNSName")
    .and_then(Value::as_str)
    .map(|name| name.trim_end_matches('.'))
    .filter(|name| valid_dns_name(name))
    .map(str::to_owned);
  let name = peer
    .get("HostName")
    .and_then(Value::as_str)
    .filter(|name| valid_display_text(name))
    .map(str::to_owned)
    .or_else(|| dns_name.clone())
    .unwrap_or_else(|| address.clone());
  Some(Peer {
    node_id: node_id.into(),
    name,
    dns_name,
    addresses,
    online: peer.get("Online").and_then(Value::as_bool),
    os: peer
      .get("OS")
      .and_then(Value::as_str)
      .filter(|os| valid_display_text(os))
      .map(str::to_owned),
  })
}
