//! A Unix reader parks only after committing every completed read.

use super::lock;
use rustix::event::{PollFd, PollFlags, poll};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(crate) struct UnixWorkers {
  state: Mutex<WorkerState>,
  changed: Condvar,
  wake_reader: UnixStream,
}

#[derive(Default)]
struct WorkerState {
  park_requested: bool,
  reader: ReaderPhase,
  reaping_started: bool,
  stop_requested: bool,
}

#[derive(Default, PartialEq, Eq)]
enum ReaderPhase {
  #[default]
  Running,
  Parked,
  Finished,
}

impl WorkerState {
  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  fn closing(&self) -> bool {
    self.reader == ReaderPhase::Finished || self.reaping_started || self.stop_requested
  }
}

pub(crate) struct UnixReader {
  source: File,
  wake: UnixStream,
  workers: Arc<UnixWorkers>,
}

#[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
pub(crate) struct ParkedWorkers<'a> {
  workers: &'a UnixWorkers,
}

impl UnixWorkers {
  /// The reader owns its copy of the nonblocking source.
  pub(crate) fn new(source: File) -> io::Result<(Arc<Self>, UnixReader)> {
    let (wake_reader, wake) = UnixStream::pair()?;
    wake_reader.set_nonblocking(true)?;
    wake.set_nonblocking(true)?;
    let workers = Arc::new(Self {
      state: Mutex::default(),
      changed: Condvar::new(),
      wake_reader,
    });
    let reader = UnixReader {
      source,
      wake,
      workers: Arc::clone(&workers),
    };
    Ok((workers, reader))
  }

  /// Parks the reader and fences reaping until the guard is dropped. An
  /// attempt that fails or times out also releases the workers.
  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  pub(crate) fn park(&self, timeout: Duration) -> io::Result<ParkedWorkers<'_>> {
    let start = Instant::now();
    {
      let mut state = lock(&self.state);
      if state.closing() {
        return Err(io::Error::new(
          io::ErrorKind::BrokenPipe,
          "reader is closing",
        ));
      }
      if state.park_requested {
        return Err(io::Error::new(
          io::ErrorKind::WouldBlock,
          "reader already has a park request",
        ));
      }
      state.park_requested = true;
    }
    let parked = ParkedWorkers { workers: self };
    self.wake_reader()?;

    let (state, _) = self
      .changed
      .wait_timeout_while(
        lock(&self.state),
        timeout.saturating_sub(start.elapsed()),
        |state| state.reader != ReaderPhase::Parked && !state.closing(),
      )
      .unwrap_or_else(PoisonError::into_inner);
    let closing = state.closing();
    let acknowledged = state.reader == ReaderPhase::Parked;
    drop(state);
    if closing {
      return Err(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "reader is closing",
      ));
    }
    if !acknowledged {
      return Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "reader did not park before the deadline",
      ));
    }
    Ok(parked)
  }

  /// Call after a non-consuming child-exit wait, even if that wait failed,
  /// before reaping or publishing termination. Park and reap admission race
  /// under the same lock, and exactly one can cross the cut first.
  pub(super) fn begin_reap(&self) {
    let mut state = self
      .changed
      .wait_while(lock(&self.state), |state| state.park_requested)
      .unwrap_or_else(PoisonError::into_inner);
    state.reaping_started = true;
  }

  pub(crate) fn stop(&self) -> io::Result<()> {
    let mut state = lock(&self.state);
    if state.reader == ReaderPhase::Finished || state.stop_requested {
      return Ok(());
    }
    state.stop_requested = true;
    drop(state);
    self.changed.notify_all();
    match self.wake_reader() {
      Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
      result => result,
    }
  }

  fn wake_reader(&self) -> io::Result<()> {
    loop {
      match (&self.wake_reader).write(&[0]) {
        Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
        // A wake is already queued in the socket.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(error) => return Err(error),
      }
    }
  }

  fn reader_barrier(&self) -> bool {
    let mut state = lock(&self.state);
    if state.park_requested {
      state.reader = ReaderPhase::Parked;
      self.changed.notify_all();
      state = self
        .changed
        .wait_while(state, |state| state.park_requested && !state.stop_requested)
        .unwrap_or_else(PoisonError::into_inner);
      state.reader = ReaderPhase::Running;
    }
    !state.stop_requested
  }
}

impl Drop for ParkedWorkers<'_> {
  fn drop(&mut self) {
    lock(&self.workers.state).park_requested = false;
    self.workers.changed.notify_all();
  }
}

impl UnixReader {
  pub(crate) fn run(mut self, mut append: impl FnMut(&[u8])) -> io::Result<()> {
    let mut buffer = vec![0; 16 * 1024];
    let mut hung_up = false;
    while self.workers.reader_barrier() {
      match self.source.read(&mut buffer) {
        Ok(0) => return Ok(()),
        Ok(count) => append(&buffer[..count]),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
          if hung_up {
            return Ok(());
          }
          hung_up = self.wait_readable()?;
        }
        // Linux reports EIO after the last slave closes and output drains.
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => {
          return Ok(());
        }
        Err(error) => return Err(error),
      }
    }
    Ok(())
  }

  fn wait_readable(&mut self) -> io::Result<bool> {
    let (wake, pty_events) = {
      let mut items = [
        PollFd::new(&self.wake, PollFlags::IN),
        PollFd::new(&self.source, PollFlags::IN),
      ];
      match poll(&mut items, None) {
        Ok(_) => (!items[0].revents().is_empty(), items[1].revents()),
        Err(rustix::io::Errno::INTR) => return Ok(false),
        Err(error) => return Err(error.into()),
      }
    };
    if wake {
      self.consume_wake()?;
    }
    // The next barrier runs before handling PTY readiness when output and a
    // park wakeup arrive in the same poll.
    Ok(pty_events.intersects(PollFlags::HUP | PollFlags::ERR))
  }

  fn consume_wake(&mut self) -> io::Result<()> {
    let mut buffer = [0; 64];
    loop {
      match self.wake.read(&mut buffer) {
        Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(error) => return Err(error),
      }
    }
  }
}

impl Drop for UnixReader {
  fn drop(&mut self) {
    lock(&self.workers.state).reader = ReaderPhase::Finished;
    self.workers.changed.notify_all();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::os::fd::OwnedFd;
  use std::sync::mpsc::{TryRecvError, channel};
  use std::thread;

  const WAIT: Duration = Duration::from_secs(3);

  fn workers() -> (Arc<UnixWorkers>, UnixReader, UnixStream) {
    let (reader, writer) = UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let (workers, reader) = UnixWorkers::new(File::from(OwnedFd::from(reader))).unwrap();
    (workers, reader, writer)
  }

  #[test]
  fn an_idle_reader_parks_without_consuming_future_output() {
    let (workers, reader, mut writer) = workers();
    let (committed, output) = channel();
    let reader = thread::spawn(move || reader.run(|data| committed.send(data.to_vec()).unwrap()));

    let parked = workers.park(WAIT).unwrap();
    writer.write_all(b"x").unwrap();
    assert_eq!(output.try_recv(), Err(TryRecvError::Empty));
    drop(parked);
    assert_eq!(output.recv_timeout(WAIT).unwrap(), b"x");

    drop(writer);
    reader.join().unwrap().unwrap();
  }

  #[test]
  fn a_pause_waits_for_the_commit_and_precedes_more_pending_pty_data() {
    let (workers, reader, mut writer) = workers();
    let (entered, in_commit) = channel();
    let (complete, commit) = channel();
    let (committed, output) = channel();
    let reader = thread::spawn(move || {
      reader.run(|data| {
        if data == b"a" {
          entered.send(()).unwrap();
          commit.recv_timeout(WAIT).unwrap();
        }
        committed.send(data.to_vec()).unwrap();
      })
    });

    writer.write_all(b"a").unwrap();
    in_commit.recv_timeout(WAIT).unwrap();
    assert!(matches!(
      workers.park(Duration::ZERO),
      Err(error) if error.kind() == io::ErrorKind::TimedOut
    ));
    writer.write_all(b"b").unwrap();

    let (parked, at_cut) = channel();
    let (resume, resume_requested) = channel();
    let worker_control = Arc::clone(&workers);
    let pause = thread::spawn(move || {
      let _guard = worker_control.park(WAIT).unwrap();
      parked.send(()).unwrap();
      resume_requested.recv_timeout(WAIT).unwrap();
    });
    let start = Instant::now();
    while !lock(&workers.state).park_requested {
      assert!(start.elapsed() < WAIT);
      thread::yield_now();
    }
    complete.send(()).unwrap();
    at_cut.recv_timeout(WAIT).unwrap();
    assert_eq!(output.recv_timeout(WAIT).unwrap(), b"a");
    assert_eq!(output.try_recv(), Err(TryRecvError::Empty));
    resume.send(()).unwrap();
    pause.join().unwrap();
    assert_eq!(output.recv_timeout(WAIT).unwrap(), b"b");

    drop(writer);
    reader.join().unwrap().unwrap();
  }

  #[test]
  fn reaping_waits_for_unpark_and_fences_later_parks() {
    let (workers, reader, writer) = workers();
    let reader = thread::spawn(move || reader.run(|_| {}));
    let parked = workers.park(WAIT).unwrap();
    let (ready, started) = channel();
    let (allowed, reaping) = channel();
    let waiter_control = Arc::clone(&workers);
    let waiter = thread::spawn(move || {
      ready.send(()).unwrap();
      waiter_control.begin_reap();
      allowed.send(()).unwrap();
    });
    started.recv_timeout(WAIT).unwrap();
    assert!(reaping.recv_timeout(Duration::from_millis(50)).is_err());
    drop(parked);
    reaping.recv_timeout(WAIT).unwrap();
    waiter.join().unwrap();
    assert!(matches!(
      workers.park(WAIT),
      Err(error) if error.kind() == io::ErrorKind::BrokenPipe
    ));

    drop(writer);
    reader.join().unwrap().unwrap();
  }
}
