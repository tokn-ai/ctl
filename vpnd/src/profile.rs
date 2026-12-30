use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{Ready, wireguard};

const MAX_PROFILE_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
enum Input {
  Wireguard {
    config: Zeroizing<String>,
  },
  #[cfg(feature = "tailscale")]
  Tailscale(crate::tailnet::Profile),
  #[cfg(feature = "openvpn")]
  Openvpn(crate::openvpn::Profile),
  #[cfg(all(unix, feature = "openconnect"))]
  Openconnect(crate::openconnect::Profile),
}

// Only validated profiles can reach a provider. No Debug implementation because
// profiles contain long-lived keys and login credentials.
pub enum Profile {
  Wireguard(wireguard::Config),
  #[cfg(feature = "tailscale")]
  Tailscale(crate::tailnet::Profile),
  #[cfg(feature = "openvpn")]
  Openvpn(crate::openvpn::Profile),
  #[cfg(all(unix, feature = "openconnect"))]
  Openconnect(crate::openconnect::Profile),
}

impl Profile {
  pub fn read(path: &Path) -> Result<Self> {
    if path == Path::new("-") {
      Self::parse(io::stdin().lock())
    } else {
      Self::parse(File::open(path).context("opening VPN profile")?)
    }
  }

  fn parse(input: impl Read) -> Result<Self> {
    let mut json = Zeroizing::new(Vec::new());
    input
      .take((MAX_PROFILE_BYTES + 1) as u64)
      .read_to_end(&mut json)?;
    ensure!(
      json.len() <= MAX_PROFILE_BYTES,
      "VPN profile exceeds 256 KiB"
    );
    // Serde diagnostics can quote an offending value, including a credential.
    let profile = serde_json::from_slice(&json).map_err(|e| {
      anyhow::anyhow!(
        "invalid VPN profile or unavailable provider at line {}, column {}",
        e.line(),
        e.column()
      )
    })?;
    Ok(match profile {
      Input::Wireguard { config } => Self::Wireguard(wireguard::Config::parse(&config)?),
      #[cfg(feature = "tailscale")]
      Input::Tailscale(profile) => {
        profile.validate()?;
        Self::Tailscale(profile)
      }
      #[cfg(feature = "openvpn")]
      Input::Openvpn(profile) => {
        profile.validate()?;
        Self::Openvpn(profile)
      }
      #[cfg(all(unix, feature = "openconnect"))]
      Input::Openconnect(profile) => {
        profile.validate()?;
        Self::Openconnect(profile)
      }
    })
  }

  pub async fn run(self, ready: Ready) -> Result<()> {
    match self {
      Self::Wireguard(config) => config.run(ready).await,
      #[cfg(feature = "tailscale")]
      Self::Tailscale(profile) => profile.run(ready).await,
      #[cfg(feature = "openvpn")]
      Self::Openvpn(profile) => crate::openvpn::run(profile, ready).await,
      #[cfg(all(unix, feature = "openconnect"))]
      Self::Openconnect(profile) => crate::openconnect::run(profile, ready).await,
    }
  }
}
