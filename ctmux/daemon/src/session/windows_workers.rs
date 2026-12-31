//! Windows terminal readers use blocking, direct pipe reads. Interrupt a
//! pending read only while parking. Always commit a successful read before
//! acknowledging the park, even when cancellation raced its completion.
use super::{SessionManagerError, SessionManagerInner, Terminal, finish_terminal, lock};
use std::{
  io::{self, Read},
  os::windows::io::{AsHandle as _, OwnedHandle},
  sync::{Arc, Condvar, Mutex, PoisonError},
  time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct WindowsWorkers {
  state: Mutex<State>,
  changed: Condvar,
}

#[derive(Default)]
struct State {
  reader: Option<OwnedHandle>,
  phase: Phase,
  paused: bool,
  reaping: bool,
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
  #[default]
  Starting,
  Reading,
  Publishing,
  Parked,
  Finished,
}

pub(super) struct Parked<'a>(&'a WindowsWorkers);

impl Drop for Parked<'_> {
  fn drop(&mut self) {
    self.0.resume();
  }
}

impl WindowsWorkers {
  pub(super) fn staged() -> Self {
    Self {
      state: Mutex::new(State {
        paused: true,
        ..State::default()
      }),
      ..Self::default()
    }
  }

  pub(super) fn resume(&self) {
    lock(&self.state).paused = false;
    self.changed.notify_all();
  }

  pub(super) fn park(&self, deadline: Instant) -> io::Result<Parked<'_>> {
    let mut state = lock(&self.state);
    if state.paused || state.reader.is_none() {
      return Err(io::Error::other("console reader is unavailable"));
    }
    state.paused = true;
    loop {
      if state.reaping || state.phase == Phase::Finished {
        state.paused = false;
        self.changed.notify_all();
        return Err(io::Error::other("console is closing"));
      }
      if state.phase == Phase::Parked {
        return Ok(Parked(self));
      }
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        state.paused = false;
        self.changed.notify_all();
        return Err(io::Error::new(
          io::ErrorKind::TimedOut,
          "console reader did not park",
        ));
      }
      if state.phase == Phase::Reading {
        // Cancellation can arrive just before ReadFile starts. Retry until
        // the worker acknowledges the park, never during publication.
        ctmux_pty_host::interrupt_read(state.reader.as_ref().expect("registered reader"));
      }
      (state, _) = self
        .changed
        .wait_timeout(state, remaining.min(Duration::from_millis(5)))
        .unwrap_or_else(PoisonError::into_inner);
    }
  }

  fn read(&self, mut reader: impl Read, terminal: &Arc<Terminal>) {
    let mut buffer = [0_u8; 16 * 1024];
    loop {
      {
        let mut state = lock(&self.state);
        while state.paused {
          state.phase = Phase::Parked;
          self.changed.notify_all();
          state = self
            .changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
        }
        state.phase = Phase::Reading;
      }
      let result = reader.read(&mut buffer);
      lock(&self.state).phase = Phase::Publishing;
      match result {
        Ok(0) => break,
        Ok(count) => terminal.append_output(&buffer[..count]),
        // ERROR_OPERATION_ABORTED is not mapped to Interrupted on all toolchains.
        Err(e) if e.kind() == io::ErrorKind::Interrupted || e.raw_os_error() == Some(995) => (),
        Err(_) => break,
      }
    }
    lock(&self.state).phase = Phase::Finished;
    self.changed.notify_all();
  }

  fn begin_reap(&self) {
    let state = lock(&self.state);
    let mut state = self
      .changed
      .wait_while(state, |state| state.paused)
      .unwrap_or_else(PoisonError::into_inner);
    state.reaping = true;
  }
}

pub(super) fn start_session_workers(
  child: ctmux_pty_host::Child,
  reader: Box<dyn Read + Send>,
  session: &Arc<Terminal>,
  manager: &Arc<SessionManagerInner>,
) -> Result<(), SessionManagerError> {
  let manager = Arc::downgrade(manager);
  let waiter = Arc::clone(session);
  let (send, ready) = std::sync::mpsc::sync_channel::<std::thread::JoinHandle<()>>(1);
  std::thread::Builder::new()
    .name(format!("ctmux-waiter-{}", &session.id[..8]))
    .spawn(move || {
      let Ok(reader) = ready.recv() else {
        return;
      };
      let exit_code = child.wait().ok();
      waiter.workers.begin_reap();
      // ConPTY keeps the output pipe open until the pseudoconsole closes.
      // The independent reader must remain able to drain the final bytes.
      let master = lock(&waiter.master).take();
      drop(master);
      let _ = reader.join();
      finish_terminal(&waiter, &manager, exit_code);
    })
    .map_err(SessionManagerError::WaiterThread)?;
  let terminal = Arc::clone(session);
  let worker = std::thread::Builder::new()
    .name(format!("ctmux-reader-{}", &session.id[..8]))
    .spawn(move || terminal.workers.read(reader, &terminal))
    .map_err(SessionManagerError::ReaderThread)?;
  let handle = worker.as_handle().try_clone_to_owned();
  send
    .send(worker)
    .expect("waiter receives the reader before waiting on the child");
  lock(&session.workers.state).reader = Some(handle.map_err(SessionManagerError::ReaderThread)?);
  Ok(())
}
