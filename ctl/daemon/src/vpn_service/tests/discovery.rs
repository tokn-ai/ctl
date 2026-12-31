use ctl_ipc::tailscale::{Peer, PeerList};
use ctl_ipc::{ClientMessage, ServerMessage};

use super::*;

async fn connected(
  test: &mut TestFixture,
  id: &str,
) -> (
  oneshot::Sender<()>,
  mpsc::Receiver<oneshot::Sender<PeerList>>,
) {
  let connection = VpnConnection {
    connection_id: id.into(),
    name: id.into(),
    settings: VpnSettings::Tailscale {
      hostname: None,
      accept_routes: false,
    },
  };
  let service = test.service.clone();
  let request = tokio::spawn(async move { service.start_connection(connection).await });
  let ready = timeout(TEST_TIMEOUT, test.starts.recv())
    .await
    .unwrap()
    .unwrap();
  let (mut lease, exit) = FakeLease::new(&test.probe);
  let (requests, reader) = mpsc::channel(1);
  lease.source = Some(tailscale::PeerSource {
    connection_id: id.into(),
    requests,
  });
  assert!(ready.send(Ok(lease)).is_ok());
  request.await.unwrap().unwrap();
  (exit, reader)
}

fn peers() -> PeerList {
  PeerList {
    peers: (1..=17)
      .map(|n| Peer {
        node_id: format!("n{n}"),
        name: format!("peer-{n}"),
        dns_name: None,
        addresses: vec![format!("100.65.0.{n}")],
        online: Some(true),
        os: None,
      })
      .collect(),
    incomplete: false,
  }
}

#[tokio::test]
async fn peer_discovery_is_local_bounded_and_retains_healthy_profiles() {
  let mut test = TestFixture::new();
  let (_exit, mut work) = connected(&mut test, "work").await;
  let (_other, closed) = connected(&mut test, "other").await;
  drop(closed);
  let worker = tokio::spawn(async move {
    assert!(work.recv().await.unwrap().send(peers()).is_ok());
  });
  let state = crate::State {
    vpn_service: Some(test.service.clone()),
    ..crate::State::default()
  };
  let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
  crate::handle_vpn_request(
    &mut server,
    &state,
    ClientMessage::ListTailscalePeers,
    ctl_ipc::PROTOCOL_VERSION,
  )
  .await
  .unwrap();
  for count in [16, 1] {
    let message: ServerMessage = ctl_ipc::read_frame(&mut client).await.unwrap().unwrap();
    let ServerMessage::TailscalePeers {
      connection_id,
      peers,
    } = message
    else {
      panic!("expected peers")
    };
    assert_eq!(connection_id, "work");
    assert_eq!(peers.len(), count);
  }
  assert!(matches!(
    ctl_ipc::read_frame(&mut client).await.unwrap(),
    Some(ServerMessage::TailscalePeersComplete { incomplete: true })
  ));
  worker.await.unwrap();
  test.owner.shutdown().await;
}

#[tokio::test]
async fn late_discovery_cannot_attach_peers_to_a_reconnected_profile() {
  let mut test = TestFixture::new();
  let (_exit, mut work) = connected(&mut test, "work").await;
  let service = test.service.clone();
  let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
  let write = tokio::spawn(async move { tailscale::write_peers(&service, &mut server).await });
  let delayed = work.recv().await.unwrap();
  test.service.stop_id("work".into()).await.unwrap();
  let (_second, _new) = connected(&mut test, "work").await;
  assert!(delayed.send(peers()).is_ok());
  write.await.unwrap().unwrap();
  assert!(matches!(
    ctl_ipc::read_frame(&mut client).await.unwrap(),
    Some(ServerMessage::TailscalePeersComplete { incomplete: false })
  ));
  test.owner.shutdown().await;
}
