//! Private stdin/stdout messages for a matched ctld and vpnd pair. These
//! never travel on the broker or remote VPN channels. The parent writes one
//! bounded JSON line, requests peer snapshots with a single byte, and closes
//! stdin to release the worker. Stdout contains bounded JSON events only.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{VpnSettings, tailscale::Peer};

pub const MAX_LAUNCH_BYTES: usize = 512 * 1024;
pub const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;
pub const REQUEST_PEERS: u8 = b'p';

// No Debug impl: startup data includes long-lived credentials.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
  pub settings: VpnSettings,
  pub identity: Option<Identity>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
  pub state_file: PathBuf,
  pub state_key: Zeroizing<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
  pub hostname: Option<String>,
  pub username: Option<String>,
  pub tailnet: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
  Login {
    url: String,
  },
  Approval,
  Ready {
    endpoint: String,
    device: Option<Device>,
  },
  Probe {
    reachable: bool,
  },
  Peers {
    peers: Vec<Peer>,
    incomplete: bool,
  },
  Failed {
    reason: Failure,
  },
}

// Never forward arbitrary provider messages, which can include credentials.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
  InvalidProfile,
  Identity,
  Connect,
  Listen,
  Timeout,
}
