//! A second `WireGuard` peer and its DNS, TCP, and UDP services live entirely in
//! memory. Only encrypted `WireGuard` packets and SOCKS requests use loopback.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

mod common;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use boringtun::{
  noise::{Tunn, TunnResult},
  x25519::{PublicKey, StaticSecret},
};
use common::{launch, negotiate, ready};
use hickory_proto::{
  op::Message,
  rr::{RData, Record, RecordType, rdata::A},
};
use tokio::{
  io::{AsyncReadExt, AsyncWriteExt},
  net::UdpSocket,
  time::timeout,
};
use ts_netstack_smoltcp::{
  CreateSocket, HasChannel, WakingPipe,
  netcore::{Channel, Config, NetstackControl},
};

const SERVER: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);

#[tokio::test]
async fn real_tunnel_through_the_daemon() {
  let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  let (mut stack, pipe) = ts_netstack_smoltcp::piped(Config::default());
  let channel = stack.command_channel();
  let private = StaticSecret::from(rand::random::<[u8; 32]>());
  let server = StaticSecret::from(rand::random::<[u8; 32]>());
  let psk = rand::random::<[u8; 32]>();
  let config = format!(
    "[Interface]\nPrivateKey = {}\nAddress = 10.77.0.1/24, fd77::1/64\nDNS = {SERVER}\n\
     [Peer]\nPublicKey = {}\nPresharedKey = {}\nEndpoint = {}\nAllowedIPs = 10.77.0.0/24, fd77::/64\n",
    BASE64_STANDARD.encode(private.to_bytes()),
    BASE64_STANDARD.encode(PublicKey::from(&server).as_bytes()),
    BASE64_STANDARD.encode(psk),
    socket.local_addr().unwrap()
  );
  let tunnel = Box::new(Tunn::new(
    server,
    PublicKey::from(&private),
    Some(psk),
    None,
    7,
    None,
  ));
  let profile = serde_json::json!({"provider":"wireguard", "config":config});
  let mut child = launch(&profile, None).await;
  let result = timeout(Duration::from_secs(20), async {
    tokio::select! {
      () = stack.run_tokio() => panic!("network stack exited"),
      () = respond(socket, tunnel, pipe) => panic!("peer exited"),
      () = async {
        channel.set_ips([IpAddr::V4(SERVER), "fd77::2".parse().unwrap()]).await.unwrap();
        let proxy = ready(&mut child).await;
        tokio::join!(services(channel), exercise(proxy));
      } => (),
    }
  })
  .await;
  child.kill().await.unwrap();
  result.expect("timed out waiting for VPN traffic");
}

async fn respond(socket: UdpSocket, mut tunnel: Box<Tunn>, mut pipe: WakingPipe) {
  let mut packet = vec![0; 65_535];
  let mut output = vec![0; 65_600];
  let mut peer = None;
  loop {
    let (dest, result) = tokio::select! {
      incoming = socket.recv_from(&mut packet) => {
        let (len, addr) = incoming.unwrap();
        assert_eq!(*peer.get_or_insert(addr), addr);
        (addr, tunnel.decapsulate(Some(addr.ip()), &packet[..len], &mut output))
      }
      outgoing = pipe.rx.recv_async() => {
        (peer.unwrap(), tunnel.encapsulate(&outgoing.unwrap(), &mut output))
      }
    };
    match result {
      TunnResult::WriteToNetwork(data) => {
        socket.send_to(data, dest).await.unwrap();
      }
      TunnResult::WriteToTunnelV4(data, _) | TunnResult::WriteToTunnelV6(data, _) => {
        pipe.tx.send_async(data).await;
      }
      TunnResult::Done => (),
      TunnResult::Err(error) => panic!("test peer rejected packet: {error:?}"),
    }
  }
}

async fn services(channel: Channel) {
  let dns = channel.udp_bind((SERVER, 53).into()).await.unwrap();
  let tcp_dns = channel.tcp_listen((SERVER, 53).into()).await.unwrap();
  let tcp = channel.tcp_listen((SERVER, 2222).into()).await.unwrap();
  let udp = channel
    .udp_bind("[fd77::2]:7890".parse().unwrap())
    .await
    .unwrap();
  for _ in 0..2 {
    let (from, packet) = dns.recv_from_bytes().await.unwrap();
    assert_eq!(from.ip(), Ipv4Addr::new(10, 77, 0, 1));
    let request = Message::from_vec(&packet).unwrap();
    let question = &request.queries[0];
    assert_eq!(question.name.to_ascii(), "inside.invalid.");
    let mut answer = Message::response(request.metadata.id, request.metadata.op_code);
    answer.add_query(question.clone());
    if question.query_type == RecordType::A {
      // Require the proxy to retry the exact query over TCP inside the VPN.
      answer.metadata.truncation = true;
      dns.send_to(from, &answer.to_vec().unwrap()).await.unwrap();
      let mut conn = tcp_dns.accept().await.unwrap();
      let mut retry = vec![0; usize::from(conn.read_u16().await.unwrap())];
      conn.read_exact(&mut retry).await.unwrap();
      assert_eq!(retry.as_slice(), packet.as_ref());
      answer.metadata.truncation = false;
      answer.answers.push(Record::from_rdata(
        question.name.clone(),
        30,
        RData::A(A(SERVER)),
      ));
      let reply = answer.to_vec().unwrap();
      conn
        .write_u16(reply.len().try_into().unwrap())
        .await
        .unwrap();
      conn.write_all(&reply).await.unwrap();
      conn.shutdown().await.unwrap();
    } else {
      dns.send_to(from, &answer.to_vec().unwrap()).await.unwrap();
    }
  }
  let mut stream = tcp.accept().await.unwrap();
  let mut request = Vec::new();
  stream.read_to_end(&mut request).await.unwrap();
  assert_eq!(request, vec![42; 100_000]);
  stream.write_all(b"half-close works").await.unwrap();
  stream.shutdown().await.unwrap();
  let (from, data) = udp.recv_from_bytes().await.unwrap();
  assert_eq!(from.ip(), "fd77::1".parse::<IpAddr>().unwrap());
  assert_eq!(data.as_ref(), b"ping");
  // An unrelated VPN port must not be able to send to the association.
  let unrelated = channel
    .udp_bind("[fd77::2]:7891".parse().unwrap())
    .await
    .unwrap();
  unrelated.send_to(from, b"skip").await.unwrap();
  udp.send_to(from, b"pong").await.unwrap();
  let (again, data) = udp.recv_from_bytes().await.unwrap();
  assert_eq!(again, from);
  assert_eq!(data.as_ref(), b"next");
  udp.send_to(from, b"done").await.unwrap();
}

async fn exercise(proxy: SocketAddr) {
  // Destinations outside AllowedIPs and invalid commands fail immediately.
  negotiate(proxy, 1, &[1, 192, 0, 2, 1, 0, 80], 2).await;
  negotiate(proxy, 2, &[1, 10, 77, 0, 2, 0, 80], 7).await;
  negotiate(proxy, 3, &[1, 127, 0, 0, 2, 0, 0], 2).await;
  let (mut stream, local) = negotiate(proxy, 1, b"\x03\x0einside.invalid\x08\xae", 0).await;
  assert_eq!(local.ip(), Ipv4Addr::new(10, 77, 0, 1));
  stream.write_all(&vec![42; 100_000]).await.unwrap();
  stream.shutdown().await.unwrap();
  let mut answer = Vec::new();
  stream.read_to_end(&mut answer).await.unwrap();
  assert_eq!(answer, b"half-close works");

  let (control, relay) = negotiate(proxy, 3, &[1, 0, 0, 0, 0, 0, 0], 0).await;
  assert!(relay.ip().is_loopback());
  let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  let mut packet = vec![0, 0, 1, 4];
  packet.extend("fd77::2".parse::<std::net::Ipv6Addr>().unwrap().octets());
  packet.extend(7890_u16.to_be_bytes());
  packet.extend(b"skip");
  socket.send_to(&packet, relay).await.unwrap();
  packet[2] = 0;
  packet[22..].copy_from_slice(b"ping");
  socket.send_to(&packet, relay).await.unwrap();
  let mut response = [0; 128];
  let (n, source) = socket.recv_from(&mut response).await.unwrap();
  assert_eq!(source, relay);
  packet[22..].copy_from_slice(b"pong");
  assert_eq!(&response[..n], packet);

  // The first valid request pinned the relay to the original UDP port.
  let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  packet[22..].copy_from_slice(b"skip");
  other.send_to(&packet, relay).await.unwrap();
  packet[22..].copy_from_slice(b"next");
  socket.send_to(&packet, relay).await.unwrap();
  let (n, source) = socket.recv_from(&mut response).await.unwrap();
  assert_eq!(source, relay);
  packet[22..].copy_from_slice(b"done");
  assert_eq!(&response[..n], packet);
  drop(control);
  // The TCP connection owns the association and its local port.
  loop {
    if UdpSocket::bind(relay).await.is_ok() {
      break;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
}
