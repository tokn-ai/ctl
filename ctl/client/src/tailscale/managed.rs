//! Resolve only saved local Tailscale profiles. An in-progress enrollment or
//! another daemon's container cannot supply a route for a saved SSH method.

use std::collections::HashMap;

use ctl_ipc::tailscale::ManagedPeers;
use ctl_ipc::vpn::{Client, VpnError};
use sha2::{Digest as _, Sha256};

use super::{DiscoveryState, TailscaleDevice, TailscaleDiscovery};
use crate::hosts::vpn_profiles;

const UNAVAILABLE: &str =
  "Could not read managed Tailscale devices. Check your VPN and refresh hosts.";
const DISCONNECTED: &str =
  "Connect a saved Tailscale VPN or start the installed Tailscale client, then refresh hosts.";

pub(super) async fn discover() -> Option<TailscaleDiscovery> {
  let profiles = tokio::task::spawn_blocking(|| {
    let saved = vpn_profiles::load(&vpn_profiles::path()?)?;
    Ok::<_, vpn_profiles::Error>(
      saved
        .connections
        .into_iter()
        .filter(|connection| connection.provider() == ctl_ipc::VpnProvider::Tailscale)
        .map(|connection| (connection.connection_id, connection.name))
        .collect::<HashMap<_, _>>(),
    )
  })
  .await;
  let Ok(Ok(profiles)) = profiles else {
    return Some(TailscaleDiscovery::unavailable(
      DiscoveryState::Error,
      UNAVAILABLE,
    ));
  };
  if profiles.is_empty() {
    return None;
  }
  Some(match Client::default().tailscale_peers().await {
    Ok(peers) => from_profiles(&profiles, peers),
    Err(error @ VpnError::TailscaleDiscoveryUnsupported) => {
      TailscaleDiscovery::unavailable(DiscoveryState::Error, &error.to_string())
    }
    Err(_) => TailscaleDiscovery::unavailable(DiscoveryState::Error, UNAVAILABLE),
  })
}

// Host catalogs, virtual host IDs and linked SSH hops all bind to one opaque
// node ID. Keep native IDs unchanged and scope managed bindings to a profile.
// The digest fits the existing 256-byte ASCII field even for long Unicode IDs.
fn managed_node_id(profile: &str, node: &str) -> String {
  let mut digest = Sha256::new();
  digest.update(profile.as_bytes());
  digest.update([0]);
  digest.update(node.as_bytes());
  format!("vpn_{}", hex::encode(digest.finalize()))
}

fn from_profiles(profiles: &HashMap<String, String>, peers: ManagedPeers) -> TailscaleDiscovery {
  let mut result = TailscaleDiscovery {
    state: DiscoveryState::NotRunning,
    devices: Vec::new(),
    warnings: Vec::new(),
  };
  for (id, devices) in peers.profiles {
    let Some(name) = profiles.get(&id) else {
      continue;
    };
    result.state = DiscoveryState::Available;
    result.devices.extend(devices.into_iter().map(|mut peer| {
      peer.node_id = managed_node_id(&id, &peer.node_id);
      TailscaleDevice {
        peer,
        vpn_connection_id: Some(id.clone()),
        vpn_name: Some(name.clone()),
      }
    }));
  }
  if peers.incomplete {
    if result.state != DiscoveryState::Available {
      result.state = DiscoveryState::Error;
    }
    result
      .warnings
      .push("Some managed Tailscale devices could not be checked. Refresh hosts to retry.".into());
  } else if result.state == DiscoveryState::NotRunning {
    result.warnings.push(DISCONNECTED.into());
  }
  result
}

pub(super) fn combine(
  mut native: TailscaleDiscovery,
  managed: Option<TailscaleDiscovery>,
) -> TailscaleDiscovery {
  if let Some(managed) = managed {
    // The native client is optional when a managed VPN provides discovery.
    // Keep partial failures visible without hiding peers from healthy sources.
    if native.state == DiscoveryState::NotInstalled
      || (managed.state == DiscoveryState::Available && native.state != DiscoveryState::Available)
    {
      native = managed;
    } else if managed.state != DiscoveryState::NotRunning {
      native.devices.extend(managed.devices);
      native.warnings.extend(managed.warnings);
    }
  }
  native.devices.sort_by_cached_key(|device| {
    (
      device.name.to_lowercase(),
      device.vpn_name.clone(),
      device.vpn_connection_id.clone(),
      device.node_id.clone(),
    )
  });
  native
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctl_ipc::tailscale::Peer;

  fn peer(name: &str, address: &str) -> Peer {
    Peer {
      node_id: "n-stable".into(),
      name: name.into(),
      addresses: vec![address.into()],
      dns_name: None,
      os: None,
      online: Some(true),
    }
  }

  #[test]
  fn same_node_from_different_sources_keeps_distinct_stable_bindings() {
    let original = peer("Builder", "100.64.0.1");
    let native = TailscaleDiscovery {
      state: DiscoveryState::Available,
      warnings: vec![],
      devices: vec![original.clone().into()],
    };
    let profiles = HashMap::from([("a".into(), "Home".into()), ("b".into(), "Work".into())]);
    let managed = from_profiles(
      &profiles,
      ManagedPeers {
        profiles: ["a", "b", "enrolling"]
          .into_iter()
          .map(|id| (id.into(), vec![original.clone()]))
          .collect(),
        incomplete: true,
      },
    );
    let result = combine(native, Some(managed));
    assert_eq!(result.warnings.len(), 1);
    let [local, home, work] = &result.devices[..] else {
      panic!("expected three sources")
    };
    assert_eq!(local.node_id, original.node_id);
    assert!(local.vpn_connection_id.is_none());
    assert_eq!(home.vpn_connection_id.as_deref(), Some("a"));
    assert_ne!(home.node_id, local.node_id);
    assert_ne!(home.node_id, work.node_id);
    assert!(crate::tailscale::valid_node_id(&home.node_id));
    let refreshed = from_profiles(
      &profiles,
      ManagedPeers {
        profiles: [("a".into(), vec![peer("Changed", "100.64.0.2")])].into(),
        incomplete: false,
      },
    );
    assert_eq!(refreshed.devices[0].node_id, home.node_id);
    let serialized = serde_json::to_value(home).unwrap();
    assert_eq!(serialized["vpn_name"], "Home");
    assert_eq!(serialized["node_id"], home.node_id);
    assert_eq!(serialized["addresses"][0], "100.64.0.1");
  }

  #[test]
  fn empty_connected_vpn_suppresses_the_native_install_hint() {
    let native = TailscaleDiscovery::unavailable(DiscoveryState::NotInstalled, "install");
    let profiles = HashMap::from([("a".into(), "Office".into())]);
    let disconnected = from_profiles(&profiles, ManagedPeers::default());
    let result = combine(native.clone(), Some(disconnected));
    assert_eq!(result.state, DiscoveryState::NotRunning);
    assert_eq!(result.warnings, [DISCONNECTED]);
    let managed = from_profiles(
      &profiles,
      ManagedPeers {
        profiles: [("a".into(), vec![])].into(),
        incomplete: false,
      },
    );
    let result = combine(native, Some(managed));
    assert_eq!(result.state, DiscoveryState::Available);
    assert_eq!(result.warnings, Vec::<String>::new());
  }
}
