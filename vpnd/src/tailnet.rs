use std::io::ErrorKind;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use tailscale::{AuthState, Config, Device};
use tokio::time::sleep;
use zeroize::Zeroizing;

use crate::{Network, Ready};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
  hostname: Option<String>,
  #[serde(default)]
  accept_routes: bool,
  auth_key: Option<Zeroizing<String>>,
  state_file: Option<PathBuf>,
  #[serde(default)]
  experimental: bool,
}

impl Profile {
  pub fn validate(&self) -> Result<()> {
    ensure!(
      self.experimental,
      "the unaudited Tailscale Rust client requires experimental=true"
    );
    if let Some(host) = &self.hostname {
      ensure!(
        !host.is_empty()
          && host.len() <= 63
          && !host.starts_with('-')
          && !host.ends_with('-')
          && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "invalid Tailscale hostname"
      );
    }
    if let Some(key) = &self.auth_key {
      ensure!(
        !key.is_empty() && !key.contains(char::is_whitespace),
        "invalid Tailscale auth key"
      );
    }
    if let Some(path) = &self.state_file {
      ensure!(
        path.is_absolute() && path.file_name().is_some(),
        "use an absolute Tailscale state file path"
      );
      // The library assumes ownership of this file and may change its
      // permissions before parsing it. Reject unsafe paths without opening them.
      match std::fs::symlink_metadata(path) {
        Ok(meta) => {
          ensure!(
            meta.is_file() && meta.len() <= 64 * 1024,
            "invalid Tailscale state file"
          );
          #[cfg(unix)]
          {
            use std::os::unix::fs::MetadataExt;
            ensure!(
              meta.nlink() == 1 && meta.mode() & 0o777 == 0o600,
              "use a dedicated Tailscale state file with permissions 0600"
            );
          }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(_) => bail!("cannot inspect Tailscale state file"),
      }
    }
    Ok(())
  }

  async fn config(&self) -> Result<Config> {
    // Tailscale uses ClientConfig::builder(). Cargo may also enable ring
    // through WebRTC or test dependencies, making auto-selection ambiguous.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut config = if let Some(path) = &self.state_file {
      Config::default_with_key_file(path)
        .await
        .map_err(|_| anyhow::anyhow!("could not load private Tailscale state"))?
    } else {
      Config {
        ephemeral: true,
        ..Config::default()
      }
    };
    config.client_name = Some("vpnd".into());
    config.requested_hostname.clone_from(&self.hostname);
    Ok(config)
  }

  pub async fn run(self, ready: Ready) -> Result<()> {
    eprintln!("Warning: experimental Tailscale Rust client. Do not rely on it for privacy.");
    let config = self.config().await?;
    let device = Device::new(&config, self.auth_key.as_ref().map(|key| key.to_string()))
      .await
      .map_err(|_| anyhow::anyhow!("starting Tailscale device failed"))?;
    let mut prompted = false;
    while let AuthState::NotAuthorized(url) = device.is_authorized().await? {
      if !std::io::stderr().is_terminal() {
        bail!("Tailscale sign-in required. Use an interactive terminal or supply an auth key");
      }
      if !prompted {
        eprintln!("Sign in to Tailscale at {url}");
        prompted = true;
      }
      sleep(Duration::from_secs(1)).await;
    }
    let addresses = loop {
      if let (Ok(ipv4), Ok(ipv6)) = (device.ipv4_addr().await, device.ipv6_addr().await) {
        break vec![ipv4.into(), ipv6.into()];
      }
      sleep(Duration::from_millis(250)).await;
    };
    let network = Network::tailnet(device.clone(), addresses, self.accept_routes);
    ready
      .send(network)
      .map_err(|_| anyhow::anyhow!("SOCKS5 startup cancelled"))?;
    loop {
      sleep(Duration::from_secs(10)).await;
      ensure!(
        matches!(device.is_authorized().await?, AuthState::Authorized),
        "Tailscale authorization expired"
      );
    }
  }
}

#[cfg(all(test, unix))]
mod tests {
  use std::fs;
  use std::os::unix::fs::{PermissionsExt, symlink};
  use std::path::Path;

  use super::Profile;

  #[tokio::test]
  async fn identity_is_ephemeral_unless_a_private_file_is_requested() {
    let mut profile: Profile =
      serde_json::from_str(r#"{"experimental":true,"hostname":"test-node"}"#).unwrap();
    profile.validate().unwrap();
    let ephemeral = profile.config().await.unwrap();
    // Exercise the same builder as the control connection, without logging in.
    let _tls = rustls::ClientConfig::builder();
    assert!(ephemeral.ephemeral);
    assert_eq!(ephemeral.requested_hostname.as_deref(), Some("test-node"));

    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    fs::create_dir_all(&target).unwrap();
    let temp = tempfile::Builder::new()
      .prefix("vpnd-tailnet-")
      .tempdir_in(target)
      .unwrap();
    let path = temp.path().join("identity.json");
    profile.state_file = Some(path.clone());
    profile.validate().unwrap();
    assert!(!path.exists());
    let first = profile.config().await.unwrap();
    assert!(!first.ephemeral);
    profile.validate().unwrap();
    let second = profile.config().await.unwrap();
    // Do not print private key bytes in assertion failures.
    let reused = first.key_state.node_key.as_bytes() == second.key_state.node_key.as_bytes();
    let fresh = first.key_state.node_key.as_bytes() != ephemeral.key_state.node_key.as_bytes();
    assert!(reused && fresh);

    let link = temp.path().join("link");
    symlink(&path, &link).unwrap();
    profile.state_file = Some(link);
    assert!(profile.validate().is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    profile.state_file = Some(path.clone());
    assert!(profile.validate().is_err());
    assert_eq!(
      fs::metadata(path).unwrap().permissions().mode() & 0o777,
      0o400
    );
  }
}
