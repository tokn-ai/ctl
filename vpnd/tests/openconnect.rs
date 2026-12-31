//! Local TLS gateways exercise the actual `OpenConnect` login forms, tunnel
//! negotiation, datagram socket, and return path without host TUN access.

#![cfg(all(unix, feature = "openconnect"))]

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{launch, negotiate, ready};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::{TcpListener, TcpStream, UdpSocket},
  time::timeout,
};
use tokio_rustls::{
  TlsAcceptor,
  rustls::{ServerConfig, crypto::ring, pki_types::PrivatePkcs8KeyDer},
  server::TlsStream,
};

type Stream = BufReader<TlsStream<TcpStream>>;

async fn managed_worker(gateway: &TcpListener, ca: Option<&Path>) -> tokio::process::Child {
  use std::process::Stdio;
  let frame = serde_json::json!({
    "settings": {
      "provider":"openconnect", "url":format!("https://{}", gateway.local_addr().unwrap()),
      "username":"fixture", "password":"private-marker", "auth_method":"group1"
    },
    "identity":null
  });
  let mut command = ctl_core::process::background_command(env!("CARGO_BIN_EXE_vpnd"));
  if let Some(ca) = ca {
    command.env("SSL_CERT_FILE", ca);
  }
  let mut worker = command
    .arg("--managed")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  worker
    .stdin
    .as_mut()
    .unwrap()
    .write_all(format!("{frame}\n").as_bytes())
    .await
    .unwrap();
  worker
}

#[tokio::test]
async fn managed_broker_eof_cancels_an_in_progress_login() {
  let gateway = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let mut worker = managed_worker(&gateway, None).await;
  let (mut connection, _) = timeout(Duration::from_secs(10), gateway.accept())
    .await
    .unwrap()
    .unwrap();
  assert_eq!(connection.read_u8().await.unwrap(), 22); // TLS handshake
  drop(worker.stdin.take());
  let status = timeout(Duration::from_secs(5), worker.wait()).await;
  if status.is_err() {
    let _ = worker.kill().await;
  }
  assert!(
    status
      .expect("worker did not stop after parent EOF")
      .unwrap()
      .success()
  );
  let result = worker.wait_with_output().await.unwrap();
  assert_eq!(result.stdout, b"");
  assert!(!String::from_utf8_lossy(&result.stderr).contains("private-marker"));
}

fn gateway() -> (TlsAcceptor, tempfile::TempDir) {
  let rcgen::CertifiedKey { cert, key_pair } =
    rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
  let tls = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
      vec![cert.der().clone()],
      PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
    )
    .unwrap();
  let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
  std::fs::create_dir_all(&target).unwrap();
  let temp = tempfile::Builder::new()
    .prefix("vpnd-gateway-")
    .tempdir_in(target)
    .unwrap();
  let ca = temp.path().join("test-ca.pem");
  std::fs::write(ca, cert.pem()).unwrap();
  (TlsAcceptor::from(Arc::new(tls)), temp)
}

#[tokio::test]
async fn verified_gateway_exchanges_udp_and_connection_loss_stops_proxy() {
  let (acceptor, temp) = gateway();
  let ca = temp.path().join("test-ca.pem");
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let profile = serde_json::json!({
    "provider":"openconnect", "protocol":"anyconnect",
    "url": format!("https://{}/auth", listener.local_addr().unwrap()),
    "username":"sample-user", "password":"sample-password"
  });
  let mut child = launch(&profile, Some(&ca)).await;
  let result = timeout(Duration::from_secs(15), async {
    let (client, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(acceptor.accept(client).await.unwrap());
    login(&mut stream).await;
    let proxy = ready(&mut child).await;
    exchange_udp(&mut stream, proxy, Wire::Cstp).await;
    drop(listener);
    drop(stream);
    assert!(!child.wait().await.unwrap().success());
    assert!(TcpStream::connect(proxy).await.is_err());
  })
  .await;
  if result.is_err() {
    let _ = child.kill().await;
  }
  result.expect("local CSTP handshake, relay or shutdown timed out");
}

async fn request(stream: &mut Stream, method: &str) -> String {
  let mut line = String::new();
  stream.read_line(&mut line).await.unwrap();
  assert!(line.starts_with(method));
  let mut length = 0;
  loop {
    line.clear();
    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
    if line == "\r\n" {
      break;
    }
    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
      length = value.trim().parse().unwrap();
    }
  }
  let mut data = vec![0; length];
  stream.read_exact(&mut data).await.unwrap();
  String::from_utf8(data).unwrap()
}

async fn xml(stream: &mut Stream, kind: &str, content: &str) {
  let body = format!(
    r#"<?xml version="1.0" encoding="UTF-8"?>
<config-auth client="vpn" type="{kind}" aggregate-auth-version="2">{content}</config-auth>"#
  );
  let response = format!(
    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
    body.len()
  );
  stream.write_all(response.as_bytes()).await.unwrap();
}

async fn login(stream: &mut Stream) {
  request(stream, "POST /auth ").await;
  xml(
    stream,
    "auth-request",
    r#"<auth id="main"><form method="post" action="/auth">
    <input type="text" name="username" label="Username"/>
    <input type="password" name="password" label="Password"/>
  </form></auth>"#,
  )
  .await;
  let reply = request(stream, "POST /auth ").await;
  assert!(reply.contains("sample-user") && reply.contains("sample-password"));
  xml(
    stream,
    "complete",
    r#"<session-token>test-cookie</session-token><auth id="success"/>"#,
  )
  .await;
  request(stream, "CONNECT /CSCOSSLC/tunnel ").await;
  stream
    .write_all(
      b"HTTP/1.1 200 OK\r\nX-CSTP-Version: 1\r\nX-CSTP-Address: 10.78.0.2\r\n\
    X-CSTP-Netmask: 255.255.255.0\r\nX-CSTP-MTU: 1400\r\nX-CSTP-DNS: 10.78.0.1\r\n\
    X-CSTP-DPD: 30\r\nX-CSTP-Keepalive: 30\r\n\r\n",
    )
    .await
    .unwrap();
}

enum Wire {
  Array,
  Cstp,
}
async fn exchange_udp(stream: &mut Stream, proxy: SocketAddr, wire: Wire) {
  let (control, relay) = negotiate(proxy, 3, &[1, 0, 0, 0, 0, 0, 0], 0).await;
  let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  let packet = [0, 0, 0, 1, 10, 78, 0, 1, 0, 42, 1, 2, 3];
  socket.send_to(&packet, relay).await.unwrap();
  let mut header = [0; 8];
  let framing: &[u8] = match wire {
    Wire::Array => &[],
    Wire::Cstp => {
      stream.read_exact(&mut header).await.unwrap();
      assert_eq!(&header[..4], b"STF\x01");
      assert_eq!(u16::from_be_bytes([header[4], header[5]]), 31);
      &header
    }
  };
  let mut data = [0; 31];
  stream.read_exact(&mut data).await.unwrap();
  assert_eq!(&data[12..20], &[10, 78, 0, 2, 10, 78, 0, 1]);
  assert_eq!(&data[28..], &[1, 2, 3]);
  // Swapping addresses and ports leaves both checksums unchanged.
  for i in 12..16 {
    data.swap(i, i + 4);
  }
  data.swap(20, 22);
  data.swap(21, 23);
  // A CSTP datagram must occupy a single TLS record.
  stream.write_all(&[framing, &data].concat()).await.unwrap();
  let mut response = [0; 32];
  let (len, source) = socket.recv_from(&mut response).await.unwrap();
  assert_eq!(source, relay);
  assert_eq!(&response[..len], &packet);
  drop(control);
}

async fn array_login(stream: &mut Stream) {
  let form = request(stream, "POST /prx/000/http/localhost/login ").await;
  for field in ["uname=fixture", "pwd=private-marker", "method=group1"] {
    assert!(form.split('&').any(|value| value == field));
  }
  stream
    .write_all(
      b"HTTP/1.1 200 OK\r\nSet-Cookie: ANsession=fixture; Path=/\r\n\
      Content-Length: 2\r\nConnection: keep-alive\r\n\r\nok",
    )
    .await
    .unwrap();
  request(stream, "GET /vpntunnel ").await;
  stream
    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
    .await
    .unwrap();
  // Array sends two binary requests. Each reply carries a 16-byte header
  // and JSON. The IPv4 addresses in this protocol are little-endian integers.
  for (kind, length, reply) in [
    (0x50, 16, serde_json::json!({"allow_speed_tunnel": 0})),
    (
      0x54,
      48,
      serde_json::json!({
        "client_ipv4": u32::from_le_bytes([10, 78, 0, 2]),
        "client_ipv4_mask": u32::from_le_bytes([255, 255, 255, 0]),
        "dns_servers": [{"ipv4": [u32::from_le_bytes([10, 78, 0, 1])]}]
      }),
    ),
  ] {
    let mut message = vec![0; length];
    stream.read_exact(&mut message).await.unwrap();
    assert_eq!(message[0], kind);
    let mut response = vec![0; 16];
    response[0] = kind;
    response.extend(reply.to_string().bytes());
    let size = u16::try_from(response.len()).unwrap();
    response[2..4].copy_from_slice(&size.to_be_bytes());
    stream.write_all(&response).await.unwrap();
  }
}

#[tokio::test]
async fn managed_array_tunnel_sends_a_clean_ready_event_and_relays_udp_until_eof() {
  let (acceptor, temp) = gateway();
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let mut worker = managed_worker(&listener, Some(&temp.path().join("test-ca.pem"))).await;
  let result = timeout(Duration::from_secs(15), async {
    let (client, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(acceptor.accept(client).await.unwrap());
    array_login(&mut stream).await;
    // The Array library also prints directly to stdout. The broker must
    // receive exactly the managed event, with no native diagnostic prefix.
    let mut events = BufReader::new(worker.stdout.take().unwrap()).lines();
    let line = events.next_line().await.unwrap().unwrap();
    let ctl_ipc::vpnd::Event::Ready {
      endpoint,
      device: None,
    } = serde_json::from_str(&line).unwrap()
    else {
      panic!("Expected a packet tunnel")
    };
    let proxy = ctl_ipc::vpn::parse_loopback_endpoint(&endpoint).unwrap();
    exchange_udp(&mut stream, proxy, Wire::Array).await;
    drop(worker.stdin.take());
    // OpenConnect closes the tunnel and logs out on a fresh TLS connection.
    let (client, _) = listener.accept().await.unwrap();
    let mut logout = BufReader::new(acceptor.accept(client).await.unwrap());
    request(&mut logout, "GET /prx/000/http/localhost/logout ").await;
    logout
      .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
      .await
      .unwrap();
    drop(logout);
    assert!(worker.wait().await.unwrap().success());
    assert!(events.next_line().await.unwrap().is_none());
    assert!(TcpStream::connect(proxy).await.is_err());
  })
  .await;
  if result.is_err() {
    let _ = worker.kill().await;
  }
  result.expect("managed Array login, relay or shutdown timed out");
}
