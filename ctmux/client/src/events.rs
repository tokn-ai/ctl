//! Read-only subscriptions over the same local and forwarded transports as ctmux.
use crate::{ClientError, ClientIdentity, handshake};
use ctmux_proto::{
  ClientMessage, EventFrame, EventScope, EventTopic, FrameReader, ServerMessage,
  SubscriptionEvent as Event, supports_event_subscriptions, write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite};

/// A fresh connection always starts with a snapshot. Dropping the stream
/// cancels the subscription without affecting terminal attachments.
pub struct EventStream<S> {
  reader: FrameReader<S>,
  next_seq: u64,
  phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
  Begin,
  Snapshot,
  Live,
  Ended,
}

impl<S: AsyncRead + AsyncWrite + Unpin> EventStream<S> {
  /// Negotiate support before asking the server to stream the selected topics.
  /// The first read reports any error resolving the requested scope.
  ///
  /// # Errors
  /// Returns an error on handshake or write failure, or an older daemon.
  pub async fn subscribe(
    mut stream: S,
    identity: &ClientIdentity,
    scope: EventScope,
    topics: Vec<EventTopic>,
  ) -> Result<Self, ClientError> {
    let version = handshake(&mut stream, identity).await?.protocol_version;
    if !supports_event_subscriptions(version) {
      return Err(ClientError::UnsupportedEvents(version));
    }
    write_frame(
      &mut stream,
      &ClientMessage::SubscribeEvents { scope, topics },
    )
    .await?;
    Ok(Self {
      reader: FrameReader::new(stream),
      next_seq: 1,
      phase: Phase::Begin,
    })
  }

  /// Read one ordered event. This method is cancellation safe. Only an
  /// explicit scope end results in a clean end of stream.
  ///
  /// # Errors
  /// Reports transport failures, server errors, and invalid stream ordering.
  pub async fn next(&mut self) -> Result<Option<EventFrame>, ClientError> {
    if self.phase == Phase::Ended {
      return Ok(None);
    }
    let frame = match self.reader.read_frame::<ServerMessage>().await? {
      Some(ServerMessage::Event { frame }) => frame,
      Some(ServerMessage::Error { code, message }) => {
        return Err(ClientError::Server { code, message });
      }
      Some(other) => {
        return Err(ClientError::UnexpectedResponse {
          expected: "event",
          actual: other.frame_type().name().to_owned(),
        });
      }
      None => return Err(ClientError::UnexpectedEof),
    };
    if frame.seq != self.next_seq {
      return Err(ClientError::InvalidEventStream);
    }
    self.phase = match (self.phase, frame.event.as_ref()) {
      (Phase::Begin, Event::SnapshotBegin) => Phase::Snapshot,
      (Phase::Snapshot, Event::TerminalSnapshot { .. } | Event::ViewChanged { .. }) => {
        Phase::Snapshot
      }
      (Phase::Live, Event::Gap) => Phase::Begin,
      (Phase::Live, Event::ScopeEnded) => Phase::Ended,
      (Phase::Live, Event::SnapshotBegin | Event::SnapshotEnd) => {
        return Err(ClientError::InvalidEventStream);
      }
      (Phase::Live, Event::ProgramStatusChanged { record, .. }) if !record.is_valid() => {
        return Err(ClientError::InvalidEventStream);
      }
      (Phase::Snapshot, Event::SnapshotEnd) | (Phase::Live, _) => Phase::Live,
      _ => return Err(ClientError::InvalidEventStream),
    };
    self.next_seq = self.next_seq.wrapping_add(1);
    Ok(Some(frame))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::Arc;

  #[tokio::test]
  async fn rejects_bad_sequence_and_snapshot_order_without_silently_losing_events() {
    for (seq, event) in [
      (2, Event::SnapshotBegin),
      (1, Event::SnapshotEnd),
      (1, Event::ScopeEnded),
    ] {
      let (reader, mut writer) = tokio::io::duplex(4096);
      let mut stream = EventStream {
        reader: FrameReader::new(reader),
        next_seq: 1,
        phase: Phase::Begin,
      };
      write_frame(
        &mut writer,
        &ServerMessage::Event {
          frame: EventFrame {
            seq,
            event: Arc::new(event),
          },
        },
      )
      .await
      .unwrap();
      assert!(matches!(
        stream.next().await,
        Err(ClientError::InvalidEventStream)
      ));
    }
  }

  #[tokio::test]
  async fn distinguishes_recovery_and_scope_end_from_transport_loss() {
    let (reader, mut writer) = tokio::io::duplex(4096);
    let mut stream = EventStream {
      reader: FrameReader::new(reader),
      next_seq: 1,
      phase: Phase::Begin,
    };
    for (seq, event) in (1..).zip([
      Event::SnapshotBegin,
      Event::SnapshotEnd,
      Event::Gap,
      Event::SnapshotBegin,
      Event::SnapshotEnd,
      Event::ScopeEnded,
    ]) {
      let frame = EventFrame {
        seq,
        event: Arc::new(event),
      };
      write_frame(
        &mut writer,
        &ServerMessage::Event {
          frame: frame.clone(),
        },
      )
      .await
      .unwrap();
      assert_eq!(stream.next().await.unwrap(), Some(frame));
    }
    drop(writer);
    assert!(stream.next().await.unwrap().is_none());
    stream.phase = Phase::Live;
    assert!(matches!(
      stream.next().await,
      Err(ClientError::UnexpectedEof)
    ));
  }
}
