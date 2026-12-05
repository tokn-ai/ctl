//! Tracks admitted mutations independently of their transport and async joiner.

use super::{
  ConnectionTracker, LOCAL_CONTROL_ARMED_REQUEST_TIMEOUT, SessionControlError, SessionManager,
};
use crate::workspace_runtime::Workspace;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Notify, watch};
use tokio::task::{JoinError, spawn_blocking};
use tokio::time::{Instant, timeout_at};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
  Accepting,
  Hotreload,
  RestartPreparing,
  Draining,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MutationKind {
  SessionCreation,
  Other,
}

struct State {
  phase: Phase,
  active: usize,
  creating_sessions: usize,
  wake_accept_loop_when_idle: bool,
  shutdown: watch::Sender<bool>,
  data_shutdown: watch::Sender<bool>,
}

struct Admission {
  state: Mutex<State>,
  phase_changed: Notify,
  drained: Notify,
  accept_loop_changed: Notify,
}

pub(super) struct RestartCoordinator {
  admission: Arc<Admission>,
  pub(super) workspace: Option<Arc<Workspace>>,
}

/// The last copy releases admission, including when a connection has already
/// dropped its native task's join handle.
pub(super) struct MutationPermit {
  admission: Arc<Admission>,
  kind: MutationKind,
}

#[cfg_attr(windows, allow(dead_code, reason = "no Windows exec handoff"))]
pub(super) struct HotreloadPause {
  pause: AdmissionPause,
}

struct AdmissionPause {
  admission: Arc<Admission>,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum RestartCoordinatorError {
  #[error("ctmuxd is already preparing a hot reload or cooperative restart")]
  AlreadyDraining,
  #[error("timed out waiting for session creation before cooperative restart")]
  CreationTimeout,
  #[error("too many sessions to report a cooperative restart result")]
  SessionCountOverflow,
  #[error("could not terminate a session during cooperative restart: {0}")]
  Termination(SessionControlError),
  #[error("could not save the terminal workspace before restart: {0}")]
  Workspace(io::Error),
  #[error("terminal connections did not drain before the recovery restart")]
  DataDrainTimeout,
}

impl RestartCoordinator {
  pub(super) fn new() -> Self {
    Self::with_workspace(None)
  }

  pub(super) fn with_workspace(workspace: Option<Arc<Workspace>>) -> Self {
    Self {
      workspace,
      admission: Arc::new(Admission {
        state: Mutex::new(State {
          phase: Phase::Accepting,
          active: 0,
          creating_sessions: 0,
          wake_accept_loop_when_idle: false,
          shutdown: watch::Sender::new(false),
          data_shutdown: watch::Sender::new(false),
        }),
        phase_changed: Notify::new(),
        drained: Notify::new(),
        accept_loop_changed: Notify::new(),
      }),
    }
  }

  pub(super) fn data_connection_shutdown_receiver(&self) -> watch::Receiver<bool> {
    self.admission.state().data_shutdown.subscribe()
  }

  pub(super) fn control_connection_shutdown_receiver(&self) -> watch::Receiver<bool> {
    self.admission.state().shutdown.subscribe()
  }

  pub(super) fn admit(&self) -> Option<MutationPermit> {
    self.admission.admit(MutationKind::Other)
  }

  /// Preserve an attached client's pending mutation if hotreload times out.
  /// The existing transport cancellation drops this wait on cutover.
  pub(super) async fn admit_attached(&self, deadline: Instant) -> Option<MutationPermit> {
    if let Some(permit) = self.admit() {
      return Some(permit);
    }
    loop {
      let changed = self.admission.phase_changed.notified();
      tokio::pin!(changed);
      changed.as_mut().enable();
      if let Some(permit) = self.admit() {
        return Some(permit);
      }
      match self.admission.state().phase {
        Phase::Accepting => continue,
        Phase::Hotreload => {}
        Phase::RestartPreparing | Phase::Draining => return None,
      }
      timeout_at(deadline, changed).await.ok()?;
    }
  }

  pub(super) fn run_while_accepting<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
    let _permit = self.admit()?;
    Some(operation())
  }

  pub(super) async fn run_blocking_while_accepting<T: Send + 'static>(
    &self,
    kind: MutationKind,
    operation: impl FnOnce() -> T + Send + 'static,
  ) -> Result<Option<T>, JoinError> {
    let Some(permit) = self.admission.admit(kind) else {
      return Ok(None);
    };
    permit.run_blocking(operation).await.map(Some)
  }

  #[cfg_attr(windows, allow(dead_code, reason = "no Windows exec handoff"))]
  pub(super) fn try_begin_hotreload(&self) -> Result<HotreloadPause, RestartCoordinatorError> {
    self
      .admission
      .pause(Phase::Hotreload)
      .map(|pause| HotreloadPause { pause })
  }

  /// A destructive restart still signals a terminal whose input is blocked.
  /// Only admitted creation needs to finish before taking the kill snapshot.
  pub(super) async fn begin_cooperative_restart(
    &self,
    sessions: &SessionManager,
    connections: &ConnectionTracker,
  ) -> Result<u32, RestartCoordinatorError> {
    let pause = self.admission.pause(Phase::RestartPreparing)?;
    let deadline = Instant::now() + LOCAL_CONTROL_ARMED_REQUEST_TIMEOUT;
    if !self
      .admission
      .wait_drained(deadline, |state| state.creating_sessions == 0)
      .await
    {
      return Err(RestartCoordinatorError::CreationTimeout);
    }
    let targets = sessions.snapshot_for_cooperative_restart();
    let target_count =
      u32::try_from(targets.len()).map_err(|_| RestartCoordinatorError::SessionCountOverflow)?;
    let frozen = if let Some(workspace) = &self.workspace {
      let frozen = workspace
        .freeze(sessions)
        .await
        .map_err(RestartCoordinatorError::Workspace)?;
      // A normal SessionEnded is final to current clients. Close the old
      // transports before stopping the processes so clients reconnect.
      let _previous = self.admission.state().data_shutdown.send_replace(true);
      timeout_at(deadline, connections.wait_for_data_disconnect())
        .await
        .map_err(|_| RestartCoordinatorError::DataDrainTimeout)?;
      Some(frozen)
    } else {
      None
    };
    targets
      .iter()
      .try_for_each(|session| session.kill().map_err(RestartCoordinatorError::Termination))?;
    sessions.clear_managed();
    if let Some(frozen) = frozen {
      frozen.commit();
    }
    self.admission.state().phase = Phase::Draining;
    drop(pause);
    self.admission.notify_phase_change();
    Ok(target_count)
  }

  pub(super) fn is_draining(&self) -> bool {
    self.admission.state().phase == Phase::Draining
  }

  /// When work prevents idle exit, have its final permit wake the accept loop.
  pub(super) fn has_active_mutations(&self) -> bool {
    let mut state = self.admission.state();
    if state.active == 0 {
      return false;
    }
    state.wake_accept_loop_when_idle = true;
    true
  }

  pub(super) fn cancel_other_connections(&self) {
    self.admission.cancel_connections();
  }

  pub(super) async fn changed(&self) {
    self.admission.accept_loop_changed.notified().await;
  }
}

impl MutationPermit {
  pub(super) async fn run_blocking<T: Send + 'static>(
    self,
    operation: impl FnOnce() -> T + Send + 'static,
  ) -> Result<T, JoinError> {
    spawn_blocking(move || {
      let _permit = self;
      operation()
    })
    .await
  }
}

impl Clone for MutationPermit {
  fn clone(&self) -> Self {
    self.admission.state().record_admission(self.kind);
    Self {
      admission: Arc::clone(&self.admission),
      kind: self.kind,
    }
  }
}

#[cfg_attr(windows, allow(dead_code, reason = "no Windows exec handoff"))]
impl HotreloadPause {
  pub(super) async fn wait_drained(&self, deadline: Instant) -> bool {
    self
      .pause
      .admission
      .wait_drained(deadline, |state| state.active == 0)
      .await
  }

  /// Call after native drain succeeds and the accept loop has stopped.
  pub(super) fn cancel_connections(&self) {
    self.pause.admission.cancel_connections();
  }
}

impl Admission {
  fn state(&self) -> MutexGuard<'_, State> {
    self.state.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn admit(self: &Arc<Self>, kind: MutationKind) -> Option<MutationPermit> {
    let mut state = self.state();
    if state.phase != Phase::Accepting {
      return None;
    }
    state.record_admission(kind);
    Some(MutationPermit {
      admission: Arc::clone(self),
      kind,
    })
  }

  fn pause(self: &Arc<Self>, phase: Phase) -> Result<AdmissionPause, RestartCoordinatorError> {
    let mut state = self.state();
    if state.phase != Phase::Accepting {
      return Err(RestartCoordinatorError::AlreadyDraining);
    }
    state.phase = phase;
    drop(state);
    self.notify_phase_change();
    Ok(AdmissionPause {
      admission: Arc::clone(self),
    })
  }

  async fn wait_drained(&self, deadline: Instant, drained: impl Fn(&State) -> bool) -> bool {
    loop {
      let changed = self.drained.notified();
      tokio::pin!(changed);
      changed.as_mut().enable();
      if Instant::now() >= deadline {
        return false;
      }
      if drained(&self.state()) {
        return true;
      }
      if timeout_at(deadline, changed).await.is_err() {
        return false;
      }
    }
  }

  fn cancel_connections(&self) {
    let state = self.state();
    let _previous_data = state.data_shutdown.send_replace(true);
    let _previous_control = state.shutdown.send_replace(true);
  }

  fn notify_phase_change(&self) {
    self.phase_changed.notify_waiters();
    self.accept_loop_changed.notify_one();
  }
}

impl State {
  fn record_admission(&mut self, kind: MutationKind) {
    self.active += 1;
    if kind == MutationKind::SessionCreation {
      self.creating_sessions += 1;
    }
  }
}

impl Drop for MutationPermit {
  fn drop(&mut self) {
    let mut state = self.admission.state();
    state.active -= 1;
    if self.kind == MutationKind::SessionCreation {
      state.creating_sessions -= 1;
    }
    let drained = match state.phase {
      Phase::Hotreload => state.active == 0,
      Phase::RestartPreparing => state.creating_sessions == 0,
      Phase::Accepting | Phase::Draining => false,
    };
    let wake_accept_loop =
      state.active == 0 && std::mem::take(&mut state.wake_accept_loop_when_idle);
    drop(state);
    if drained {
      self.admission.drained.notify_waiters();
    }
    if wake_accept_loop {
      self.admission.accept_loop_changed.notify_one();
    }
  }
}

impl Drop for AdmissionPause {
  fn drop(&mut self) {
    let mut state = self.admission.state();
    if state.phase == Phase::Draining {
      return;
    }
    if *state.shutdown.borrow() {
      // A canceled old handler must never observe a reopened transport.
      state.shutdown = watch::Sender::new(false);
    }
    if *state.data_shutdown.borrow() {
      state.data_shutdown = watch::Sender::new(false);
    }
    state.phase = Phase::Accepting;
    drop(state);
    self.admission.notify_phase_change();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::mpsc;
  use std::time::Duration;
  use tokio::sync::oneshot;

  #[tokio::test]
  async fn finishing_native_work_wakes_an_idle_check_even_before_it_subscribes() {
    let restart = RestartCoordinator::new();
    let first = restart.admit().unwrap();
    let second = restart.admit().unwrap();
    assert!(restart.has_active_mutations());

    drop(first);
    assert!(timeout_at(Instant::now(), restart.changed()).await.is_err());
    drop(second);
    timeout_at(Instant::now() + Duration::from_secs(1), restart.changed())
      .await
      .unwrap();
    assert!(!restart.has_active_mutations());
  }

  #[tokio::test]
  async fn detached_native_mutation_blocks_cut_without_canceling_transports() {
    let restart = Arc::new(RestartCoordinator::new());
    let mut old_transport = restart.data_connection_shutdown_receiver();
    let (started, starting) = oneshot::channel();
    let (release, blocked) = mpsc::channel();
    let requester = tokio::spawn({
      let restart = Arc::clone(&restart);
      async move {
        restart
          .run_blocking_while_accepting(MutationKind::Other, move || {
            started.send(()).unwrap();
            blocked.recv().unwrap();
          })
          .await
      }
    });
    starting.await.unwrap();
    requester.abort();
    assert!(requester.await.unwrap_err().is_cancelled());

    let pause = restart.try_begin_hotreload().unwrap();
    assert!(
      !pause
        .wait_drained(Instant::now() + Duration::from_millis(15))
        .await
    );
    assert!(restart.admit().is_none());
    assert!(!old_transport.has_changed().unwrap());
    drop(pause);
    assert!(restart.admit().is_some());
    assert!(!old_transport.has_changed().unwrap());

    let pause = restart.try_begin_hotreload().unwrap();
    release.send(()).unwrap();
    assert!(
      pause
        .wait_drained(Instant::now() + Duration::from_secs(2))
        .await
    );
    pause.cancel_connections();
    assert!(*old_transport.borrow_and_update());
    drop(pause);
    assert!(*old_transport.borrow());
    assert!(!*restart.data_connection_shutdown_receiver().borrow());
  }
}
