//! Run `OpenConnect` against a private datagram socket pair. No TUN interface,
//! network scripts or changes to system routes are needed.

#[cfg(any(target_vendor = "apple", test))]
mod utun;

use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::net::UnixDatagram as StdDatagram;

use anyconnect::{
  AuthForm, AuthFormResult, Client, Command, CommandHandle, FormOptionKind, LogLevel,
  NetworkConfig, Route,
};
use anyhow::{Context, Result, bail, ensure};
use ipnet::{IpNet, Ipv4Net};
use serde::Deserialize;
use tokio::net::UnixDatagram;
use tokio::sync::oneshot;
use ts_netstack_smoltcp::WakingPipe;
use zeroize::Zeroizing;

use crate::Ready;
use crate::network::{Interface, Network, Routes};

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protocol {
  // ctl's existing OpenConnect profiles use Array Networks.
  #[default]
  Array,
  Anyconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
  url: String,
  username: String,
  password: Zeroizing<String>,
  auth_method: Option<String>,
  #[serde(default)]
  protocol: Protocol,
}

impl Profile {
  pub(super) fn array(
    url: String,
    username: String,
    password: Zeroizing<String>,
    auth_method: Option<String>,
  ) -> Self {
    Self {
      url,
      username,
      password,
      auth_method: auth_method.filter(|value| !value.is_empty()),
      protocol: Protocol::Array,
    }
  }

  pub fn validate(&self) -> Result<()> {
    let url = url::Url::parse(&self.gateway()).context("invalid OpenConnect gateway")?;
    ensure!(
      url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && !self.url.contains(char::is_whitespace),
      "expected an HTTPS gateway without credentials"
    );
    for field in [
      Some(self.username.as_str()),
      Some(self.password.as_str()),
      self.auth_method.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
      ensure!(
        !field.is_empty() && !field.contains(['\r', '\n', '\0']),
        "invalid OpenConnect credential"
      );
    }
    Ok(())
  }

  fn gateway(&self) -> String {
    if self.url.contains("://") {
      self.url.clone()
    } else {
      format!("https://{}", self.url)
    }
  }
}

pub async fn run(profile: Profile, ready: Ready) -> Result<()> {
  let (local, tun) = StdDatagram::pair()?;
  local.set_nonblocking(true)?;
  let local = UnixDatagram::from_std(local)?;
  let (stop, handle) = oneshot::channel();
  let (configured, interface) = oneshot::channel();
  let (lost, disconnected) = oneshot::channel();
  let mut worker =
    tokio::task::spawn_blocking(move || profile.connect(tun, stop, configured, lost));
  // The worker owns both senders. If setup fails, joining it preserves
  // the original diagnostic instead of reporting a closed channel.
  let Ok(_cancel) = handle.await else {
    return worker.await?;
  };
  let Ok(interface) = interface.await else {
    return worker.await?;
  };
  let (stack, pipe) = WakingPipe::bounded(256);
  let network = Network::start(interface, stack).await?;
  ready
    .send(network)
    .map_err(|_| anyhow::anyhow!("SOCKS5 startup cancelled"))?;
  tokio::select! {
    biased;
    result = &mut worker => result?,
    _ = disconnected => bail!("OpenConnect connection lost"),
    result = relay(local, pipe) => result,
  }
}

impl Profile {
  fn connect(
    self,
    tun: StdDatagram,
    stop: oneshot::Sender<Cancel>,
    configured: oneshot::Sender<Interface>,
    lost: oneshot::Sender<()>,
  ) -> Result<()> {
    let protocol = match self.protocol {
      Protocol::Array => "array",
      Protocol::Anyconnect => "anyconnect",
    };
    let mut attempts = 0;
    let mut lost = Some(lost);
    let mut client = Client::builder()
      .url(self.gateway())
      .protocol(protocol)
      .reconnecting_handler(move || {
        // A new session can change the assigned addresses and routes.
        if let Some(lost) = lost.take() {
          let _ = lost.send(());
        }
      })
      .authentication_handler(move |form| {
        attempts += 1;
        if attempts > 3 || form.is_challenge() || form.has_active_second_auth() {
          return AuthFormResult::Cancelled;
        }
        self.fill_form(form)
      })
      .build()
      .map_err(|_| anyhow::anyhow!("initializing OpenConnect failed"))?;
    // The default native progress logger includes HTTP headers and URLs.
    client.set_log_level(LogLevel::Error);
    stop
      .send(Cancel(client.command_handle()?))
      .map_err(|_| anyhow::anyhow!("OpenConnect cancelled"))?;
    client.obtain_cookie().map_err(|_| {
      anyhow::anyhow!("OpenConnect login or gateway certificate verification failed")
    })?;
    client
      .make_cstp_connection()
      .map_err(|_| anyhow::anyhow!("OpenConnect tunnel negotiation failed"))?;
    let interface = parse_interface(client.network_config()?)?;
    client
      .setup_tun_fd(tun.into())
      .context("attaching OpenConnect packet socket")?;
    configured
      .send(interface)
      .map_err(|_| anyhow::anyhow!("OpenConnect cancelled"))?;
    let _ = client.run_mainloop(0, 0);
    bail!("OpenConnect session ended")
  }

  fn fill_form(&self, form: &mut AuthForm<'_>) -> AuthFormResult {
    for mut field in form.options() {
      if field.is_ignored() {
        continue;
      }
      let result = match (field.kind(), field.name().as_deref()) {
        (FormOptionKind::Text, Some("uname" | "username" | "user")) => {
          field.set_value(&self.username)
        }
        (FormOptionKind::Text, Some("method")) => {
          field.set_value(self.auth_method.as_deref().unwrap_or(""))
        }
        (FormOptionKind::Password, Some("pwd" | "password" | "passwd")) => {
          field.set_value(self.password.as_str())
        }
        (FormOptionKind::Select, Some("group_list" | "method")) => {
          if let Some(method) = &self.auth_method {
            field.set_choice(method)
          } else {
            continue;
          }
        }
        (FormOptionKind::Hidden, _) => continue,
        _ => return AuthFormResult::Cancelled,
      };
      if result.is_err() {
        return AuthFormResult::Error;
      }
    }
    AuthFormResult::Submit
  }
}

struct Cancel(CommandHandle);

impl Drop for Cancel {
  fn drop(&mut self) {
    let _ = self.0.send(Command::Cancel);
  }
}

async fn relay(local: UnixDatagram, mut pipe: WakingPipe) -> Result<()> {
  let mut buffer = vec![0; 65_535 + 4];
  loop {
    tokio::select! {
      size = local.recv(&mut buffer) => {
        let packet = &buffer[..size?];
        #[cfg(target_vendor = "apple")]
        let Some(packet) = utun::decode(packet) else { continue };
        pipe.tx.try_send(packet);
      }
      outgoing = pipe.rx.recv_async() => {
        let outgoing = outgoing.context("OpenConnect network stack stopped")?;
        let packet = outgoing.as_ref();
        #[cfg(target_vendor = "apple")]
        let Some(packet) = utun::encode(packet, &mut buffer) else { continue };
        local.send(packet).await?;
      }
    }
  }
}

fn parse_interface(config: NetworkConfig) -> Result<Interface> {
  let addresses = [config.address, config.address_v6.or(config.netmask_v6)]
    .into_iter()
    .flatten()
    .map(|value| {
      value
        .split('/')
        .next()
        .unwrap_or_default()
        .parse::<IpAddr>()
    })
    .collect::<Result<Vec<_>, _>>()?;
  let dns = config
    .dns
    .iter()
    .map(|ip| ip.parse())
    .collect::<Result<Vec<_>, _>>()?;
  let routes = Routes {
    include: config
      .split_includes
      .iter()
      .map(parse_route)
      .collect::<Result<_>>()?,
    exclude: config
      .split_excludes
      .iter()
      .map(parse_route)
      .collect::<Result<_>>()?,
  };
  Ok(Interface {
    addresses,
    dns,
    routes,
    mtu: config.mtu.try_into()?,
  })
}

fn parse_route(Route(route): &Route) -> Result<IpNet> {
  if let Ok(net) = route.parse() {
    return Ok(net);
  }
  if let Ok(ip) = route.parse::<IpAddr>() {
    return Ok(ip.into());
  }
  let (ip, mask) = route
    .split_once('/')
    .context("invalid OpenConnect split route")?;
  Ok(Ipv4Net::with_netmask(ip.parse()?, mask.parse::<Ipv4Addr>()?)?.into())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn handles_cstp_address_and_split_route_formats() {
    let interface = parse_interface(NetworkConfig {
      address: Some("10.42.1.2".into()),
      netmask_v6: Some("fd42::2/64".into()),
      mtu: 1390,
      dns: vec!["10.42.1.1".into()],
      split_includes: vec![
        Route("10.42.0.0/255.255.0.0".into()),
        Route("fd42::/64".into()),
      ],
      split_excludes: vec![Route("10.42.1.3".into())],
      ..Default::default()
    })
    .unwrap();
    assert_eq!(interface.addresses.len(), 2);
    assert!(interface.routes.permits("fd42::3".parse().unwrap()));
    assert!(interface.routes.permits("10.42.1.4".parse().unwrap()));
    assert!(!interface.routes.permits("10.42.1.3".parse().unwrap()));
    assert!(!interface.routes.permits("192.0.2.1".parse().unwrap()));
    assert!(parse_route(&Route("10.42.0.0/255.0.255.0".into())).is_err());
  }
}
