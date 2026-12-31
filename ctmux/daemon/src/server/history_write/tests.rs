use super::*;
use ctmux_proto::{FrameReader, PROTOCOL_VERSION, read_server_frame, write_frame};
use std::time::Duration;
use tokio::io::{AsyncReadExt, DuplexStream, duplex, split};
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(2);

fn connection(
  superseded: watch::Receiver<u64>,
) -> (
  AttachmentIo<impl AsyncRead + Unpin, impl AsyncWrite + Unpin>,
  DuplexStream,
) {
  // Even the four-byte length prefix cannot fit in the buffer.
  let (server, client) = duplex(2);
  let (reader, writer) = split(server);
  (
    AttachmentIo {
      reader: FrameReader::new(reader),
      writer,
      superseded,
    },
    client,
  )
}

fn history_page() -> ServerMessage {
  ServerMessage::HistoryPage {
    snapshot_id: "snapshot".into(),
    offset: 0,
    data: (0..=255).collect(),
    next_offset: None,
  }
}

fn ack(nonce: u64) -> ServerMessage {
  ServerMessage::HeartbeatAck {
    nonce,
    session_history: None,
  }
}

struct Heartbeats(mpsc::Sender<u64>);

impl AttachmentControl for Heartbeats {
  async fn process_client_message(
    &mut self,
    message: ClientMessage,
  ) -> Result<ControlEffect, ConnectionError> {
    let ClientMessage::Heartbeat { nonce } = message else {
      panic!("expected heartbeat");
    };
    self.0.send(nonce).await.unwrap();
    Ok(ControlEffect::reply(ack(nonce)))
  }
}

#[tokio::test]
async fn partial_prefix_allows_commands_and_preserves_page_and_reply_order() {
  let (_sender, superseded) = watch::channel(0);
  let (mut io, mut client) = connection(superseded);
  let page = history_page();
  let (sender, mut processed) = mpsc::channel(2);
  let mut control = Heartbeats(sender);
  let send = io.write_history_page(
    &page,
    0,
    PROTOCOL_VERSION,
    HistoryCompression::None,
    Instant::now() + LIMIT,
    &mut control,
  );
  let peer = async {
    for nonce in [7, 8] {
      write_frame(&mut client, &ClientMessage::Heartbeat { nonce })
        .await
        .unwrap();
    }
    assert_eq!(processed.recv().await, Some(7));
    assert_eq!(processed.recv().await, Some(8));
    for expected in [page.clone(), ack(7), ack(8)] {
      assert_eq!(
        read_server_frame(&mut client, PROTOCOL_VERSION)
          .await
          .unwrap(),
        Some(expected)
      );
    }
  };
  let (result, received) = tokio::join!(send, timeout(LIMIT, peer));
  received.expect("commands or replies stalled");
  assert!(matches!(result.unwrap(), ControlEffect::Continue));
}

#[tokio::test]
async fn stalled_page_limits_queued_replies_and_expires() {
  let mut requests = Vec::new();
  for nonce in 0..=MAX_DEFERRED_REPLIES as u64 {
    write_frame(&mut requests, &ClientMessage::Heartbeat { nonce })
      .await
      .unwrap();
  }
  let (_sender, superseded) = watch::channel(0);
  let (writer, _client) = duplex(2);
  let mut io = AttachmentIo {
    reader: FrameReader::new(requests.as_slice()),
    writer,
    superseded,
  };
  let (sender, processed) = mpsc::channel(MAX_DEFERRED_REPLIES + 1);
  let mut control = Heartbeats(sender);
  let page = history_page();
  let deadline = Instant::now() + Duration::from_millis(250);
  let result = timeout(
    LIMIT,
    io.write_history_page(
      &page,
      0,
      PROTOCOL_VERSION,
      HistoryCompression::None,
      deadline,
      &mut control,
    ),
  )
  .await
  .expect("stalled page outlived its deadline")
  .unwrap();
  assert!(matches!(
    result,
    ControlEffect::Exit(AttachmentExit::Disconnected)
  ));
  assert!(Instant::now() >= deadline);
  assert_eq!(processed.len(), MAX_DEFERRED_REPLIES);
}

#[tokio::test]
async fn superseding_a_stalled_attachment_cancels_the_page() {
  let (sender, superseded) = watch::channel(0);
  let (mut io, mut client) = connection(superseded);
  let page = history_page();
  let mut control = Heartbeats(mpsc::channel(1).0);
  let send = io.write_history_page(
    &page,
    0,
    PROTOCOL_VERSION,
    HistoryCompression::None,
    Instant::now() + LIMIT,
    &mut control,
  );
  let peer = async {
    client.read_u8().await.unwrap();
    sender.send(1).unwrap();
  };
  let (result, started) = tokio::join!(send, timeout(LIMIT, peer));
  started.expect("page never started");
  assert!(matches!(
    result.unwrap(),
    ControlEffect::Exit(AttachmentExit::Superseded)
  ));
}
