use std::collections::HashSet;
use std::net::IpAddr;

use anyhow::{Context, Result, bail, ensure};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use boringtun::x25519::{PublicKey, StaticSecret};
use ipnet::IpNet;
use zeroize::Zeroizing;

use crate::network::{Interface, Routes};

pub struct Config {
  pub(super) interface: Interface,
  pub(super) private: StaticSecret,
  pub(super) public: PublicKey,
  pub(super) preshared: Option<Zeroizing<[u8; 32]>>,
  pub(super) endpoint: String,
  pub(super) listen_port: u16,
  pub(super) keepalive: Option<u16>,
}

impl Config {
  /// Parse a single-peer wg-quick profile. Never run hooks or read key files.
  pub fn parse(config: &str) -> Result<Self> {
    let mut interface = Interface {
      addresses: Vec::new(),
      dns: Vec::new(),
      routes: Routes::default(),
      mtu: 1420,
    };
    let (mut private, mut public, mut preshared) = (None, None, None);
    let (mut endpoint, mut keepalive, mut listen_port) = (None, None, 0);
    let mut section = "";
    let mut seen = HashSet::new();
    for (index, raw) in config.lines().enumerate() {
      let line = raw.split('#').next().unwrap_or_default().trim();
      if line.is_empty() {
        continue;
      }
      let number = index + 1;
      if line.starts_with('[') {
        ensure!(
          matches!(
            (section, line),
            ("", "[Interface]") | ("[Interface]", "[Peer]")
          ),
          "expected one WireGuard interface and one peer at line {number}"
        );
        section = line;
        continue;
      }
      let (name, value) = line
        .split_once('=')
        .with_context(|| format!("expected a WireGuard setting at line {number}"))?;
      let (name, value) = (name.trim(), value.trim());
      ensure!(
        !value.is_empty(),
        "empty WireGuard setting at line {number}"
      );
      ensure!(
        matches!(name, "Address" | "DNS" | "AllowedIPs") || seen.insert(name),
        "duplicate WireGuard setting at line {number}"
      );
      match (section, name) {
        ("[Interface]", "PrivateKey") => private = Some(StaticSecret::from(*key(value)?)),
        ("[Interface]", "ListenPort") => {
          listen_port = value.parse().context("invalid ListenPort")?;
        }
        ("[Interface]", "MTU") => interface.mtu = value.parse().context("invalid MTU")?,
        ("[Interface]", "Address") => {
          for address in value.split(',').map(str::trim) {
            interface.addresses.push(parse_address(address)?);
          }
        }
        ("[Interface]", "DNS") => {
          for server in value.split(',') {
            interface.dns.push(
              server
                .trim()
                .parse()
                .context("expected a WireGuard DNS server IP")?,
            );
          }
        }
        ("[Peer]", "PublicKey") => public = Some(PublicKey::from(*key(value)?)),
        ("[Peer]", "PresharedKey") => preshared = Some(key(value)?),
        ("[Peer]", "AllowedIPs") => {
          for net in value.split(',') {
            interface
              .routes
              .include
              .push(net.trim().parse().context("invalid AllowedIPs network")?);
          }
        }
        ("[Peer]", "Endpoint") => {
          validate_endpoint(value)?;
          endpoint = Some(value.to_owned());
        }
        ("[Peer]", "PersistentKeepalive") if value == "off" => (),
        ("[Peer]", "PersistentKeepalive") => {
          let seconds = value.parse().context("invalid PersistentKeepalive")?;
          keepalive = (seconds != 0).then_some(seconds);
        }
        _ => bail!("unsupported WireGuard setting at line {number}"),
      }
    }
    interface.validate()?;
    ensure!(
      !interface.routes.include.is_empty(),
      "WireGuard requires AllowedIPs"
    );
    Ok(Self {
      interface,
      preshared,
      keepalive,
      listen_port,
      private: private.context("WireGuard requires PrivateKey")?,
      public: public.context("WireGuard requires PublicKey")?,
      endpoint: endpoint.context("WireGuard requires Endpoint")?,
    })
  }
}

fn parse_address(value: &str) -> Result<IpAddr> {
  value
    .parse::<IpNet>()
    .map(|net| net.addr())
    .or_else(|_| value.parse::<IpAddr>())
    .context("invalid WireGuard address")
}

fn key(value: &str) -> Result<Zeroizing<[u8; 32]>> {
  let mut key = Zeroizing::new([0u8; 32]);
  ensure!(
    BASE64_STANDARD.decode_slice(value, key.as_mut()).ok() == Some(32) && *key != [0; 32],
    "invalid WireGuard key"
  );
  Ok(key)
}

fn validate_endpoint(value: &str) -> Result<()> {
  let (host, port) = value
    .rsplit_once(':')
    .context("missing WireGuard endpoint port")?;
  ensure!(
    port.parse::<u16>().is_ok_and(|port| port != 0),
    "invalid WireGuard endpoint port"
  );
  ensure!(
    url::Host::parse(host).is_ok() && host.is_ascii() && !host.contains(char::is_whitespace),
    "invalid WireGuard endpoint host"
  );
  Ok(())
}
