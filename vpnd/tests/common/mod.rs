use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::Stdio;

use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::TcpStream,
  process::Child,
};

pub async fn launch(profile: &serde_json::Value, ca: Option<&Path>) -> Child {
  let mut command = ctl_core::process::background_command(env!("CARGO_BIN_EXE_vpnd"));
  if let Some(ca) = ca {
    command.env("SSL_CERT_FILE", ca);
  }
  let mut child = command
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  child
    .stdin
    .take()
    .unwrap()
    .write_all(profile.to_string().as_bytes())
    .await
    .unwrap();
  child
}

pub async fn ready(child: &mut Child) -> SocketAddr {
  let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
  let line = stdout
    .next_line()
    .await
    .unwrap()
    .expect("missing SOCKS address");
  let proxy: SocketAddr = line.strip_prefix("socks5h://").unwrap().parse().unwrap();
  assert!(proxy.ip().is_loopback());
  assert_ne!(proxy.port(), 0);
  proxy
}

pub async fn negotiate(
  proxy: SocketAddr,
  command: u8,
  target: &[u8],
  expected: u8,
) -> (TcpStream, SocketAddr) {
  let mut stream = TcpStream::connect(proxy).await.unwrap();
  stream.write_all(&[5, 2, 2, 0]).await.unwrap();
  assert_eq!(stream.read_u16().await.unwrap(), 0x0500);
  stream.write_all(&[5, command, 0]).await.unwrap();
  stream.write_all(target).await.unwrap();
  let mut header = [0; 4];
  stream.read_exact(&mut header).await.unwrap();
  assert_eq!(header, [5, expected, 0, 1]);
  let ip = Ipv4Addr::from(stream.read_u32().await.unwrap());
  let port = stream.read_u16().await.unwrap();
  (stream, (ip, port).into())
}
