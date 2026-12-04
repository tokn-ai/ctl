//! One authenticated peer maps to one daemon participant for the negotiated source.
use crate::{
  desktop::Source,
  peer::{Channels, Peer},
};
use ctream_agent::daemon::SourceControl;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;
use tokio::{
  sync::{mpsc, watch},
  task::JoinSet,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
  request_id: u32,
  request: Value,
}

pub async fn run(
  mut peer: Peer,
  source: Source,
  agent_id: String,
  mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
  let mut closed = peer.closed.clone();
  let result = tokio::select! {
    biased;
    _ = shutdown.wait_for(|stop| *stop) => Ok(()),
    _ = closed.wait_for(|stop| *stop) => Ok(()),
    result = attached(&mut peer, source, &agent_id) => result,
  };
  // Dropping attached() also drops both daemon lanes before shutting down ICE.
  peer.close().await;
  result
}

async fn attached(peer: &mut Peer, source: Source, agent_id: &str) -> io::Result<()> {
  let channels = peer.ready().await?;
  let (mut observer, control) = source.attach(agent_id).await?;
  let events = async {
    while let Some(record) = observer.next_event().await? {
      channels
        .send_event(serde_json::to_string(&record.event)?)
        .await?;
    }
    Err::<(), _>(io::Error::other("desktop observer disconnected"))
  };
  tokio::select! {
    result = events => result,
    result = controls(&source, control, &channels, &mut peer.requests) => result,
    result = source.video(peer.video.clone(), peer.keyframes.clone()) => result,
  }
}

async fn controls(
  source: &Source,
  mut control: Option<SourceControl>,
  channels: &Channels,
  requests: &mut mpsc::Receiver<String>,
) -> io::Result<()> {
  let mut transfers = JoinSet::new();
  let mut last_id = 0;
  loop {
    let wire = tokio::select! {
      biased;
      Some(done) = transfers.join_next(), if !transfers.is_empty() => {
        done.map_err(io::Error::other)??;
        continue;
      }
      wire = requests.recv() => match wire { Some(wire) => wire, None => return Ok(()) },
    };
    let Request {
      request_id,
      request,
    } = serde_json::from_str(&wire)?;
    // Unique increasing IDs prevent replaying an edge within a live connection.
    if request_id <= last_id {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "out-of-order request ID",
      ));
    }
    last_id = request_id;
    if request == json!({"operation":"original_screenshot","protocol":"1.0.8"}) {
      if transfers.is_empty() {
        transfers.spawn(send_original(source.clone(), channels.clone(), request_id));
      } else {
        reply(
          channels,
          request_id,
          json!({"ok":false,"error":"an original screenshot is already in progress"}),
        )
        .await?;
      }
    } else {
      reply(
        channels,
        request_id,
        source.request(&mut control, request).await,
      )
      .await?;
    }
  }
}

async fn reply(channels: &Channels, request_id: u32, mut response: Value) -> io::Result<()> {
  response["request_id"] = json!(request_id);
  let mut wire = serde_json::to_string(&response)?;
  if wire.len() > 65535 {
    wire = json!({"request_id":request_id,"ok":false,"error":"operation result exceeds control channel limit"}).to_string();
  }
  channels.send_control(wire).await
}

async fn send_original(source: Source, channels: Channels, id: u32) -> io::Result<()> {
  let image = match source.original().await {
    Ok(image) => image,
    Err(error) => return reply(&channels, id, json!({"ok":false,"error":error.to_string()})).await,
  };
  // A capture error gets one ordinary failure reply. Once accepted, an incomplete
  // transfer closes the session. There is no second or ambiguous success reply.
  reply(&channels, id, json!({"ok":true,"result":null})).await?;
  channels
    .send_bulk_text(
      json!({
        "request_id":id, "width":image.width, "height":image.height, "byte_length":image.png.len()
      })
      .to_string(),
    )
    .await?;
  for chunk in image.png.chunks(16 * 1024) {
    channels.send_bulk(chunk.to_vec()).await?;
  }
  Ok(())
}
