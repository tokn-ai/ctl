//! RFC 1928, no-auth on loopback. Both commands use the same VPN-only
//! destination checks and name resolution.

mod udp;

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use ts_netstack_smoltcp::netsock;

use crate::network::{Network, Socket};

const MAX_CLIENTS: usize = 256;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const EMPTY: SocketAddr = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0);

const SUCCESS: u8 = 0;
const FAILURE: u8 = 1;
const DENIED: u8 = 2;
const UNREACHABLE: u8 = 4;
const REFUSED: u8 = 5;
const UNSUPPORTED_COMMAND: u8 = 7;
const UNSUPPORTED_ADDRESS: u8 = 8;

pub async fn serve(listener: TcpListener, network: Network) -> Result<()> {
  let mut clients = JoinSet::new();
  loop {
    tokio::select! {
      Some(_) = clients.join_next(), if !clients.is_empty() => {},
      result = listener.accept(), if clients.len() < MAX_CLIENTS => {
        let (stream, peer) = result?;
        if peer.ip().is_loopback() {
          clients.spawn(handle(stream, network.clone()));
        }
      }
    }
  }
}

async fn handle(mut stream: TcpStream, network: Network) -> Result<()> {
  let Some((command, target)) = timeout(HANDSHAKE_TIMEOUT, handshake(&mut stream)).await?? else {
    return Ok(());
  };
  match command {
    1 if target.port != 0 => {
      let result = timeout(CONNECT_TIMEOUT, connect(&network, &target))
        .await
        .unwrap_or(Err(UNREACHABLE));
      match result {
        Ok(mut remote) => {
          reply(&mut stream, SUCCESS, remote.io.local_addr()).await?;
          copy_bidirectional(&mut stream, &mut remote.io).await?;
        }
        Err(code) => reply(&mut stream, code, EMPTY).await?,
      }
    }
    1 => reply(&mut stream, DENIED, EMPTY).await?,
    3 => udp::associate(stream, network, target).await?,
    _ => reply(&mut stream, UNSUPPORTED_COMMAND, EMPTY).await?,
  }
  Ok(())
}

async fn connect(network: &Network, target: &Target) -> Result<Socket<netsock::TcpStream>, u8> {
  let addresses = target.resolve(network).await.map_err(|_| UNREACHABLE)?;
  let mut error = DENIED;
  for ip in addresses.into_iter().take(8) {
    if network.source(ip).await.is_err() {
      continue;
    }
    let attempt = network.connect(SocketAddr::new(ip, target.port));
    match timeout(Duration::from_secs(8), attempt).await {
      Ok(Ok(socket)) => return Ok(socket),
      Ok(Err(_)) => error = REFUSED,
      Err(_) => error = UNREACHABLE,
    }
  }
  Err(error)
}

async fn handshake(stream: &mut TcpStream) -> Result<Option<(u8, Target)>> {
  ensure!(stream.read_u8().await? == 5, "invalid SOCKS version");
  let mut methods = vec![0; usize::from(stream.read_u8().await?)];
  stream.read_exact(&mut methods).await?;
  if !methods.contains(&0) {
    stream.write_all(&[5, 255]).await?;
    return Ok(None);
  }
  stream.write_all(&[5, 0]).await?;
  let mut header = [0; 3];
  stream.read_exact(&mut header).await?;
  if header[0] != 5 || header[2] != 0 {
    reply(stream, FAILURE, EMPTY).await?;
    return Ok(None);
  }
  let Ok(target) = Target::read(stream).await else {
    reply(stream, UNSUPPORTED_ADDRESS, EMPTY).await?;
    return Ok(None);
  };
  Ok(Some((header[1], target)))
}

enum Host {
  Ip(IpAddr),
  Name(String),
}

struct Target {
  host: Host,
  port: u16,
}

impl Target {
  async fn read(reader: &mut (impl AsyncRead + Unpin)) -> Result<Self> {
    let host = match reader.read_u8().await? {
      1 => Host::Ip(IpAddr::V4(reader.read_u32().await?.into())),
      4 => Host::Ip(IpAddr::V6(reader.read_u128().await?.into())),
      3 => {
        let mut bytes = vec![0; usize::from(reader.read_u8().await?)];
        reader.read_exact(&mut bytes).await?;
        ensure!(
          !bytes.is_empty() && bytes.iter().all(u8::is_ascii_graphic),
          "invalid SOCKS hostname"
        );
        Host::Name(String::from_utf8(bytes)?)
      }
      _ => anyhow::bail!("unsupported SOCKS address"),
    };
    Ok(Self {
      host,
      port: reader.read_u16().await?,
    })
  }

  async fn resolve(&self, network: &Network) -> Result<Vec<IpAddr>> {
    match &self.host {
      Host::Ip(ip) => Ok(vec![*ip]),
      Host::Name(host) => network.lookup(host).await,
    }
  }
}

fn append_address(data: &mut Vec<u8>, address: SocketAddr) {
  match address.ip() {
    IpAddr::V4(ip) => {
      data.push(1);
      data.extend(ip.octets());
    }
    IpAddr::V6(ip) => {
      data.push(4);
      data.extend(ip.octets());
    }
  }
  data.extend(address.port().to_be_bytes());
}

async fn reply(client: &mut TcpStream, code: u8, address: SocketAddr) -> Result<()> {
  let mut data = vec![5, code, 0];
  append_address(&mut data, address);
  client.write_all(&data).await?;
  Ok(())
}
