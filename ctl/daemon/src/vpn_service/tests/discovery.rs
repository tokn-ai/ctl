use std::fs;

use ctl_ipc::{ClientMessage, ServerMessage};

use super::*;
use crate::vpn_container::fixture::{Fixture, ID, OTHER_ID, inspection};
use crate::vpn_container::{PROTOCOL, RuntimeMetadata};

fn engine(service: &mut VpnService) -> Fixture {
  let fixture = Fixture::new();
  let metadata = RuntimeMetadata::for_connection(&saved_connection()).unwrap();
  fixture.inspect(ID, &inspection(&metadata, ID, true, "running"));
  fs::write(fixture.root.join("inventory"), format!("{ID} {PROTOCOL}\n")).unwrap();
  service.fixture_engine = Some(fixture.engine.clone());
  service.discover_containers = true;
  fixture
}

async fn join(test: &mut TestFixture, connection: VpnConnection, id: &str) -> oneshot::Sender<()> {
  let service = test.service.clone();
  let request = tokio::spawn(async move { service.start_connection(connection).await });
  let ready = timeout(TEST_TIMEOUT, test.starts.recv())
    .await
    .unwrap()
    .unwrap();
  let (mut lease, exit) = FakeLease::new(&test.probe);
  lease.status.container_id = Some(id.into());
  assert!(ready.send(Ok(lease)).is_ok());
  request.await.unwrap().unwrap();
  exit
}

async fn exchange(service: &VpnService, request: ClientMessage) -> (VpnStatus, VpnSnapshot) {
  let state = crate::State {
    vpn_service: Some(service.clone()),
    ..crate::State::default()
  };
  let (mut client, mut server) = ctl_ipc::Stream::pair().unwrap();
  crate::handle_vpn_request(&mut server, &state, request, ctl_ipc::PROTOCOL_VERSION)
    .await
    .unwrap();
  let Some(ServerMessage::VpnStatus {
    status,
    snapshot: Some(snapshot),
  }) = ctl_ipc::read_frame(&mut client).await.unwrap()
  else {
    panic!("expected a VPN status and inventory");
  };
  (*status, snapshot)
}

#[tokio::test]
async fn peer_discovery_is_local_bounded_and_retains_healthy_profiles() {
  let fixture = Fixture::new();
  let mut test = TestFixture::new();
  let mut exits = Vec::new();
  for (profile, container_id) in [("work", ID), ("other", OTHER_ID)] {
    let connection = VpnConnection {
      connection_id: profile.into(),
      name: profile.into(),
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
    lease.source = Some(tailscale::PeerSource {
      connection_id: profile.into(),
      container_id: container_id.into(),
      engine: fixture.engine.clone(),
    });
    exits.push(exit);
    assert!(ready.send(Ok(lease)).is_ok());
    request.await.unwrap().unwrap();
  }
  let peers: serde_json::Map<_, _> = (0..17)
    .map(|n| {
      (
        format!("key-{n}"),
        serde_json::json!({
          "ID": format!("n{n}"), "TailscaleIPs": ["100.64.0.1"], "Online": true,
          "Private": "secret", "HostName": "Builder",
        }),
      )
    })
    .collect();
  fs::write(
    fixture.root.join(format!("peers-{ID}")),
    serde_json::json!({
      "BackendState": "Running", "Peer": peers, "AuthURL": "secret",
    })
    .to_string(),
  )
  .unwrap();
  fs::write(fixture.root.join(format!("peers-{OTHER_ID}")), "secret").unwrap();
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
    assert!(!serde_json::to_string(&message).unwrap().contains("secret"));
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
  let calls = fixture.calls();
  assert_eq!(calls.len(), 2);
  for id in [ID, OTHER_ID] {
    assert!(calls.contains(&format!(
      "exec {id} tailscale --socket=/run/tailscale/tailscaled.sock status --json --peers=true"
    )));
  }
  test.owner.shutdown().await;
}

#[tokio::test]
async fn lifecycle_counts_only_local_leases_without_probing_the_engine() {
  let mut test = TestFixture::new();
  let fixture = engine(&mut test.service);
  assert_eq!(test.service.active_local_count().await.unwrap(), 0);
  let _exit = join(&mut test, saved_connection(), ID).await;
  assert_eq!(test.service.active_local_count().await.unwrap(), 1);
  assert_eq!(test.service.tailscale_sources().await.unwrap().len(), 0);
  assert_eq!(fixture.calls(), [] as [String; 0]);
  test.owner.shutdown().await;
}

#[tokio::test]
async fn only_overlapping_status_requests_share_engine_commands() {
  let mut test = TestFixture::new();
  let fixture = engine(&mut test.service);
  let service = &test.service;
  let mut readers = tokio::task::JoinSet::new();
  for _ in 0..8 {
    let service = service.clone();
    readers.spawn(async move { service.list().await.unwrap() });
  }
  while let Some(result) = readers.join_next().await {
    assert_eq!(result.unwrap().connections[0].state, VpnState::Connected);
  }
  let calls = fixture.calls();
  assert_eq!(calls.len(), 3, "{calls:?}");
  assert!(calls[0].starts_with("ps "));
  assert_eq!(calls[1], format!("container inspect {ID}"));
  assert_eq!(
    calls[2],
    format!("exec {ID} /usr/local/bin/vpn-healthcheck")
  );

  fs::write(fixture.root.join(format!("health-failed-{ID}")), "").unwrap();
  let snapshot = service.list().await.unwrap();
  assert_eq!(snapshot.connections[0].state, VpnState::Starting);
  assert_eq!(snapshot.connections[0].endpoint, None);
  assert_eq!(fixture.calls().len(), 6);

  // Replay the previous independent scans against the same fake engine.
  // Each uses the same three commands but none can share an in-flight read.
  let before = fixture.calls().len();
  for _ in 0..8 {
    service.discover(&[]).await.unwrap();
  }
  assert_eq!(fixture.calls().len() - before, 24);
  test.owner.shutdown().await;
}

#[tokio::test]
async fn start_and_release_each_use_one_fresh_inventory_for_both_replies() {
  let mut test = TestFixture::new();
  let fixture = engine(&mut test.service);
  let _exit = join(&mut test, saved_connection(), ID).await;
  let service = &test.service;
  let (_, in_flight) = service.local_list().await.unwrap();
  fs::write(fixture.root.join(format!("health-failed-{ID}")), "").unwrap();
  let (started, snapshot) = exchange(
    service,
    ClientMessage::StartVpnConnection {
      connection: saved_connection(),
    },
  )
  .await;
  assert_eq!(fixture.calls().len(), 3);
  assert!(
    !in_flight.initialized(),
    "a pre-start scan must never be reused"
  );
  assert_eq!(started, snapshot.connections[0]);
  assert_eq!(started.state, VpnState::Starting);
  assert_eq!(started.endpoint, None);
  assert_eq!(started.locally_connected, Some(true));

  // Model the client's capability check followed by the targeted stop.
  let (_, capabilities) = exchange(service, ClientMessage::VpnStatus).await;
  assert!(capabilities.supports_multiple);
  assert_eq!(fixture.calls().len(), 6);
  let (_, in_flight) = service.local_list().await.unwrap();
  let (released, snapshot) = exchange(
    service,
    ClientMessage::StopVpnById {
      vpn_id: saved_connection().connection_id,
    },
  )
  .await;
  assert_eq!(fixture.calls().len(), 9);
  assert!(
    !in_flight.initialized(),
    "a pre-stop scan must never be reused"
  );
  assert_eq!(test.probe.shutdowns.load(Ordering::SeqCst), 1);
  assert_eq!(released.locally_connected, Some(false));
  assert_eq!(snapshot.connections[0].locally_connected, Some(false));
  assert!(released.message.unwrap().contains("heartbeat"));
  test.owner.shutdown().await;
}

#[tokio::test]
async fn failed_inspection_only_blocks_the_unverified_lease() {
  let mut test = TestFixture::new();
  let fixture = engine(&mut test.service);
  let other = VpnConnection {
    connection_id: "unverified".into(),
    ..saved_connection()
  };
  let _first = join(&mut test, saved_connection(), ID).await;
  let _second = join(&mut test, other.clone(), OTHER_ID).await;
  fixture.inspect(OTHER_ID, &serde_json::json!({}));
  fs::write(
    fixture.root.join("inventory"),
    format!("{ID} {PROTOCOL}\n{OTHER_ID} {PROTOCOL}\n"),
  )
  .unwrap();
  let (affected, snapshot) = exchange(
    &test.service,
    ClientMessage::StartVpnConnection { connection: other },
  )
  .await;
  assert_eq!(snapshot.discovery_warnings.len(), 1);
  assert_eq!(snapshot.connections.len(), 2);
  let healthy = &snapshot.connections[0];
  assert!(!healthy.status_unavailable);
  assert_eq!(
    healthy.endpoint.as_deref(),
    Some("socks5h://127.0.0.1:23456")
  );
  assert_eq!(affected, snapshot.connections[1]);
  assert!(affected.status_unavailable);
  assert!(!affected.running);
  assert_eq!(affected.endpoint, None);
  let (released, _) = exchange(
    &test.service,
    ClientMessage::StopVpnById {
      vpn_id: saved_connection().connection_id,
    },
  )
  .await;
  assert!(!released.status_unavailable);
  assert_eq!(released.locally_connected, Some(false));
  assert!(released.is_route_ready());

  let (unverified, snapshot) = exchange(
    &test.service,
    ClientMessage::StopVpnById {
      vpn_id: "unverified".into(),
    },
  )
  .await;
  assert_eq!(snapshot.discovery_warnings.len(), 1);
  assert_eq!(unverified.container_id.as_deref(), Some(OTHER_ID));
  assert_eq!(unverified.locally_connected, Some(false));
  assert_eq!(unverified.state, VpnState::Connected);
  assert!(unverified.status_unavailable);
  assert!(!unverified.running);
  assert_eq!(unverified.endpoint, None);
  test.owner.shutdown().await;
}

#[tokio::test]
async fn release_after_exit_does_not_advertise_a_shared_connection() {
  let mut test = TestFixture::new();
  let fixture = engine(&mut test.service);
  let _exit = join(&mut test, saved_connection(), ID).await;
  let metadata = RuntimeMetadata::for_connection(&saved_connection()).unwrap();
  fixture.inspect(ID, &inspection(&metadata, ID, false, "exited"));
  let (released, snapshot) = exchange(&test.service, ClientMessage::StopVpn).await;
  assert_eq!(released.state, VpnState::Stopped);
  assert_eq!(released, snapshot.connections[0]);
  assert_eq!(released.message, None);
  test.owner.shutdown().await;
}
