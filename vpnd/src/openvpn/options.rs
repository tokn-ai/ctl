use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{Result, ensure};
use ipnet::{IpNet, Ipv4Net};
use openvpn_connect::ExternalTunInfo;

use crate::network::{Interface, Routes};

/// Core passes one space-separated option per line via `OptionList::render(0)`.
/// Only consume addressing, DNS and routing data. No shell or route commands.
pub(super) fn parse(options: &str, info: &mut ExternalTunInfo) -> Result<Interface> {
  info.name = "vpnd".into();
  if info.mtu == 0 {
    info.mtu = 1500;
  }
  let mut addresses = Vec::new();
  let mut dns = Vec::new();
  let mut routes = Routes::default();
  let mut redirect = false;
  for line in options.lines() {
    let fields: Vec<_> = line.split_ascii_whitespace().collect();
    match fields.as_slice() {
      ["ifconfig", ip, ..] => {
        let ip = ip.parse::<Ipv4Addr>()?;
        info.vpn_ipv4 = ip.to_string();
        addresses.push(IpAddr::V4(ip));
      }
      ["ifconfig-ipv6", cidr, rest @ ..] => {
        let ip = cidr
          .split('/')
          .next()
          .unwrap_or_default()
          .parse::<Ipv6Addr>()?;
        info.vpn_ipv6 = ip.to_string();
        if let Some(gateway) = rest.first() {
          info.gateway_ipv6 = gateway.parse::<Ipv6Addr>()?.to_string();
        }
        addresses.push(IpAddr::V6(ip));
      }
      ["route-gateway", gateway] if *gateway != "dhcp" => {
        info.gateway_ipv4 = gateway.parse::<Ipv4Addr>()?.to_string();
      }
      ["tun-mtu", mtu] => info.mtu = mtu.parse()?,
      ["dhcp-option", "DNS" | "DNS6", ip] => dns.push(ip.parse()?),
      ["dns", "server", _, "address", servers @ ..] => {
        for server in servers {
          dns.push(server.parse()?);
        }
      }
      ["redirect-gateway", ..] => redirect = true,
      ["route", ip, args @ ..] => {
        let addr = ip.parse::<Ipv4Addr>()?;
        let mask = args
          .first()
          .map_or(Ok(Ipv4Addr::BROADCAST), |mask| mask.parse())?;
        let net = Ipv4Net::with_netmask(addr, mask)?;
        add_route(&mut routes, net.into(), args.get(1).copied());
      }
      ["route-ipv6", cidr, args @ ..] => {
        add_route(&mut routes, cidr.parse()?, args.first().copied());
      }
      _ => {}
    }
  }
  if redirect {
    routes.include.clear();
  }
  ensure!(!addresses.is_empty(), "missing OpenVPN ifconfig");
  let interface = Interface {
    addresses,
    dns,
    routes,
    mtu: info.mtu.try_into()?,
  };
  interface.validate()?;
  Ok(interface)
}

fn add_route(routes: &mut Routes, net: IpNet, gateway: Option<&str>) {
  if gateway == Some("net_gateway") {
    routes.exclude.push(net);
  } else {
    routes.include.push(net);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn consumes_dual_stack_push_options_and_route_exclusions() {
    let mut info = ExternalTunInfo::default();
    let interface = parse(
      "ifconfig 10.20.1.9 255.255.255.0\nifconfig-ipv6 fd21::11/64 fd21::1\n\
       route-gateway 10.20.1.1\ntun-mtu 1400\ndhcp-option DNS 10.20.1.1\n\
       dns server 0 address fd21::1\nroute 10.20.0.0 255.255.0.0\n\
       route 10.20.3.0 255.255.255.0 net_gateway\nroute-ipv6 fd21::/64\n",
      &mut info,
    )
    .unwrap();
    assert_eq!(info.vpn_ipv4, "10.20.1.9");
    assert_eq!(info.gateway_ipv6, "fd21::1");
    assert_eq!(interface.mtu, 1400);
    assert_eq!(interface.dns.len(), 2);
    assert!(interface.routes.permits("10.20.1.2".parse().unwrap()));
    assert!(interface.routes.permits("fd21::3".parse().unwrap()));
    assert!(!interface.routes.permits("10.20.3.9".parse().unwrap()));
    assert!(!interface.routes.permits("192.0.2.1".parse().unwrap()));
  }

  #[test]
  fn rejects_invalid_or_missing_tunnel_configuration() {
    for options in [
      "dhcp-option DNS 10.0.0.1",
      "ifconfig 0.0.0.0 255.255.255.0",
      "ifconfig 10.0.0.1 255.255.255.0\ntun-mtu 0",
      "ifconfig 10.0.0.1 255.255.255.0\nroute 10.1.0.0 invalid",
    ] {
      assert!(parse(options, &mut ExternalTunInfo::default()).is_err());
    }
  }
}
