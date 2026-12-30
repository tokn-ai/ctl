use super::*;
use crate::{VpnConnection, VpnSettings, VpnState};
use zeroize::Zeroizing;

#[test]
fn route_readiness_requires_current_running_status_and_an_endpoint() {
  let mut ready = VpnStatus {
    state: VpnState::Connected,
    running: true,
    endpoint: Some("socks5h://127.0.0.1:1080".into()),
    locally_connected: Some(false),
    ..VpnStatus::default()
  };
  assert!(ready.is_route_ready());
  for phase in [VpnState::Starting, VpnState::Stopping, VpnState::Stopped] {
    ready.state = phase;
    assert!(!ready.is_route_ready());
  }
  ready.state = VpnState::Connected;
  ready.running = false;
  assert!(!ready.is_route_ready());
  ready.running = true;
  ready.status_unavailable = true;
  assert!(!ready.is_route_ready());
  ready.status_unavailable = false;
  ready.endpoint = None;
  assert!(!ready.is_route_ready());
}

#[test]
fn vpn_endpoints_require_a_numeric_loopback_socks5h_address() {
  for valid in ["socks5h://127.0.0.1:1080", "socks5h://[::1]:1080"] {
    assert!(parse_loopback_endpoint(valid).is_some());
  }
  for invalid in [
    "socks5://127.0.0.1:1080",
    "socks5h://localhost:1080",
    "socks5h://192.0.2.1:1080",
    "socks5h://[2001:db8::1]:1080",
    "socks5h://127.0.0.1:0",
    "socks5h://127.0.0.1",
    "socks5h://user@127.0.0.1:1080",
    "socks5h://@127.0.0.1:1080",
    "socks5h://127.0.0.1:1080/",
    "socks5h://127.0.0.1:1080?ignored",
    "socks5h://127.0.0.1:1080#ignored",
  ] {
    assert!(parse_loopback_endpoint(invalid).is_none(), "{invalid}");
  }
}

#[test]
fn authentication_links_are_restricted_to_tailscale_login() {
  assert!(is_tailscale_auth_url(
    "https://login.tailscale.com/a/123abc"
  ));
  for value in [
    "http://login.tailscale.com/a/123",
    "https://login.tailscale.com.evil.test/a/123",
    "https://user@login.tailscale.com/a/123",
    "https://login.tailscale.com:8443/a/123",
    "https://login.tailscale.com/a/123?next=other",
    "https://login.tailscale.com/a/123#other",
    "https://login.tailscale.com/a/",
    "https://login.tailscale.com/a/123/other",
    "https://login.tailscale.com/a/%2f",
    "https://login.tailscale.com/a/123\n",
    "file:///a/123",
    "javascript:alert(1)",
  ] {
    assert!(!is_tailscale_auth_url(value), "{value}");
  }
}

#[test]
fn old_multi_vpn_daemons_do_not_claim_tailscale_support() {
  let old: VpnSnapshot = serde_json::from_value(serde_json::json!({
    "connections":[], "supports_multiple":true
  }))
  .unwrap();
  assert_eq!(old.supported_providers, vec![VpnProvider::Openconnect]);
  assert!(!old.supports_tailscale_enrollment);
  assert_eq!(old.discovery_warnings, Vec::<String>::new());
  let older_tailscale: VpnSnapshot = serde_json::from_value(serde_json::json!({
    "connections":[], "supports_multiple":true, "supported_providers":["openconnect", "tailscale"]
  }))
  .unwrap();
  assert!(!older_tailscale.supports_tailscale_enrollment);
  assert!(
    VpnSnapshot::default()
      .supported_providers
      .contains(&VpnProvider::Tailscale)
  );
}

fn connection() -> VpnConnection {
  VpnConnection {
    connection_id: "test".into(),
    name: "Test VPN".into(),
    settings: VpnSettings::Openconnect {
      url: "https://vpn.example.test".into(),
      username: "test-user".into(),
      password: Zeroizing::new("literal $password='value'\\tail".into()),
      auth_method: None,
      target_ip: None,
    },
  }
}

#[test]
fn connection_validation_rejects_env_injection_without_echoing_values() {
  connection().validate().unwrap();
  let mut spaces = connection();
  if let VpnSettings::Openconnect { password, .. } = &mut spaces.settings {
    *password = Zeroizing::new("   ".into());
  }
  spaces.validate().unwrap();
  for forbidden in ["\n", "\r", "\0"] {
    for field in 0..7 {
      let mut candidate = connection();
      let value = format!("private-marker{forbidden}VPN_PASSWORD=injected");
      let VpnSettings::Openconnect {
        url,
        username,
        password,
        auth_method,
        target_ip,
      } = &mut candidate.settings
      else {
        unreachable!()
      };
      match field {
        0 => candidate.connection_id = value,
        1 => candidate.name = value,
        2 => *url = value,
        3 => *username = value,
        4 => *password = Zeroizing::new(value),
        5 => *auth_method = Some(value),
        _ => *target_ip = Some(value),
      }
      let message = candidate.validate().unwrap_err();
      assert!(!message.contains("private-marker"));
      assert!(!message.contains("injected"));
    }
  }
  for url in [
    "http://vpn.example.test",
    "https://",
    "https://user@vpn.example.test",
  ] {
    let mut candidate = connection();
    if let VpnSettings::Openconnect { url: address, .. } = &mut candidate.settings {
      *address = url.into();
    }
    assert!(candidate.validate().is_err());
  }
  let mut candidate = connection();
  if let VpnSettings::Openconnect { target_ip, .. } = &mut candidate.settings {
    *target_ip = Some("192.0.2.25".into());
  }
  candidate.validate().unwrap();
  if let VpnSettings::Openconnect { target_ip, .. } = &mut candidate.settings {
    *target_ip = Some("not-an-ip".into());
  }
  assert!(candidate.validate().is_err());
}

#[tokio::test]
async fn structured_connection_round_trips_and_preserves_lifecycle_state() {
  let (mut client, mut server) = tokio::io::duplex(16384);
  let expected = VpnStatus {
    vpn_id: Some("test".into()),
    state: VpnState::Connected,
    connection_id: Some("test".into()),
    running: true,
    endpoint: Some("socks5h://127.0.0.1:49152".into()),
    container_name: Some("test-container".into()),
    vpn_url: Some("https://vpn.example.test".into()),
    username: Some("test-user".into()),
    ..VpnStatus::default()
  };
  let response = expected.clone();
  let daemon = tokio::spawn(async move {
    assert!(matches!(
      crate::read_frame(&mut server).await.unwrap(),
      Some(ClientMessage::Handshake { .. })
    ));
    crate::write_frame(
      &mut server,
      &ServerMessage::HandshakeAccepted {
        protocol_version: crate::PROTOCOL_VERSION,
      },
    )
    .await
    .unwrap();
    let Some(ClientMessage::StartVpnConnection { connection: actual }) =
      crate::read_frame(&mut server).await.unwrap()
    else {
      panic!("expected saved connection");
    };
    assert!(actual == connection());
    crate::write_frame(
      &mut server,
      &ServerMessage::VpnStatus {
        status: Box::new(response),
        snapshot: None,
      },
    )
    .await
    .unwrap();
  });
  let actual = exchange(
    &mut client,
    &ClientMessage::StartVpnConnection {
      connection: connection(),
    },
    true,
  )
  .await
  .unwrap();
  assert_eq!(actual.status, expected);
  assert_eq!(
    serde_json::to_value(actual.status).unwrap()["state"],
    "connected"
  );
  daemon.await.unwrap();
}

#[tokio::test]
async fn handshake_rejects_mismatched_protocol_and_preserves_daemon_error_codes() {
  for response in [
    ServerMessage::HandshakeAccepted {
      protocol_version: ctl_core::protocol::ProtocolVersion::new(1, 0, 11),
    },
    ServerMessage::Error {
      code: "synthetic_failure".into(),
      message: "synthetic diagnostic".into(),
    },
  ] {
    let (mut client, mut server) = tokio::io::duplex(1024);
    let daemon = tokio::spawn(async move {
      let _: Option<ClientMessage> = crate::read_frame(&mut server).await.unwrap();
      crate::write_frame(&mut server, &response).await.unwrap();
    });
    let error = exchange(&mut client, &ClientMessage::VpnStatus, true)
      .await
      .unwrap_err();
    assert!(matches!(
      error.code(),
      "ctld_protocol_version_mismatch" | "synthetic_failure"
    ));
    daemon.await.unwrap();
  }
}

#[tokio::test]
async fn managed_discovery_requires_the_new_contract_before_sending_the_request() {
  let (mut client, mut server) = tokio::io::duplex(1024);
  let daemon = tokio::spawn(async move {
    let Some(ClientMessage::Handshake { protocol }) = crate::read_frame(&mut server).await.unwrap()
    else {
      panic!("expected handshake")
    };
    assert!(protocol.accepts(crate::CONTRACT_V1_5_22));
    crate::write_frame(
      &mut server,
      &ServerMessage::HandshakeAccepted {
        protocol_version: crate::CONTRACT_V1_5_22,
      },
    )
    .await
    .unwrap();
    assert!(
      crate::read_frame::<_, ClientMessage>(&mut server)
        .await
        .unwrap()
        .is_none()
    );
  });
  assert!(matches!(
    discover_peers(&mut client, true).await,
    Err(VpnError::TailscaleDiscoveryUnsupported)
  ));
  drop(client);
  daemon.await.unwrap();
}

#[tokio::test]
async fn discovery_collects_only_complete_bounded_peer_responses() {
  for complete in [false, true] {
    let (mut client, mut server) = tokio::io::duplex(1024);
    let daemon = tokio::spawn(async move {
      let _: Option<ClientMessage> = crate::read_frame(&mut server).await.unwrap();
      crate::write_frame(
        &mut server,
        &ServerMessage::HandshakeAccepted {
          protocol_version: crate::CONTRACT_V1_5_23,
        },
      )
      .await
      .unwrap();
      assert!(matches!(
        crate::read_frame(&mut server).await.unwrap(),
        Some(ClientMessage::ListTailscalePeers)
      ));
      for (id, count) in [("one", 16), ("one", 1), ("two", 0)] {
        let peers = (0..count)
          .map(|index| crate::tailscale::Peer {
            node_id: format!("n{count}-{index}"),
            name: "Example".into(),
            addresses: vec!["100.64.0.1".into()],
            dns_name: None,
            online: Some(true),
            os: None,
          })
          .collect();
        crate::write_frame(
          &mut server,
          &ServerMessage::TailscalePeers {
            connection_id: id.into(),
            peers,
          },
        )
        .await
        .unwrap();
      }
      if complete {
        crate::write_frame(
          &mut server,
          &ServerMessage::TailscalePeersComplete { incomplete: true },
        )
        .await
        .unwrap();
      }
    });
    let result = discover_peers(&mut client, true).await;
    if complete {
      let result = result.unwrap();
      assert_eq!(result.profiles["one"].len(), 17);
      assert_eq!(result.profiles["two"], Vec::<crate::tailscale::Peer>::new());
      assert!(result.incomplete);
    } else {
      assert!(matches!(result, Err(VpnError::ConnectionClosed)));
    }
    daemon.await.unwrap();
  }
}

#[tokio::test]
async fn legacy_contract_never_receives_an_openvpn_profile() {
  let (mut client, mut server) = tokio::io::duplex(1024);
  let daemon = tokio::spawn(async move {
    let Some(ClientMessage::Handshake { protocol }) = crate::read_frame(&mut server).await.unwrap()
    else {
      panic!("expected a protocol offer");
    };
    assert!(protocol.accepts(crate::CONTRACT_V1_3_19));
    crate::write_frame(
      &mut server,
      &ServerMessage::HandshakeAccepted {
        protocol_version: crate::CONTRACT_V1_3_19,
      },
    )
    .await
    .unwrap();
    assert!(
      crate::read_frame::<_, ClientMessage>(&mut server)
        .await
        .unwrap()
        .is_none()
    );
  });
  let mut connection = connection();
  connection.settings = VpnSettings::Openvpn {
    config: Zeroizing::new("fixture profile".into()),
    username: None,
    password: None,
  };
  let error = exchange(
    &mut client,
    &ClientMessage::StartVpnConnection { connection },
    true,
  )
  .await
  .unwrap_err();
  assert_eq!(error.code(), "vpn_provider_unsupported");
  drop(client);
  daemon.await.unwrap();
}

#[test]
fn status_defaults_missing_optional_metadata() {
  let status: VpnStatus = serde_json::from_str(
    r#"{
    "state":"connected","connection_id":"test","running":true,
    "endpoint":"socks5h://127.0.0.1:49152","container_name":"test-container"
  }"#,
  )
  .unwrap();
  assert!(status.running);
  assert_eq!(status.vpn_url, None);
  assert_eq!(status.username, None);
}

#[cfg(unix)]
mod endpoints {
  use std::os::unix::fs::PermissionsExt as _;
  use std::sync::atomic::{AtomicU64, Ordering};

  use tokio::net::UnixListener;

  use super::*;

  struct Fixture(PathBuf);

  impl Fixture {
    fn new() -> Self {
      static NEXT: AtomicU64 = AtomicU64::new(0);
      // Keep Unix socket paths short even when macOS uses a long TMPDIR.
      let directory = std::env::temp_dir().join(format!(
        "vpn{:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
      ));
      std::fs::create_dir(&directory).unwrap();
      std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
      Self(directory)
    }
  }

  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  async fn read_request(listener: &UnixListener) -> (crate::Stream, ClientMessage) {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert!(matches!(
      crate::read_frame(&mut stream).await.unwrap(),
      Some(ClientMessage::Handshake { protocol }) if protocol.accepts(crate::PROTOCOL_VERSION)
    ));
    crate::write_frame(
      &mut stream,
      &ServerMessage::HandshakeAccepted {
        protocol_version: crate::PROTOCOL_VERSION,
      },
    )
    .await
    .unwrap();
    let request = crate::read_frame(&mut stream).await.unwrap().unwrap();
    (stream, request)
  }

  #[tokio::test]
  async fn helper_preparation_does_not_consume_the_vpn_exchange_deadline() {
    let _execution_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let fixture = Fixture::new();
    let executable = fixture.0.join("ctld");
    std::fs::write(
      &executable,
      format!(
        "#!/bin/sh\nif [ \"$1\" = --component-info ]; then printf '%s\\n' '{}'; fi\n",
        serde_json::to_string(&ctl_core::component::ComponentInfo {
          build: ctl_core::component::build_info(),
          protocols: crate::lifecycle::DaemonBinaryInfo::current().protocols
        })
        .unwrap()
      ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = tokio::time::timeout(
      Duration::from_secs(5),
      tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
          "--exact",
          "vpn::tests::endpoints::provider_deadline_child",
          "--nocapture",
        ])
        .env("CTLD_VPN_PROVIDER_TEST", "true")
        .env("CTLD_VPN_PROVIDER_EXECUTABLE", &executable)
        .env("CTLD_VPN_PROVIDER_SOCKET", fixture.0.join("prepared.sock"))
        .env("HOME", &fixture.0)
        .env_remove("CTLD_BIN")
        .kill_on_drop(true)
        .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
  }

  #[tokio::test]
  async fn provider_deadline_child() {
    fn delayed_provider() -> crate::DaemonExecutableFuture {
      Box::pin(async {
        // Longer than the VPN exchange deadline, as a cold Apple assessment
        // can be longer than a capabilities query on the first invocation.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let listener = UnixListener::bind(std::env::var_os("CTLD_VPN_PROVIDER_SOCKET").unwrap())?;
        tokio::spawn(async move {
          let (mut stream, request) = read_request(&listener).await;
          assert!(matches!(request, ClientMessage::VpnStatus));
          crate::write_frame(
            &mut stream,
            &ServerMessage::VpnStatus {
              status: Box::default(),
              snapshot: None,
            },
          )
          .await
          .unwrap();
        });
        Ok(Some(PathBuf::from(
          std::env::var_os("CTLD_VPN_PROVIDER_EXECUTABLE").unwrap(),
        )))
      })
    }
    if std::env::var_os("CTLD_VPN_PROVIDER_TEST").is_none() {
      return;
    }
    crate::register_daemon_executable_provider(delayed_provider).unwrap();
    let client = Client::new(PathBuf::from(
      std::env::var_os("CTLD_VPN_PROVIDER_SOCKET").unwrap(),
    ));
    let response = client
      .request(ClientMessage::VpnStatus, true, Duration::from_millis(100))
      .await
      .unwrap();
    assert_eq!(response.status, VpnStatus::default());
  }

  #[tokio::test]
  async fn passive_connections_and_unresponsive_exchanges_keep_their_deadline() {
    let fixture = Fixture::new();
    let socket = fixture.0.join("silent.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    let client = Client::new(socket);
    for start_daemon in [false, true] {
      assert!(matches!(
        client
          .request(
            ClientMessage::VpnStatus,
            start_daemon,
            Duration::from_millis(10)
          )
          .await,
        Err(VpnError::Timeout)
      ));
    }
  }

  #[tokio::test]
  async fn tailscale_requires_explicit_support_before_sending_settings() {
    for supported in [false, true] {
      let fixture = Fixture::new();
      let path = fixture.0.join("tailscale.sock");
      let listener = UnixListener::bind(&path).unwrap();
      let client = Client::new(path);
      let daemon = tokio::spawn(async move {
        let (mut stream, message) = read_request(&listener).await;
        assert!(matches!(message, ClientMessage::VpnStatus));
        crate::write_frame(
          &mut stream,
          &ServerMessage::VpnStatus {
            status: Box::default(),
            snapshot: Some(VpnSnapshot {
              supported_providers: if supported {
                vec![VpnProvider::Openconnect, VpnProvider::Tailscale]
              } else {
                vec![VpnProvider::Openconnect]
              },
              ..VpnSnapshot::default()
            }),
          },
        )
        .await
        .unwrap();
        drop(stream);
        if supported {
          let (mut stream, message) = read_request(&listener).await;
          assert!(
            matches!(message, ClientMessage::StartVpnConnection { connection } if connection.provider() == VpnProvider::Tailscale)
          );
          crate::write_frame(
            &mut stream,
            &ServerMessage::VpnStatus {
              status: Box::new(VpnStatus {
                provider: VpnProvider::Tailscale,
                state: VpnState::Starting,
                auth_url: Some("https://login.tailscale.com/a/123abc".into()),
                ..VpnStatus::default()
              }),
              snapshot: None,
            },
          )
          .await
          .unwrap();
        } else {
          assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
              .await
              .is_err()
          );
        }
      });
      let result = client
        .start_connection(VpnConnection {
          connection_id: "tailnet".into(),
          name: "Tailnet".into(),
          settings: VpnSettings::Tailscale {
            hostname: None,
            accept_routes: false,
          },
        })
        .await;
      if supported {
        let status = result.unwrap();
        assert_eq!(status.state, VpnState::Starting);
        assert!(status.auth_url.is_some());
      } else {
        assert!(matches!(result, Err(VpnError::TailscaleUnsupported)));
      }
      daemon.await.unwrap();
    }
  }

  #[tokio::test]
  async fn enrollment_fails_preflight_when_container_discovery_is_unavailable() {
    let fixture = Fixture::new();
    let path = fixture.0.join("enrollment.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let client = Client::new(path);
    let daemon = tokio::spawn(async move {
      let (mut stream, message) = read_request(&listener).await;
      assert!(matches!(message, ClientMessage::VpnStatus));
      crate::write_frame(
        &mut stream,
        &ServerMessage::VpnStatus {
          status: Box::default(),
          snapshot: Some(VpnSnapshot {
            supports_tailscale_enrollment: true,
            discovery_warnings: vec!["Start Docker or Podman.".into()],
            ..VpnSnapshot::default()
          }),
        },
      )
      .await
      .unwrap();
    });
    let error = client
      .ensure_tailscale_enrollment_supported()
      .await
      .unwrap_err();
    assert_eq!(error.code(), "vpn_discovery_incomplete");
    assert!(error.to_string().contains("Start Docker or Podman."));
    daemon.await.unwrap();
  }

  #[tokio::test]
  async fn forgetting_identity_requires_capability_and_explicit_acknowledgement() {
    for (supported, acknowledge) in [(false, false), (true, false), (true, true)] {
      let fixture = Fixture::new();
      let path = fixture.0.join("enrollment.sock");
      let listener = UnixListener::bind(&path).unwrap();
      let client = Client::new(path);
      let daemon = tokio::spawn(async move {
        let (mut stream, message) = read_request(&listener).await;
        assert!(matches!(message, ClientMessage::VpnStatus));
        crate::write_frame(
          &mut stream,
          &ServerMessage::VpnStatus {
            status: Box::default(),
            snapshot: Some(VpnSnapshot {
              supports_tailscale_enrollment: supported,
              ..VpnSnapshot::default()
            }),
          },
        )
        .await
        .unwrap();
        drop(stream);
        if supported {
          let (mut stream, message) = read_request(&listener).await;
          assert!(
            matches!(message, ClientMessage::ForgetTailscaleIdentity { connection_id } if connection_id == "draft")
          );
          let response = if acknowledge {
            ServerMessage::VpnIdentityForgotten
          } else {
            ServerMessage::VpnStatus {
              status: Box::default(),
              snapshot: None,
            }
          };
          crate::write_frame(&mut stream, &response).await.unwrap();
        } else {
          assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
              .await
              .is_err()
          );
        }
      });
      let result = client.forget_tailscale_identity("draft").await;
      match (supported, acknowledge) {
        (false, _) => assert_eq!(result.unwrap_err().code(), "vpn_enrollment_unsupported"),
        (true, false) => assert!(matches!(result, Err(VpnError::UnexpectedResponse))),
        (true, true) => result.unwrap(),
      }
      daemon.await.unwrap();
    }
  }

  #[tokio::test]
  async fn invalid_identity_cleanup_never_contacts_the_owner() {
    let fixture = Fixture::new();
    let listener = UnixListener::bind(fixture.0.join("unused.sock")).unwrap();
    let client = Client::new(fixture.0.join("unused.sock"));
    for id in ["", "bad id", "bad\nidentity"] {
      assert_eq!(
        client
          .forget_tailscale_identity(id)
          .await
          .unwrap_err()
          .code(),
        "vpn_invalid_connection"
      );
    }
    assert!(
      tokio::time::timeout(Duration::from_millis(50), listener.accept())
        .await
        .is_err()
    );
  }

  #[tokio::test]
  async fn every_operation_uses_the_explicit_endpoint() {
    let fixture = Fixture::new();
    let selected = fixture.0.join("selected.sock");
    let other = UnixListener::bind(fixture.0.join("other.sock")).unwrap();
    let listener = UnixListener::bind(&selected).unwrap();
    let client = Client::new(selected);
    let expected = VpnStatus {
      vpn_id: Some("legacy".into()),
      endpoint: Some("socks5h://127.0.0.1:49152".into()),
      running: true,
      state: VpnState::Connected,
      ..VpnStatus::default()
    };
    let response = expected.clone();
    let daemon = tokio::spawn(async move {
      for operation in 0..4 {
        let (mut stream, request) = read_request(&listener).await;
        match (operation, request) {
          (0, ClientMessage::VpnStatus) | (3, ClientMessage::StopVpn) => {}
          (1, ClientMessage::StartVpn { env_file }) => {
            assert_eq!(env_file, std::path::absolute("test.env").unwrap());
          }
          (2, ClientMessage::StartVpnConnection { connection: actual }) => {
            assert!(actual == connection());
          }
          _ => panic!("VPN client sent an unexpected operation"),
        }
        crate::write_frame(
          &mut stream,
          &ServerMessage::VpnStatus {
            status: Box::new(response.clone()),
            snapshot: None,
          },
        )
        .await
        .unwrap();
      }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
      assert_eq!(client.status().await.unwrap(), expected);
      assert_eq!(client.start("test.env".into()).await.unwrap(), expected);
      assert_eq!(
        client.start_connection(connection()).await.unwrap(),
        expected
      );
      assert_eq!(client.stop().await.unwrap(), expected);
      daemon.await.unwrap();
    })
    .await
    .unwrap();
    assert!(
      tokio::time::timeout(Duration::from_millis(20), other.accept())
        .await
        .is_err()
    );
  }

  #[tokio::test]
  async fn missing_or_stale_explicit_endpoint_does_not_start_a_daemon() {
    // A concurrently forked child can retain this listener until exec even
    // after the parent closes it, making a supposedly stale endpoint connect.
    let _execution_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let fixture = Fixture::new();
    for stale in [false, true] {
      let selected = fixture
        .0
        .join(if stale { "stale.sock" } else { "missing.sock" });
      if stale {
        drop(std::os::unix::net::UnixListener::bind(&selected).unwrap());
        assert_eq!(
          std::os::unix::net::UnixStream::connect(&selected)
            .unwrap_err()
            .kind(),
          std::io::ErrorKind::ConnectionRefused
        );
      }
      let existed = selected.exists();
      let client = Client::new(selected.clone());
      assert_eq!(client.status().await.unwrap(), VpnStatus::default());
      assert_eq!(client.stop().await.unwrap(), VpnStatus::default());
      let inventory = client.list().await.unwrap();
      assert_eq!(inventory.connections, Vec::<VpnStatus>::new());
      assert_eq!(inventory.discovery_warnings.len(), 1);
      assert!(inventory.discovery_warnings[0].contains("ctld is not running"));
      assert_eq!(
        client.stop_id("missing").await.unwrap(),
        VpnStatus::default()
      );
      assert_eq!(selected.exists(), existed);
    }
  }

  #[tokio::test]
  async fn explicit_endpoint_connection_errors_are_not_reported_as_stopped() {
    let fixture = Fixture::new();
    let selected = fixture.0.join("not-a-directory");
    std::fs::write(&selected, "fixture").unwrap();
    let client = Client::new(selected.join("ctld.sock"));
    assert_eq!(
      client.status().await.unwrap_err().code(),
      "ctld_connection_failed"
    );
    assert_eq!(
      client.stop().await.unwrap_err().code(),
      "ctld_connection_failed"
    );
  }

  #[tokio::test]
  async fn action_snapshots_come_from_the_mutation_reply() {
    let fixture = Fixture::new();
    let selected = fixture.0.join("selected.sock");
    let listener = UnixListener::bind(&selected).unwrap();
    let client = Client::new(selected);
    let server = tokio::spawn(async move {
      for phase in ["started", "before stop", "released"] {
        let (mut stream, request) = read_request(&listener).await;
        assert!(matches!(
          (phase, request),
          ("started", ClientMessage::StartVpnConnection { .. })
            | ("before stop", ClientMessage::VpnStatus)
            | ("released", ClientMessage::StopVpnById { .. })
        ));
        crate::write_frame(
          &mut stream,
          &ServerMessage::VpnStatus {
            status: Box::default(),
            snapshot: Some(VpnSnapshot {
              supports_multiple: true,
              discovery_warnings: vec![phase.into()],
              ..VpnSnapshot::default()
            }),
          },
        )
        .await
        .unwrap();
      }
    });
    let (_, started) = client
      .start_connection_with_snapshot(connection())
      .await
      .unwrap();
    assert_eq!(started.unwrap().discovery_warnings, ["started"]);
    let (_, released) = client.stop_id_with_snapshot("test").await.unwrap();
    assert_eq!(released.unwrap().discovery_warnings, ["released"]);
    server.await.unwrap();
  }

  #[tokio::test]
  async fn targeted_stop_uses_the_selected_id_when_supported() {
    let fixture = Fixture::new();
    let selected = fixture.0.join("selected.sock");
    let listener = UnixListener::bind(&selected).unwrap();
    let client = Client::new(selected);
    let server = tokio::spawn(async move {
      let (mut stream, request) = read_request(&listener).await;
      assert!(matches!(request, ClientMessage::VpnStatus));
      let status = VpnStatus {
        vpn_id: Some("selected-profile".into()),
        connection_id: Some("selected-profile".into()),
        state: VpnState::Connected,
        running: true,
        ..VpnStatus::default()
      };
      let snapshot = Some(VpnSnapshot {
        connections: vec![
          status.clone(),
          VpnStatus {
            vpn_id: Some("other-profile".into()),
            state: VpnState::Starting,
            ..VpnStatus::default()
          },
        ],
        supports_multiple: true,
        ..VpnSnapshot::default()
      });
      crate::write_frame(
        &mut stream,
        &ServerMessage::VpnStatus {
          status: Box::new(status),
          snapshot,
        },
      )
      .await
      .unwrap();
      let (mut stream, request) = read_request(&listener).await;
      assert!(
        matches!(request, ClientMessage::StopVpnById { vpn_id } if vpn_id == "selected-profile")
      );
      crate::write_frame(
        &mut stream,
        &ServerMessage::VpnStatus {
          status: Box::default(),
          snapshot: None,
        },
      )
      .await
      .unwrap();
    });
    assert_eq!(
      client.stop_id("selected-profile").await.unwrap(),
      VpnStatus::default()
    );
    server.await.unwrap();
  }

  #[tokio::test]
  async fn legacy_targeted_stop_never_sends_an_unqualified_stop() {
    for (connection_id, expected_error) in [
      (
        Some("selected-profile"),
        Some("vpn_targeted_stop_unsupported"),
      ),
      (Some("different-profile"), Some("vpn_not_found")),
      (None, None),
    ] {
      let fixture = Fixture::new();
      let selected = fixture.0.join("selected.sock");
      let listener = UnixListener::bind(&selected).unwrap();
      let client = Client::new(selected);
      let server = tokio::spawn(async move {
        let (mut stream, request) = read_request(&listener).await;
        assert!(matches!(request, ClientMessage::VpnStatus));
        let status = connection_id.map_or_else(VpnStatus::default, |id| VpnStatus {
          connection_id: Some(id.into()),
          state: VpnState::Connected,
          running: true,
          ..VpnStatus::default()
        });
        crate::write_frame(
          &mut stream,
          &ServerMessage::VpnStatus {
            status: Box::new(status),
            snapshot: None,
          },
        )
        .await
        .unwrap();
        assert!(
          tokio::time::timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err()
        );
      });
      let result = client.stop_id("selected-profile").await;
      if let Some(code) = expected_error {
        let error = result.unwrap_err();
        assert_eq!(error.code(), code);
        if code == "vpn_targeted_stop_unsupported" {
          assert!(error.to_string().contains("update ctld"));
          assert!(error.to_string().contains("ctl vpn stop"));
        }
      } else {
        assert_eq!(result.unwrap(), VpnStatus::default());
      }
      server.await.unwrap();
    }
  }
}

#[test]
fn legacy_status_ids_are_stable_and_do_not_claim_multi_connection_support() {
  for (connection_id, container_name, expected) in [
    (Some("saved"), Some("container"), "saved"),
    (None, Some("container"), "container"),
    (None, None, "legacy"),
  ] {
    let status = VpnStatus {
      connection_id: connection_id.map(str::to_owned),
      container_name: container_name.map(str::to_owned),
      running: true,
      state: VpnState::Connected,
      ..VpnStatus::default()
    };
    let leaf = normalize_status(status.clone());
    let snapshot = Response {
      status,
      snapshot: None,
    }
    .snapshot();
    assert!(!snapshot.supports_multiple);
    assert_eq!(snapshot.connections, vec![leaf]);
    assert_eq!(snapshot.connections[0].vpn_id.as_deref(), Some(expected));
  }
  let legacy: ServerMessage = serde_json::from_value(serde_json::json!({
    "type":"vpn_status", "status": { "endpoint":null,"container_name":null,"running":false,"connection_id":null,"state":"stopped" }
  })).unwrap();
  assert!(matches!(
    legacy,
    ServerMessage::VpnStatus { snapshot: None, .. }
  ));
  assert_eq!(
    Response {
      status: VpnStatus::default(),
      snapshot: None
    }
    .snapshot(),
    VpnSnapshot {
      connections: vec![],
      supports_multiple: false,
      supported_providers: vec![VpnProvider::Openconnect],
      supports_tailscale_enrollment: false,
      discovery_warnings: Vec::new(),
    }
  );
}

#[test]
fn local_daemon_selection_preserves_signed_and_explicit_scopes() {
  assert_eq!(
    select_socket_path(None, "signed-development.sock".into()),
    PathBuf::from("signed-development.sock")
  );
  assert_eq!(
    select_socket_path(
      Some("vpn-override.sock".into()),
      "signed-development.sock".into()
    ),
    PathBuf::from("vpn-override.sock")
  );
}

#[test]
fn shared_status_is_additive_and_legacy_ownership_remains_unknown() {
  let legacy: VpnStatus = serde_json::from_value(serde_json::json!({
    "endpoint":null,"container_name":null,"running":false,"connection_id":null,"state":"stopped"
  }))
  .unwrap();
  assert!(!legacy.shared_container);
  assert_eq!(legacy.locally_connected, None);
  assert_eq!(legacy.container_id, None);
  let shared = VpnStatus {
    vpn_id: Some("profile-one".into()),
    container_id: Some("container-id".into()),
    shared_container: true,
    locally_connected: Some(false),
    state: VpnState::Connected,
    running: true,
    ..VpnStatus::default()
  };
  let serialized = serde_json::to_value(&shared).unwrap();
  assert_eq!(serialized["locally_connected"], false);
  assert_eq!(
    serde_json::from_value::<VpnStatus>(serialized).unwrap(),
    shared
  );
  let legacy_serialized = serde_json::to_value(legacy).unwrap();
  assert!(legacy_serialized.get("locally_connected").is_none());
  assert!(legacy_serialized.get("shared_container").is_none());
}
