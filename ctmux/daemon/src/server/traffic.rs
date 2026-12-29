//! Aggregate completed data frames without keeping terminal contents or per-client state.

use ctl_core::protocol::ProtocolVersion;
use ctmux_ipc::{FrameCount, FrameStatistics};
use ctmux_proto::{
  ClientFrameType, ClientMessage, CodecError, HistoryCompression, ServerFrameType, ServerMessage,
  write_sized_frame, write_sized_server_frame_with_compression,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;
use tokio::io::AsyncWrite;

tokio::task_local! {
  // A connection is driven by one task, including its handshake and attachment.
  pub(super) static COUNTERS: Arc<Counters>;
}

pub(super) struct Counters {
  started: Instant,
  received: [Counter; ClientFrameType::COUNT],
  sent: [Counter; ServerFrameType::COUNT],
  checkpoints: [AtomicU64; CheckpointReason::ALL.len()],
  repeated_history: Counter,
}

impl Default for Counters {
  fn default() -> Self {
    Self {
      started: Instant::now(),
      received: std::array::from_fn(|_| Counter::default()),
      sent: std::array::from_fn(|_| Counter::default()),
      checkpoints: Default::default(),
      repeated_history: Counter::default(),
    }
  }
}

#[derive(Default)]
struct Counter {
  frames: AtomicU64,
  bytes: AtomicU64,
}

impl Counter {
  fn add(&self, bytes: usize) {
    self.bytes.fetch_add(bytes as u64, Relaxed);
    self.frames.fetch_add(1, Relaxed);
  }

  fn snapshot(&self) -> Option<FrameCount> {
    let frames = self.frames.load(Relaxed);
    let bytes = self.bytes.load(Relaxed);
    (frames != 0 || bytes != 0).then_some(FrameCount { frames, bytes })
  }
}

impl Counters {
  pub(super) fn snapshot(&self) -> FrameStatistics {
    let received = ClientFrameType::ALL
      .iter()
      .filter_map(|&kind| {
        let count = self.received[kind as usize].snapshot()?;
        Some((kind.name().to_owned(), count))
      })
      .collect();
    let sent = ServerFrameType::ALL
      .iter()
      .filter_map(|&kind| {
        let count = self.sent[kind as usize].snapshot()?;
        Some((kind.name().to_owned(), count))
      })
      .collect();
    let checkpoint_reasons = CheckpointReason::ALL
      .into_iter()
      .filter_map(|reason| {
        let count = self.checkpoints[reason as usize].load(Relaxed);
        (count != 0).then(|| (reason.name().to_owned(), count))
      })
      .collect();
    let repeated_history = self.repeated_history.snapshot().unwrap_or_default();
    FrameStatistics {
      uptime_ms: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
      received,
      sent,
      checkpoint_reasons,
      repeated_history_pages: repeated_history.frames,
      repeated_history_payload_bytes: repeated_history.bytes,
    }
  }
}

#[derive(Clone, Copy)]
pub(super) enum CheckpointReason {
  InitialAttach,
  ClientRequest,
  ReplayGap,
  GeometryChange,
}

impl CheckpointReason {
  const ALL: [Self; 4] = [
    Self::InitialAttach,
    Self::ClientRequest,
    Self::ReplayGap,
    Self::GeometryChange,
  ];

  const fn name(self) -> &'static str {
    match self {
      Self::InitialAttach => "initial_attach",
      Self::ClientRequest => "client_request",
      Self::ReplayGap => "replay_gap",
      Self::GeometryChange => "geometry_change",
    }
  }
}

pub(super) fn record_received(message: &ClientMessage, bytes: usize) {
  let _ = COUNTERS.try_with(|counters| counters.received[message.frame_type() as usize].add(bytes));
}

fn record_sent(message: &ServerMessage, bytes: usize) {
  let _ = COUNTERS.try_with(|counters| counters.sent[message.frame_type() as usize].add(bytes));
}

pub(super) fn record_checkpoint(reason: CheckpointReason) {
  let _ = COUNTERS.try_with(|counters| counters.checkpoints[reason as usize].fetch_add(1, Relaxed));
}

pub(super) fn record_history_resend(payload_bytes: usize) {
  let _ = COUNTERS.try_with(|counters| counters.repeated_history.add(payload_bytes));
}

pub(super) async fn write_data_frame<W: AsyncWrite + Unpin>(
  writer: &mut W,
  message: &ServerMessage,
) -> Result<(), CodecError> {
  let bytes = write_sized_frame(writer, message).await?;
  record_sent(message, bytes);
  Ok(())
}

pub(super) async fn write_negotiated_frame<W: AsyncWrite + Unpin>(
  writer: &mut W,
  message: &ServerMessage,
  version: ProtocolVersion,
  compression: HistoryCompression,
) -> Result<(), CodecError> {
  let bytes =
    write_sized_server_frame_with_compression(writer, message, version, compression).await?;
  record_sent(message, bytes);
  Ok(())
}
