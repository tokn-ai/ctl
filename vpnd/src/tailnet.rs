use std::collections::HashMap;
use std::io::{ErrorKind, IsTerminal};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use url::{Host, Url};
use vpnd_tsnet::{Event, Session};
use zeroize::Zeroizing;

use crate::{Network, Ready};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
  hostname: Option<String>,
  #[serde(default)]
  accept_routes: bool,
  exit_node: Option<String>,
  auth_key: Option<Zeroizing<String>>,
  // Pass the canonical URL we validated to Go, including numeric loopback hosts.
  control_url: Option<Url>,
  state_file: Option<PathBuf>,
  // Only the private ctl launch path can supply a data key.
  #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
  state_key: Option<Zeroizing<String>>,
  // Older preview profiles opted into the former Rust Tailscale client.
  #[serde(default, rename = "experimental", skip_serializing)]
  _experimental: bool,
}

fn valid_label(label: &str) -> bool {
  !label.is_empty()
    && label.len() <= 63
    && !label.starts_with('-')
    && !label.ends_with('-')
    && label
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn valid_exit_node(value: &str) -> bool {
  // An empty selector clears the exit node, as in tailscale set --exit-node=.
  if matches!(value, "" | "auto:any") || value.parse::<IpAddr>().is_ok() {
    return true;
  }
  let name = value.strip_suffix('.').unwrap_or(value);
  name.len() <= 253 && name.split('.').all(valid_label)
}

impl Profile {
  pub(super) fn managed(
    hostname: Option<String>,
    accept_routes: bool,
    identity: ctl_ipc::vpnd::Identity,
  ) -> Self {
    Self {
      hostname,
      accept_routes,
      exit_node: None,
      auth_key: None,
      control_url: None,
      state_file: Some(identity.state_file),
      state_key: Some(identity.state_key),
      _experimental: false,
    }
  }

  pub fn validate(&self) -> Result<()> {
    if let Some(host) = &self.hostname {
      ensure!(valid_label(host), "invalid Tailscale hostname");
    }
    if let Some(selector) = &self.exit_node {
      ensure!(
        valid_exit_node(selector),
        "use a Tailscale IP, peer name or auto:any for exit_node"
      );
    }
    if let Some(key) = &self.auth_key {
      ensure!(
        !key.is_empty() && !key.contains(char::is_whitespace),
        "invalid Tailscale auth key"
      );
    }
    if let Some(url) = &self.control_url {
      let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
      };
      ensure!(
        (url.scheme() == "https" || (url.scheme() == "http" && loopback))
          && url.has_host()
          && url.username().is_empty()
          && url.password().is_none()
          && url.query().is_none()
          && url.fragment().is_none(),
        "use an HTTPS Tailscale control URL without credentials, query or fragment"
      );
    }
    if let Some(path) = &self.state_file {
      validate_state(path, self.state_key.is_some())?;
    }
    Ok(())
  }

  pub async fn run(self, ready: Ready) -> Result<()> {
    let managed = self.state_key.is_some();
    let config = Zeroizing::new(serde_json::to_vec(&self)?);
    let mut session = Session::start(&config)
      .await
      .context("starting embedded Tailscale")?;
    drop(config);
    drop(self);
    let network = loop {
      match session.event().await.context("joining Tailscale")? {
        Event::Approval => {
          if managed {
            crate::managed::send(&ctl_ipc::vpnd::Event::Approval)?;
          } else {
            eprintln!("Approve this Tailscale device in the admin console");
          }
        }
        Event::Login(url) => {
          if managed {
            ensure!(
              ctl_ipc::vpn::is_tailscale_auth_url(&url),
              "invalid Tailscale sign-in URL"
            );
            crate::managed::send(&ctl_ipc::vpnd::Event::Login { url })?;
            continue;
          }
          if !std::io::stderr().is_terminal() {
            bail!("Tailscale sign-in required. Use an interactive terminal or supply an auth key");
          }
          ensure!(
            !url.contains(char::is_control)
              && Url::parse(&url).is_ok_and(|url| matches!(url.scheme(), "https" | "http")),
            "invalid Tailscale sign-in URL"
          );
          eprintln!("Sign in to Tailscale at {url}");
        }
        Event::Ready(node, addresses) => {
          break Network::Tailnet {
            node,
            addresses: addresses.into(),
          };
        }
      }
    };
    ready
      .send(network)
      .map_err(|_| anyhow::anyhow!("SOCKS5 startup cancelled"))?;
    session.event().await.context("Tailscale disconnected")?;
    bail!("Tailscale requires a new sign-in")
  }
}

fn validate_state(path: &Path, encrypted: bool) -> Result<()> {
  ensure!(
    path.is_absolute() && path.file_name().is_some(),
    "use an absolute Tailscale state file path"
  );
  let meta = match std::fs::symlink_metadata(path) {
    Ok(meta) => meta,
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
    Err(_) => bail!("cannot inspect Tailscale state file"),
  };
  ensure!(
    meta.is_file() && meta.len() <= 4 * 1024 * 1024,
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
  // Never give tsnet a Rust preview key file or unrelated JSON to rewrite.
  if !encrypted && meta.len() != 0 {
    let bytes = Zeroizing::new(std::fs::read(path).context("reading private Tailscale state")?);
    // FileStore persists a JSON map of base64 strings. Borrow the contents
    // so key material never outlives the zeroizing buffer.
    let fields = serde_json::from_slice::<HashMap<String, &str>>(&bytes);
    ensure!(
      fields.is_ok_and(|map| map.is_empty() || map.contains_key("_machinekey")),
      "incompatible Tailscale state. Use a new state_file and sign in again"
    );
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  #[test]
  fn validates_exit_node_selectors_offline() {
    for selector in [
      "",
      "100.70.80.90",
      "fd7a:115c:a1e0::1",
      "office-router",
      "Office-Router.example.ts.net.",
      "auto:any",
    ] {
      assert!(super::valid_exit_node(selector), "{selector:?}");
    }
    for selector in [
      " ",
      "auto:unknown",
      "https://private-marker",
      "office:443",
      "exit..peer",
      "bad\nname",
    ] {
      assert!(!super::valid_exit_node(selector), "{selector:?}");
    }
  }

  #[cfg(unix)]
  #[test]
  fn rejects_unrelated_or_shared_state_without_modifying_it() {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    use super::validate_state;

    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    fs::create_dir_all(&target).unwrap();
    let temp = tempfile::Builder::new()
      .prefix("vpnd-tailnet-")
      .tempdir_in(target)
      .unwrap();
    let path = temp.path().join("identity.json");
    validate_state(&path, false).unwrap();
    assert!(!path.exists());
    let old = br#"{"key_state":{"node_key":"private"}}"#;
    fs::write(&path, old).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(validate_state(&path, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), old);
    fs::write(&path, b"{}").unwrap();
    validate_state(&path, false).unwrap();
    let link = temp.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(validate_state(&link, false).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(validate_state(&path, false).is_err());
    assert_eq!(
      fs::metadata(path).unwrap().permissions().mode() & 0o777,
      0o400
    );
  }
}
