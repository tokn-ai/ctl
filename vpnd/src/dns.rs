//! Resolve SOCKS domain names through the VPN's DNS servers, including
//! truncated responses. Never call the host resolver for a proxy request.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use hickory_proto::{
  op::{Message, MessageType, OpCode, Query, ResponseCode},
  rr::{DNSClass, Name, RData, RecordType},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::network::Packets;

fn request(name: &Name, kind: RecordType) -> Message {
  let mut message = Message::query();
  message.metadata.recursion_desired = true;
  message.add_query(Query::query(name.clone(), kind));
  message
}

#[cfg(feature = "tailscale")]
pub async fn lookup_exit(node: &vpnd_tsnet::Node, host: &str) -> Result<Vec<IpAddr>> {
  let mut name = Name::from_ascii(host)?;
  name.set_fqdn(true);
  let query = async |kind| -> Result<Vec<IpAddr>> {
    let message = request(&name, kind);
    let reply = node.query_dns(&name.to_ascii(), &message.to_vec()?).await?;
    answers(&message, &Message::from_vec(&reply)?)
  };
  let (v4, v6) = tokio::join!(query(RecordType::A), query(RecordType::AAAA));
  let mut addresses = v4.unwrap_or_default();
  addresses.extend(v6.unwrap_or_default());
  ensure!(!addresses.is_empty(), "no usable exit node DNS answers");
  Ok(addresses)
}

pub async fn lookup(network: &Packets, host: &str, servers: &[IpAddr]) -> Result<Vec<IpAddr>> {
  let mut name = Name::from_ascii(host)?;
  name.set_fqdn(true);
  let (mut addresses, v6) = tokio::join!(
    query(network, servers, &name, RecordType::A),
    query(network, servers, &name, RecordType::AAAA),
  );
  addresses.extend(v6);
  ensure!(!addresses.is_empty(), "no usable VPN DNS answers");
  Ok(addresses)
}

async fn query(
  network: &Packets,
  servers: &[IpAddr],
  name: &Name,
  kind: RecordType,
) -> Vec<IpAddr> {
  if !network
    .interface
    .addresses
    .iter()
    .any(|ip| ip.is_ipv4() == (kind == RecordType::A))
  {
    return Vec::new();
  }
  let request = request(name, kind);
  for &ip in servers.iter().take(3) {
    let exchange = exchange(network, SocketAddr::new(ip, 53), &request);
    if let Ok(Ok(answer)) = timeout(Duration::from_secs(2), exchange).await {
      return answer;
    }
  }
  Vec::new()
}

async fn exchange(network: &Packets, server: SocketAddr, request: &Message) -> Result<Vec<IpAddr>> {
  let packet = request.to_vec()?;
  let local = network.source(server.ip())?;
  let socket = network.bind(local).await?;
  socket.io.send_to(server, &packet).await?;
  loop {
    let (source, data) = socket.io.recv_from_bytes().await?;
    if source != server {
      continue;
    }
    let Ok(response) = Message::from_vec(&data) else {
      continue;
    };
    if !matches_query(request, &response) {
      continue;
    }
    if !response.metadata.truncation {
      return answers(request, &response);
    }
    let mut tcp = network.connect(server).await?;
    tcp.io.write_u16(u16::try_from(packet.len())?).await?;
    tcp.io.write_all(&packet).await?;
    let mut data = vec![0; usize::from(tcp.io.read_u16().await?)];
    tcp.io.read_exact(&mut data).await?;
    return answers(request, &Message::from_vec(&data)?);
  }
}

fn matches_query(request: &Message, response: &Message) -> bool {
  response.metadata.id == request.metadata.id
    && response.metadata.message_type == MessageType::Response
    && response.metadata.op_code == OpCode::Query
    && response.queries == request.queries
}

fn answers(request: &Message, response: &Message) -> Result<Vec<IpAddr>> {
  ensure!(
    matches_query(request, response) && !response.metadata.truncation,
    "invalid VPN DNS reply"
  );
  match response.metadata.response_code {
    ResponseCode::NXDomain => return Ok(Vec::new()),
    ResponseCode::NoError => (),
    _ => bail!("VPN DNS server failed"),
  }
  let question = &request.queries[0];
  let mut name = &question.name;
  for _ in 0..8 {
    let mut addresses = Vec::new();
    let mut alias = None;
    for record in &response.answers {
      if record.dns_class != DNSClass::IN || &record.name != name {
        continue;
      }
      match (&record.data, question.query_type) {
        (RData::A(ip), RecordType::A) => addresses.push(IpAddr::V4(ip.0)),
        (RData::AAAA(ip), RecordType::AAAA) => addresses.push(IpAddr::V6(ip.0)),
        (RData::CNAME(cname), _) => alias = Some(&cname.0),
        _ => {}
      }
    }
    if let Some(next) = alias {
      name = next;
    } else {
      return Ok(addresses);
    }
  }
  bail!("VPN DNS alias chain too long")
}

#[cfg(test)]
mod tests {
  use super::*;
  use hickory_proto::rr::{
    Record,
    rdata::{A, CNAME},
  };

  #[test]
  fn accepts_only_matching_answers_and_their_aliases() {
    let name = Name::from_ascii("service.internal.").unwrap();
    let alias = Name::from_ascii("alias.internal.").unwrap();
    let mut request = Message::query();
    request.add_query(Query::query(name.clone(), RecordType::A));
    let mut response = Message::response(request.metadata.id, OpCode::Query);
    response.add_query(request.queries[0].clone());
    response.answers = vec![
      Record::from_rdata(
        Name::from_ascii("other.internal.").unwrap(),
        60,
        RData::A(A::new(10, 1, 0, 3)),
      ),
      Record::from_rdata(name, 60, RData::CNAME(CNAME(alias.clone()))),
      Record::from_rdata(alias, 60, RData::A(A::new(10, 1, 0, 2))),
    ];
    assert_eq!(
      answers(&request, &response).unwrap(),
      ["10.1.0.2".parse::<IpAddr>().unwrap()]
    );
    response.metadata.id ^= 1;
    assert!(answers(&request, &response).is_err());
    response.metadata.id = request.metadata.id;
    response.queries.clear();
    assert!(answers(&request, &response).is_err());
  }
}
