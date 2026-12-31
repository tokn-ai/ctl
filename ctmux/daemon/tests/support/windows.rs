//! Read terminal messages, fetching the pinned history pages so a session
//! can drain its final output before sending the exit status.
use ctmux_ipc::Stream;
use ctmux_proto::{
  ClientMessage, PROTOCOL_VERSION, ServerMessage, history_page_bytes, read_server_frame,
  write_frame,
};
use std::time::Duration;
use tokio::time::timeout;

pub(crate) async fn message(stream: &mut Stream) -> ServerMessage {
  loop {
    let message = timeout(
      Duration::from_secs(15),
      read_server_frame(stream, PROTOCOL_VERSION),
    )
    .await
    .expect("protocol timed out")
    .unwrap()
    .expect("unexpected EOF");
    assert!(
      !matches!(message, ServerMessage::Error { .. }),
      "{message:?}"
    );
    match &message {
      ServerMessage::Attached {
        history_manifest: Some(manifest),
        ..
      }
      | ServerMessage::Checkpoint {
        history_manifest: Some(manifest),
        ..
      } if manifest.total_bytes > 0 => {
        write_frame(
          stream,
          &ClientMessage::HistoryRequest {
            snapshot_id: manifest.snapshot_id.clone(),
            offset: 0,
            max_bytes: history_page_bytes(PROTOCOL_VERSION) as u64,
          },
        )
        .await
        .unwrap();
      }
      ServerMessage::HistoryPage {
        snapshot_id,
        next_offset,
        ..
      } => {
        if let Some(offset) = next_offset {
          write_frame(
            stream,
            &ClientMessage::HistoryRequest {
              snapshot_id: snapshot_id.clone(),
              offset: *offset,
              max_bytes: history_page_bytes(PROTOCOL_VERSION) as u64,
            },
          )
          .await
          .unwrap();
        }
        continue;
      }
      _ => {}
    }
    return message;
  }
}
