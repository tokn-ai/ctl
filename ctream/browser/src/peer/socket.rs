//! One UDP media socket per gateway. Each peer uses its own ICE credentials.
use crate::MediaFamily;
use std::{
  io,
  net::{Ipv4Addr, Ipv6Addr, SocketAddr},
  sync::{Arc, Mutex},
};
use tokio::{net::UdpSocket, runtime::Handle};
use webrtc::{
  api::setting_engine::SettingEngine,
  ice::{
    network_type::NetworkType,
    udp_mux::{UDPMux, UDPMuxDefault, UDPMuxParams},
    udp_network::UDPNetwork,
  },
};

pub(crate) struct MediaSocket {
  address: SocketAddr,
  mux: Mutex<Option<Arc<UDPMuxDefault>>>,
  runtime: Handle,
}

impl MediaSocket {
  pub async fn bind(family: MediaFamily) -> io::Result<Self> {
    let address = match family {
      MediaFamily::Ipv4 => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
      MediaFamily::Ipv6 => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    };
    let socket = UdpSocket::bind(address).await?;
    Ok(Self {
      address: socket.local_addr()?,
      mux: Mutex::new(Some(UDPMuxDefault::new(UDPMuxParams::new(socket)))),
      runtime: Handle::current(),
    })
  }

  pub fn port(&self) -> u16 {
    self.address.port()
  }

  pub(super) fn configure(&self, settings: &mut SettingEngine) -> io::Result<()> {
    let mux = self.mux.lock().unwrap().clone().ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::NotConnected,
        "gateway media socket is closed",
      )
    })?;
    // The ICE mux shares one receive queue across a peer's local candidates.
    // Keep their address family consistent with the sender addresses on this socket.
    settings.set_network_types(vec![match self.address {
      SocketAddr::V4(_) => NetworkType::Udp4,
      SocketAddr::V6(_) => NetworkType::Udp6,
    }]);
    settings.set_udp_network(UDPNetwork::Muxed(mux));
    Ok(())
  }

  pub async fn close(&self) {
    let mux = self.mux.lock().unwrap().take();
    if let Some(mux) = mux {
      let _ = mux.close().await;
    }
  }
}

impl Drop for MediaSocket {
  fn drop(&mut self) {
    // The ICE receive task owns a reference to the mux until explicitly stopped.
    if let Some(mux) = self.mux.get_mut().unwrap().take() {
      self.runtime.spawn(async move {
        let _ = mux.close().await;
      });
    }
  }
}

#[cfg(windows)]
pub(super) fn windows_interfaces() -> io::Result<webrtc::util::vnet::net::Net> {
  use std::collections::BTreeMap;
  use webrtc::util::vnet::{interface::Interface, net::Net};

  // webrtc-util 0.12 reads Windows IPv6 addresses as native-endian u16s.
  // Supply addresses from their network-order bytes while keeping real OS sockets.
  let mut addresses = BTreeMap::<_, Vec<_>>::new();
  for interface in if_addrs::get_if_addrs()? {
    let ip = interface.ip();
    addresses.entry(interface.name).or_default().push(ip.into());
  }
  Ok(Net::Ifs(
    addresses
      .into_iter()
      .map(|(name, ips)| Interface::new(name, ips))
      .collect(),
  ))
}

#[cfg(test)]
mod tests {
  use super::*;
  use tokio::time::{Duration, sleep, timeout};

  #[tokio::test]
  async fn closing_or_dropping_the_media_socket_releases_its_port() {
    for explicit_close in [true, false] {
      let media = MediaSocket::bind(MediaFamily::Ipv4).await.unwrap();
      let address = media.address;
      assert_eq!(
        UdpSocket::bind(address).await.unwrap_err().kind(),
        io::ErrorKind::AddrInUse
      );
      if explicit_close {
        media.close().await;
      } else {
        drop(media);
      }
      // The mux's receive task releases its socket when it observes closure.
      timeout(Duration::from_secs(3), async {
        loop {
          match UdpSocket::bind(address).await {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
              sleep(Duration::from_millis(10)).await
            }
            Err(e) => panic!("rebinding gateway media port: {e}"),
          }
        }
      })
      .await
      .expect("gateway media port released");
    }
  }
}
