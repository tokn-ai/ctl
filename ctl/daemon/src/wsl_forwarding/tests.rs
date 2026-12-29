use super::*;
use crate::port_forwarding::assert_socket_released;
use ctl_ipc::{PortForwardProtocol, PortForwardState};
use tokio::io::AsyncWriteExt as _;

fn rule(local_port: u16, remote_port: u16) -> LocalPortForward {
  LocalPortForward {
    forward_id: "local-wsl-test".into(),
    protocol: PortForwardProtocol::Tcp,
    bind_address: "127.0.0.1".into(),
    local_port,
    remote_host: "127.0.0.1".into(),
    remote_port,
  }
}

async fn available_port() -> u16 {
  TcpListener::bind("127.0.0.1:0")
    .await
    .unwrap()
    .local_addr()
    .unwrap()
    .port()
}

#[tokio::test]
async fn rejects_non_loopback_and_malformed_destinations_before_starting_wsl() {
  let mut registry = Registry::default();
  let mut forward = rule(51000, 1234);
  forward.bind_address = "0.0.0.0".into();
  assert!(matches!(
    registry.configure(forward, true).await,
    Err(RequestError::InvalidRequest(_))
  ));
  for host in ["-l", "host;echo", "../tmp/socket"] {
    let forward = LocalPortForward {
      remote_host: host.into(),
      ..rule(51000, 1234)
    };
    assert!(matches!(
      registry.configure(forward, true).await,
      Err(RequestError::InvalidRequest(_))
    ));
  }
  assert_eq!(registry.list().await, Vec::<PortForwardStatus>::new());
}

#[tokio::test]
async fn missing_launcher_never_reports_an_active_rule_or_leaks_a_listener() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut registry = Registry::default();
  registry.control.launcher = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
  let forward = rule(available_port().await, 1234);
  let status = registry.configure(forward.clone(), true).await.unwrap();
  assert_eq!(status.state, PortForwardState::Error);
  assert!(status.message.unwrap().contains("wsl.exe"));
  assert_socket_released(|| TcpListener::bind(("127.0.0.1", forward.local_port))).await;
  registry.shutdown().await;
}

#[cfg(unix)]
struct Fixture(PathBuf);

#[cfg(unix)]
impl Drop for Fixture {
  fn drop(&mut self) {
    std::fs::remove_dir_all(&self.0).unwrap();
  }
}

#[cfg(unix)]
fn local_launcher(registry: &mut Registry) -> Fixture {
  let fixture = Fixture(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
  std::fs::create_dir(&fixture.0).unwrap();
  registry.control.launcher = fixture.0.join("wsl.exe");
  ctl_core::test_fixtures::shell_command(
    &registry.control.launcher,
    r#"
    [ "$1" = --cd ] && [ "$2" = '~' ] && [ "$3" = --exec ] || exit 91
    shift 3
    export HOME="${0%/*}"
    if [ -d "$HOME/bin" ]; then export PATH="$HOME/bin"; fi
    exec "$@"
  "#,
  )
  .unwrap();
  fixture
}

#[cfg(unix)]
#[tokio::test]
async fn missing_udp_agent_releases_both_sockets_and_tcp_still_works() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut registry = Registry::default();
  let fixture = local_launcher(&mut registry);
  let bin = fixture.0.join("bin");
  std::fs::create_dir(&bin).unwrap();
  for name in ["bash", "cat"] {
    std::os::unix::fs::symlink(Path::new("/bin").join(name), bin.join(name)).unwrap();
  }
  let port = available_port().await;
  for protocol in [PortForwardProtocol::Udp, PortForwardProtocol::Any] {
    let forward = LocalPortForward {
      protocol,
      ..rule(port, 53)
    };
    let status = registry.configure(forward, true).await.unwrap();
    assert_eq!(status.state, PortForwardState::Error);
    let message = status.message.unwrap();
    assert!(
      message.contains("ctl-agent") && message.contains("WSL"),
      "{message}"
    );
    assert_socket_released(|| TcpListener::bind(("127.0.0.1", port))).await;
    assert_socket_released(|| tokio::net::UdpSocket::bind(("127.0.0.1", port))).await;
  }
  let status = registry.configure(rule(port, 80), true).await.unwrap();
  assert_eq!(status.state, PortForwardState::Active);
  registry.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn combined_rule_negotiates_datagrams_and_shares_usage_and_lifetime() {
  use ctl_proto::forwarding;
  use tokio::net::UdpSocket;

  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut registry = Registry::default();
  let fixture = local_launcher(&mut registry);
  let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let forward = LocalPortForward {
    protocol: PortForwardProtocol::Any,
    ..rule(available_port().await, backend.local_addr().unwrap().port())
  };
  let address = ("127.0.0.1", forward.local_port);

  // The test agent checks the exact negotiated setup, then echoes the framed
  // datagrams, including peer IDs. No Linux ctl installation is needed in CI.
  let mut offer = Vec::new();
  forwarding::write(&mut offer, &forwarding::protocol_offer())
    .await
    .unwrap();
  let mut setup = Vec::new();
  forwarding::negotiate_multiplex_contract(&mut offer.as_slice(), &mut setup)
    .await
    .unwrap();
  forwarding::write(
    &mut setup,
    &forwarding::Request {
      host: forward.remote_host.clone(),
      port: forward.remote_port,
    },
  )
  .await
  .unwrap();
  let mut ready = Vec::new();
  forwarding::write(&mut ready, &forwarding::Response::Ready)
    .await
    .unwrap();
  let bin = fixture.0.join(".tokn/ctl/bin");
  std::fs::create_dir_all(&bin).unwrap();
  std::fs::write(
    fixture.0.join("offer"),
    [forwarding::PREFACE, &offer].concat(),
  )
  .unwrap();
  std::fs::write(fixture.0.join("setup"), &setup).unwrap();
  std::fs::write(fixture.0.join("ready"), ready).unwrap();
  ctl_core::test_fixtures::shell_command(
    bin.join("ctl-agent"),
    format!(
      r#"
    [ "$*" = forward-udp ] || exit 1
    cat "$HOME/offer"
    dd bs=1 count={} 2>/dev/null | cmp "$HOME/setup" - || exit 1
    cat "$HOME/ready"
    exec cat
  "#,
      setup.len()
    ),
  )
  .unwrap();
  let status = registry.configure(forward.clone(), true).await.unwrap();
  assert_eq!(
    status.state,
    PortForwardState::Active,
    "{:?}",
    status.message
  );
  assert_eq!(status.last_used_at_ms, None);
  tokio::time::timeout(Duration::from_secs(10), async {
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    udp.connect(address).await.unwrap();
    udp.send(&[0, 255]).await.unwrap();
    let mut bytes = [0; 3];
    assert_eq!(udp.recv(&mut bytes).await.unwrap(), 2);
    assert_eq!(&bytes[..2], &[0, 255]);
    let status = registry.list().await.pop().unwrap();
    assert!(status.last_used_at_ms.is_some());
    let mut client = TcpStream::connect(address).await.unwrap();
    let (mut peer, _) = backend.accept().await.unwrap();
    peer.write_u16(1234).await.unwrap();
    assert_eq!(client.read_u16().await.unwrap(), 1234);
    registry.configure(forward, false).await.unwrap();
    assert_eq!(registry.list().await, Vec::<PortForwardStatus>::new());
    assert_socket_released(|| TcpListener::bind(address)).await;
    assert_socket_released(|| UdpSocket::bind(address)).await;
  })
  .await
  .expect("both protocols must work and stop together");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn forwards_binary_data_and_half_closes_with_openbsd_netcat() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut registry = Registry::default();
  let _fixture = local_launcher(&mut registry);
  let (mut probe, _, fallback) = start(&registry.control.launcher, None).await.unwrap();
  wait_success(&mut probe).await.unwrap();
  if fallback.is_some() {
    // The Bash-only case is covered separately on minimal Linux images.
    return;
  }
  let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let forward = rule(available_port().await, backend.local_addr().unwrap().port());
  let status = registry.configure(forward.clone(), true).await.unwrap();
  assert_eq!(
    status.state,
    PortForwardState::Active,
    "{:?}",
    status.message
  );
  assert_eq!(status.last_used_at_ms, None);

  let request = [0, 255, 1, b'\r', b'\n'].repeat(32768);
  tokio::time::timeout(START_TIMEOUT, async {
    let mut connection = TcpStream::connect(("127.0.0.1", forward.local_port))
      .await
      .unwrap();
    let (mut peer, _) = backend.accept().await.unwrap();
    tokio::join!(
      async {
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes.len(), request.len());
        assert!(bytes.iter().eq(&request));
        bytes.reverse();
        peer.write_all(&bytes).await.unwrap();
        peer.shutdown().await.unwrap();
      },
      async {
        connection.write_all(&request).await.unwrap();
        connection.shutdown().await.unwrap();
        let mut bytes = Vec::new();
        connection.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.iter().rev().eq(&request));
      }
    );
  })
  .await
  .expect("the relay must propagate EOF in both directions");
  // An observation must not spawn wsl.exe, even after the launcher disappears.
  std::fs::remove_file(&registry.control.launcher).unwrap();
  let status = registry.list().await.pop().unwrap();
  assert_eq!(status.state, PortForwardState::Active);
  assert!(status.last_used_at_ms.is_some());
  registry.configure(forward.clone(), false).await.unwrap();
  assert_eq!(registry.list().await, Vec::<PortForwardStatus>::new());
  assert_socket_released(|| TcpListener::bind(("127.0.0.1", forward.local_port))).await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires a default WSL distribution with OpenBSD netcat"]
async fn forwards_binary_data_to_a_real_wsl_loopback_service() {
  use tokio::io::{AsyncBufReadExt as _, BufReader};

  let mut registry = Registry::default();
  // Bind on Linux loopback, independent of the WSL networking mode. Ask the
  // kernel to choose an unused port and wait for netcat's readiness message.
  let mut backend = Command::new("wsl.exe")
    .args([
      "--cd",
      "~",
      "--exec",
      "/bin/sh",
      "-c",
      "LC_ALL=C exec timeout 60 nc -n -v -l -N 127.0.0.1 0",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  let mut lines = BufReader::new(backend.stderr.take().unwrap()).lines();
  let port = tokio::time::timeout(START_TIMEOUT, async {
    while let Some(line) = lines.next_line().await.unwrap() {
      if let Some(value) = line.strip_prefix("Listening on 127.0.0.1 ") {
        return value.trim().parse::<u16>().unwrap();
      }
    }
    panic!("a Linux loopback listener requires OpenBSD netcat");
  })
  .await
  .unwrap();
  let forward = rule(available_port().await, port);
  let status = registry.configure(forward.clone(), true).await.unwrap();
  assert_eq!(
    status.state,
    PortForwardState::Active,
    "{:?}",
    status.message
  );
  let mut peer_in = backend.stdin.take().unwrap();
  let mut peer_out = backend.stdout.take().unwrap();
  tokio::time::timeout(START_TIMEOUT, async {
    let mut client = TcpStream::connect(("127.0.0.1", forward.local_port))
      .await
      .unwrap();
    let request = [0, 255, 1, b'\r', b'\n'].repeat(32768);
    let mut received = vec![0; request.len()];
    tokio::try_join!(
      client.write_all(&request),
      peer_out.read_exact(&mut received)
    )
    .unwrap();
    assert!(received.iter().eq(&request));
    // Netcat in listen mode may exit when its peer closes the write side.
    // Complete the response before closing the test client's input.
    received.reverse();
    let mut output = vec![0; request.len()];
    tokio::try_join!(peer_in.write_all(&received), client.read_exact(&mut output)).unwrap();
    assert!(output.iter().rev().eq(&request));
    client.shutdown().await.unwrap();
    drop(peer_in);
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    assert!(backend.wait().await.unwrap().success());
  })
  .await
  .expect("WSL failed to forward binary data");
  registry.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn minimal_bash_distribution_relays_binary_streams_and_stops_active_connections() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut registry = Registry::default();
  let fixture = local_launcher(&mut registry);
  let bin = fixture.0.join("bin");
  std::fs::create_dir(&bin).unwrap();
  for name in ["bash", "cat"] {
    std::os::unix::fs::symlink(Path::new("/bin").join(name), bin.join(name)).unwrap();
  }
  let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let forward = rule(available_port().await, backend.local_addr().unwrap().port());
  let status = registry.configure(forward.clone(), true).await.unwrap();
  assert_eq!(
    status.state,
    PortForwardState::Active,
    "{:?}",
    status.message
  );
  tokio::time::timeout(Duration::from_secs(10), async {
    let mut client = TcpStream::connect(("127.0.0.1", forward.local_port))
      .await
      .unwrap();
    let (mut server, _) = backend.accept().await.unwrap();
    client.write_all(&[0, 255]).await.unwrap();
    assert_eq!(server.read_u16().await.unwrap(), 255);
    server.write_all(&[255, 0]).await.unwrap();
    assert_eq!(client.read_u16().await.unwrap(), 65280);
    registry.configure(forward, false).await.unwrap();
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    assert_eq!(server.read(&mut [0]).await.unwrap(), 0);
  })
  .await
  .expect("disabling a rule should close both ends");
}
