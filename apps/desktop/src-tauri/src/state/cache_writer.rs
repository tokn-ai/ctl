//! Ordered disk persistence that does not hold up terminal presentation.
use crate::error::{CommandErrorDto, CommandResult};
use ctmux_client::{
  AttachmentControl, AttachmentEvent,
  cache::{CacheIdentity, CacheStore, CacheWriteScope},
};
use std::{
  future::Future,
  ops::Range,
  pin::Pin,
  sync::{Arc, Mutex, PoisonError},
  time::Duration,
};
use tokio::{
  sync::{OwnedSemaphorePermit, Semaphore, mpsc},
  time::{Instant, timeout_at},
};

const MAX_QUEUED_BYTES: u32 = 32 * 1024 * 1024;
const MAX_BATCH_EVENTS: usize = 64;
const MAX_BATCH_BYTES: usize = 256 * 1024;
const MAX_BATCH_DELAY: Duration = Duration::from_millis(100);
type WriteFuture = Pin<Box<dyn Future<Output = CommandResult<()>> + Send>>;
type Persist = Arc<dyn Fn(Vec<AttachmentEvent>) -> WriteFuture + Send + Sync>;
type MarkGap = Arc<dyn Fn() -> WriteFuture + Send + Sync>;
type Request = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug)]
enum RecoveryCause {
  QueueFull,
  WriteFailed,
}

#[derive(Default)]
struct Recovery {
  epoch: u64,
  waiting: bool,
  requested: bool,
  queue_overflows: u64,
  write_failures: u64,
}

impl Recovery {
  fn invalidate(&mut self, cause: RecoveryCause) {
    let count = match cause {
      RecoveryCause::QueueFull => &mut self.queue_overflows,
      RecoveryCause::WriteFailed => &mut self.write_failures,
    };
    *count += 1;
    if cfg!(debug_assertions) && count.is_power_of_two() {
      eprintln!("ctmux: desktop cache recovery {cause:?} (count {count})");
    }
    if !self.waiting {
      self.epoch += 1;
    }
    self.waiting = true;
  }

  fn request(&mut self, request: &Request) {
    if self.waiting && !self.requested {
      self.requested = true;
      request();
    }
  }
}

struct PendingWrite {
  event: AttachmentEvent,
  epoch: u64,
  permit: OwnedSemaphorePermit,
  queued_at: Instant,
}

struct WriteBatch {
  events: Vec<AttachmentEvent>,
  epoch: u64,
  permit: OwnedSemaphorePermit,
}

fn output_range(event: &AttachmentEvent) -> Option<Range<u64>> {
  let AttachmentEvent::Output {
    sequence_start,
    sequence_end,
    data,
  } = event
  else {
    return None;
  };
  (!data.is_empty() && sequence_end.checked_sub(*sequence_start) == Some(data.len() as u64))
    .then_some(*sequence_start..*sequence_end)
}

/// Keep individual frames intact for the cache's parser, replay and clear handling.
/// Only adjacent raw output can share a commit. Screen deltas cover a different
/// number of source bytes and remain standalone FIFO barriers.
async fn next_batch(
  receiver: &mut mpsc::Receiver<PendingWrite>,
  deferred: &mut Option<PendingWrite>,
) -> Option<WriteBatch> {
  let first = match deferred.take() {
    Some(write) => write,
    None => receiver.recv().await?,
  };
  // A busy stream must not keep extending the oldest frame's deadline.
  let deadline = first.queued_at + MAX_BATCH_DELAY;
  let mut batch = WriteBatch {
    epoch: first.epoch,
    permit: first.permit,
    events: vec![first.event],
  };
  while batch.events.len() < MAX_BATCH_EVENTS && batch.permit.num_permits() < MAX_BATCH_BYTES {
    let Some(previous) = batch.events.last().and_then(output_range) else {
      break;
    };
    let Ok(Some(next)) = timeout_at(deadline, receiver.recv()).await else {
      break;
    };
    if next.epoch != batch.epoch
      || next.permit.num_permits() + batch.permit.num_permits() > MAX_BATCH_BYTES
      || output_range(&next.event).is_none_or(|range| range.start != previous.end)
    {
      *deferred = Some(next);
      break;
    }
    batch.permit.merge(next.permit);
    batch.events.push(next.event);
  }
  Some(batch)
}

pub(super) struct CacheWriter {
  sender: mpsc::Sender<PendingWrite>,
  capacity: Arc<Semaphore>,
  recovery: Arc<Mutex<Recovery>>,
  request: Request,
  task: tokio::task::JoinHandle<CommandResult<()>>,
}

impl CacheWriter {
  pub(super) fn new(
    identity: CacheIdentity,
    control: AttachmentControl,
    rewind_from: Option<u64>,
  ) -> Self {
    let persisted_identity = identity.clone();
    let scope = Arc::new(Mutex::new(CacheWriteScope::new(rewind_from)));
    let persisted_scope = Arc::clone(&scope);
    let persist: Persist = Arc::new(move |events| {
      let identity = persisted_identity.clone();
      let scope = Arc::clone(&persisted_scope);
      Box::pin(crate::commands::cache::persist_events(
        identity, events, scope,
      ))
    });
    let gap: MarkGap = Arc::new(move || {
      let identity = identity.clone();
      let scope = Arc::clone(&scope);
      Box::pin(async move {
        tokio::task::spawn_blocking(move || {
          let mut scope = scope.lock().unwrap_or_else(PoisonError::into_inner);
          CacheStore::for_client("desktop")?.mark_attachment_history_gap(&identity, &mut scope)
        })
        .await
        .map_err(CommandErrorDto::backend)?
        .map_err(CommandErrorDto::backend)
      })
    });
    let request: Request = Arc::new(move || {
      let control = control.clone();
      tokio::spawn(async move {
        let _ignored = control.request_checkpoint().await;
      });
    });
    Self::start(persist, gap, request, 128, MAX_QUEUED_BYTES)
  }

  fn start(persist: Persist, gap: MarkGap, request: Request, slots: usize, bytes: u32) -> Self {
    let (sender, receiver) = mpsc::channel(slots);
    let capacity = Arc::new(Semaphore::new(bytes as usize));
    let recovery = Arc::new(Mutex::new(Recovery::default()));
    let task = tokio::spawn(run_writer(
      receiver,
      Arc::clone(&recovery),
      Arc::clone(&request),
      persist,
      gap,
    ));
    Self {
      sender,
      capacity,
      recovery,
      request,
      task,
    }
  }

  pub(super) fn enqueue(&self, event: &AttachmentEvent) {
    if !matches!(
      event,
      AttachmentEvent::Checkpoint { .. }
        | AttachmentEvent::Output { .. }
        | AttachmentEvent::ScreenDelta { .. }
        | AttachmentEvent::PtyGeometryChanged { .. }
        | AttachmentEvent::HistorySynced { .. }
    ) {
      return;
    }
    let checkpoint = matches!(event, AttachmentEvent::Checkpoint { .. });
    let mut recovery = self.recovery.lock().expect("cache recovery mutex poisoned");
    if recovery.waiting && !checkpoint {
      return;
    }
    let bytes = u32::try_from(event_bytes(event)).unwrap_or(u32::MAX).max(1);
    let sent = Arc::clone(&self.capacity)
      .try_acquire_many_owned(bytes)
      .is_ok_and(|permit| {
        self
          .sender
          .try_send(PendingWrite {
            event: event.clone(),
            epoch: recovery.epoch,
            permit,
            queued_at: Instant::now(),
          })
          .is_ok()
      });
    if sent {
      if checkpoint {
        recovery.waiting = false;
        recovery.requested = false;
      }
    } else {
      let already_waiting = recovery.waiting;
      recovery.invalidate(RecoveryCause::QueueFull);
      if checkpoint && already_waiting {
        // Its response could not fit. Retry after the worker releases space,
        // rather than requesting checkpoints in a loop while disk is slow.
        recovery.requested = false;
      } else {
        recovery.request(&self.request);
      }
    }
  }

  pub(super) async fn finish(self) -> CommandResult<()> {
    drop(self.sender);
    self.task.await.map_err(CommandErrorDto::backend)?
  }
}

async fn run_writer(
  mut receiver: mpsc::Receiver<PendingWrite>,
  recovery: Arc<Mutex<Recovery>>,
  request: Request,
  persist: Persist,
  gap: MarkGap,
) -> CommandResult<()> {
  let mut written_epoch = Some(0);
  let mut marked_epoch = None;
  let mut last_error = None;
  let mut deferred = None;
  while let Some(batch) = next_batch(&mut receiver, &mut deferred).await {
    // The queue can overflow while a batch is being collected.
    let current_epoch = recovery
      .lock()
      .expect("cache recovery mutex poisoned")
      .epoch;
    if batch.epoch == current_epoch {
      let checkpoint = matches!(
        batch.events.as_slice(),
        [AttachmentEvent::Checkpoint { .. }]
      );
      match persist(batch.events).await {
        Ok(()) if checkpoint => {
          written_epoch = Some(batch.epoch);
          last_error = None;
        }
        Ok(()) => {}
        Err(error) => {
          last_error = Some(error);
          recovery
            .lock()
            .expect("cache recovery mutex poisoned")
            .invalidate(RecoveryCause::WriteFailed);
        }
      }
    }
    // Permits cover in-flight storage as well as queued attempts.
    drop(batch.permit);
    let epoch = {
      let mut state = recovery.lock().expect("cache recovery mutex poisoned");
      state.request(&request);
      state.epoch
    };
    if written_epoch != Some(epoch) && marked_epoch != Some(epoch) {
      if let Err(error) = gap().await {
        last_error = Some(error);
      }
      marked_epoch = Some(epoch);
    }
  }
  let epoch = recovery
    .lock()
    .expect("cache recovery mutex poisoned")
    .epoch;
  if written_epoch != Some(epoch)
    && marked_epoch != Some(epoch)
    && let Err(error) = gap().await
  {
    last_error = Some(error);
  }
  last_error.map_or(Ok(()), Err)
}

fn event_bytes(event: &AttachmentEvent) -> usize {
  match event {
    AttachmentEvent::Output { data, .. } | AttachmentEvent::ScreenDelta { data, .. } => data.len(),
    AttachmentEvent::Checkpoint {
      checkpoint,
      history,
      ..
    } => checkpoint
      .payload
      .len()
      .saturating_add(checkpoint.input_prefix.len())
      .saturating_add(history.lines.iter().map(String::len).sum::<usize>()),
    AttachmentEvent::HistorySynced {
      checkpoint,
      history,
      rows,
      ..
    } => checkpoint
      .payload
      .len()
      .saturating_add(checkpoint.input_prefix.len())
      .saturating_add(history.lines.iter().map(String::len).sum::<usize>())
      .saturating_add(
        rows
          .iter()
          .fold(std::mem::size_of_val(rows.as_slice()), |bytes, row| {
            // enqueue clones these vectors at their length, not source capacity.
            // Dense styles can occupy far more memory than their literal text.
            bytes
              .saturating_add(row.text.len())
              .saturating_add(std::mem::size_of_val(row.styles.as_slice()))
          }),
      ),
    _ => 1,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use tokio::sync::Notify;

  fn output(sequence: u64) -> AttachmentEvent {
    AttachmentEvent::Output {
      sequence_start: sequence,
      sequence_end: sequence + 1,
      data: vec![b'x'],
    }
  }

  fn checkpoint(sequence: u64) -> AttachmentEvent {
    AttachmentEvent::Checkpoint {
      checkpoint: ctmux_proto::TerminalCheckpoint {
        format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence,
        terminal_size: ctmux_proto::TerminalSize::default(),
        payload: vec![],
        input_prefix: vec![],
      },
      history: ctmux_proto::TerminalHistorySnapshot {
        format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
        sequence,
        generation: 0,
        revision: 0,
        retained_bytes: 0,
        lines: vec![],
        truncated: false,
      },
      history_manifest: None,
      history_gap: false,
    }
  }

  fn recording_writer(bytes: u32) -> (CacheWriter, mpsc::UnboundedReceiver<Vec<AttachmentEvent>>) {
    let (sent, saved) = mpsc::unbounded_channel();
    let writer = CacheWriter::start(
      Arc::new(move |events| {
        sent.send(events).unwrap();
        Box::pin(async { Ok(()) })
      }),
      Arc::new(|| Box::pin(async { Ok(()) })),
      Arc::new(|| {}),
      128,
      bytes,
    );
    (writer, saved)
  }

  #[tokio::test(start_paused = true)]
  async fn steady_output_flushes_at_the_first_frames_deadline() {
    let (writer, mut saved) = recording_writer(MAX_QUEUED_BYTES);
    let deadline = Instant::now() + MAX_BATCH_DELAY;
    for sequence in 0..4 {
      writer.enqueue(&output(sequence));
      tokio::task::yield_now().await;
      assert!(saved.try_recv().is_err());
      tokio::time::advance(MAX_BATCH_DELAY / 4).await;
    }
    let batch = timeout_at(deadline + Duration::from_millis(5), saved.recv())
      .await
      .expect("continuous arrivals must not postpone persistence")
      .unwrap();
    assert_eq!(batch, (0..4).map(output).collect::<Vec<_>>());
    writer.finish().await.unwrap();
  }

  #[tokio::test(start_paused = true)]
  async fn bursts_preserve_frames_and_flush_at_every_barrier_and_on_finish() {
    let (writer, mut saved) = recording_writer(MAX_QUEUED_BYTES);
    let AttachmentEvent::Checkpoint {
      checkpoint: screen,
      history,
      ..
    } = checkpoint(2)
    else {
      unreachable!()
    };
    let expected = [
      vec![output(0), output(1)],
      vec![checkpoint(2)],
      vec![output(2), output(3)],
      vec![AttachmentEvent::HistorySynced {
        snapshot_id: "snapshot".into(),
        checkpoint: screen,
        history,
        rows: vec![],
        scrollback_limit: 4,
        history_gap: false,
      }],
      vec![output(4)],
      vec![AttachmentEvent::PtyGeometryChanged {
        terminal_size: ctmux_proto::TerminalSize::default(),
        observed_sequence: 5,
      }],
      vec![output(5), output(6)],
      vec![output(6)], // Overlap.
      vec![output(9)], // Gap.
      vec![AttachmentEvent::Output {
        sequence_start: 10,
        sequence_end: 12,
        data: vec![b'x'],
      }],
      vec![output(12), output(13)],
      vec![AttachmentEvent::ScreenDelta {
        sequence_start: 14,
        sequence_end: 512,
        data: b"\r42".to_vec(),
      }],
      vec![output(512), output(513)],
    ];
    let start = Instant::now();
    for event in expected.iter().flatten() {
      writer.enqueue(event);
    }
    writer.finish().await.unwrap();
    assert_eq!(Instant::now(), start);
    for batch in expected {
      assert_eq!(saved.try_recv().unwrap(), batch);
    }
    assert!(saved.try_recv().is_err());
  }

  #[tokio::test]
  async fn screen_delta_queue_capacity_counts_the_payload() {
    let delta = AttachmentEvent::ScreenDelta {
      sequence_start: 0,
      sequence_end: 510,
      data: b"\r42".to_vec(),
    };
    let (writer, mut saved) = recording_writer(3);
    writer.enqueue(&delta);
    assert_eq!(writer.capacity.available_permits(), 0);
    writer.finish().await.unwrap();
    assert_eq!(saved.try_recv().unwrap(), [delta]);
  }

  #[tokio::test]
  async fn output_batches_are_bounded_by_event_count_and_bytes() {
    let (writer, mut saved) = recording_writer(MAX_QUEUED_BYTES);
    for sequence in 0..=MAX_BATCH_EVENTS as u64 {
      writer.enqueue(&output(sequence));
    }
    let start = MAX_BATCH_EVENTS as u64 + 1;
    let large = AttachmentEvent::Output {
      sequence_start: start,
      sequence_end: start + MAX_BATCH_BYTES as u64,
      data: vec![b'x'; MAX_BATCH_BYTES],
    };
    writer.enqueue(&large);
    writer.finish().await.unwrap();
    assert_eq!(saved.try_recv().unwrap().len(), MAX_BATCH_EVENTS);
    assert_eq!(saved.try_recv().unwrap(), [output(start - 1)]);
    assert_eq!(saved.try_recv().unwrap(), [large]);
  }

  #[tokio::test(start_paused = true)]
  async fn overflow_during_collection_invalidates_the_whole_batch_and_keeps_the_new_checkpoint() {
    let (writer, mut saved) = recording_writer(3);
    let capacity = writer.capacity.clone();
    writer.enqueue(&output(0));
    writer.enqueue(&output(1));
    tokio::task::yield_now().await;
    assert_eq!(capacity.available_permits(), 1);
    writer.enqueue(&AttachmentEvent::Output {
      sequence_start: 2,
      sequence_end: 4,
      data: vec![b'x'; 2],
    });
    assert_eq!(writer.recovery.lock().unwrap().queue_overflows, 1);
    writer.enqueue(&checkpoint(4));
    writer.finish().await.unwrap();
    assert_eq!(saved.try_recv().unwrap(), [checkpoint(4)]);
    assert!(saved.try_recv().is_err());
    assert_eq!(capacity.available_permits(), 3);
  }

  #[tokio::test]
  async fn failed_batch_requests_recovery_once_and_reports_the_write_error_on_shutdown() {
    let requests = Arc::new(AtomicUsize::new(0));
    let requested = requests.clone();
    let writer = CacheWriter::start(
      Arc::new(|events| {
        assert_eq!(events.len(), 2);
        Box::pin(async { Err(CommandErrorDto::backend("write failed")) })
      }),
      Arc::new(|| Box::pin(async { Ok(()) })),
      Arc::new(move || {
        requested.fetch_add(1, Ordering::SeqCst);
      }),
      2,
      2,
    );
    let recovery = writer.recovery.clone();
    writer.enqueue(&output(0));
    writer.enqueue(&output(1));
    assert_eq!(writer.finish().await.unwrap_err().message, "write failed");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let recovery = recovery.lock().unwrap();
    assert_eq!(recovery.write_failures, 1);
    assert_eq!(recovery.queue_overflows, 0);
  }

  #[tokio::test]
  async fn slow_disk_invalidates_queued_output_and_retries_a_dropped_recovery_checkpoint() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let saved = Arc::new(Mutex::new(Vec::new()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(AtomicUsize::new(0));
    let gaps = Arc::new(AtomicUsize::new(0));
    let persist: Persist = Arc::new({
      let (entered, release, saved, attempts) = (
        entered.clone(),
        release.clone(),
        saved.clone(),
        attempts.clone(),
      );
      move |events| {
        let (entered, release, saved, attempts) = (
          entered.clone(),
          release.clone(),
          saved.clone(),
          attempts.clone(),
        );
        Box::pin(async move {
          if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            entered.notify_one();
            release.notified().await;
          }
          saved.lock().unwrap().extend(events);
          Ok(())
        })
      }
    });
    let gap: MarkGap = Arc::new({
      let gaps = gaps.clone();
      move || {
        gaps.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
      }
    });
    let request: Request = Arc::new({
      let requests = requests.clone();
      move || {
        requests.fetch_add(1, Ordering::SeqCst);
      }
    });
    let writer = CacheWriter::start(persist, gap, request, 1, 8);
    writer.enqueue(&checkpoint(0));
    entered.notified().await;
    writer.enqueue(&output(0));
    writer.enqueue(&output(1)); // Overflow: output(0) belongs to an obsolete epoch.
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    writer.enqueue(&checkpoint(2)); // The recovery response also cannot fit yet.
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
      while requests.load(Ordering::SeqCst) < 2 {
        tokio::task::yield_now().await;
      }
    })
    .await
    .unwrap();
    while writer.sender.capacity() == 0 {
      tokio::task::yield_now().await;
    }
    writer.enqueue(&checkpoint(2));
    writer.finish().await.unwrap();
    let saved = saved.lock().unwrap();
    assert_eq!(saved.len(), 2);
    assert!(
      matches!(saved[1], AttachmentEvent::Checkpoint { ref checkpoint, .. } if checkpoint.sequence == 2)
    );
    assert!(gaps.load(Ordering::SeqCst) > 0);
  }

  #[tokio::test]
  async fn unfinished_overflow_marks_the_archive_incomplete_at_shutdown() {
    let gaps = Arc::new(AtomicUsize::new(0));
    let gap: MarkGap = Arc::new({
      let gaps = gaps.clone();
      move || {
        gaps.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
      }
    });
    let writer = CacheWriter::start(
      Arc::new(|_| Box::pin(async { Ok(()) })),
      gap,
      Arc::new(|| {}),
      1,
      1,
    );
    writer.enqueue(&AttachmentEvent::Output {
      sequence_start: 0,
      sequence_end: 2,
      data: vec![b'x'; 2],
    });
    writer.finish().await.unwrap();
    assert_eq!(gaps.load(Ordering::SeqCst), 1);
  }

  #[tokio::test]
  async fn styled_history_is_charged_for_cloned_spans_before_enqueue() {
    use ctmux_proto::{TerminalColor, TerminalHistoryRow, TerminalHistoryStyleSpan, TerminalStyle};
    for styled in [false, true] {
      let AttachmentEvent::Checkpoint {
        checkpoint,
        history,
        ..
      } = checkpoint(0)
      else {
        unreachable!()
      };
      let event = AttachmentEvent::HistorySynced {
        snapshot_id: "styles".into(),
        checkpoint,
        history,
        rows: vec![TerminalHistoryRow {
          text: "x".repeat(64),
          wrapped: false,
          styles: if styled {
            (0..64)
              .map(|start| TerminalHistoryStyleSpan {
                start,
                length: 1,
                style: TerminalStyle {
                  foreground: Some(TerminalColor::Indexed { index: 1 }),
                  ..TerminalStyle::default()
                },
              })
              .collect()
          } else {
            // Unused source capacity is not copied and must not reject a
            // small plain snapshot which fits in the writer's byte budget.
            Vec::with_capacity(4_096)
          },
        }],
        scrollback_limit: 1,
        history_gap: false,
      };
      let saved = Arc::new(AtomicUsize::new(0));
      let gaps = Arc::new(AtomicUsize::new(0));
      let requests = Arc::new(AtomicUsize::new(0));
      let persist: Persist = Arc::new({
        let saved = saved.clone();
        move |_| {
          saved.fetch_add(1, Ordering::SeqCst);
          Box::pin(async { Ok(()) })
        }
      });
      let gap: MarkGap = Arc::new({
        let gaps = gaps.clone();
        move || {
          gaps.fetch_add(1, Ordering::SeqCst);
          Box::pin(async { Ok(()) })
        }
      });
      let request: Request = Arc::new({
        let requests = requests.clone();
        move || {
          requests.fetch_add(1, Ordering::SeqCst);
        }
      });
      let writer = CacheWriter::start(persist, gap, request, 1, 512);
      writer.enqueue(&event);
      writer.finish().await.unwrap();
      assert_eq!(saved.load(Ordering::SeqCst), usize::from(!styled));
      assert_eq!(requests.load(Ordering::SeqCst), usize::from(styled));
      assert_eq!(gaps.load(Ordering::SeqCst), usize::from(styled));
    }
  }
}
