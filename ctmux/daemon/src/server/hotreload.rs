use super::SessionManager;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use super::{ConnectionTracker, DaemonConfig, DaemonEndpoints, RestartCoordinator};
use ctmux_ipc::{HotreloadOutcome, HotreloadRequest, HotreloadStatus, Stream};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod activation;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) mod unix;
#[cfg(windows)]
pub(super) mod windows;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(super) use activation::activate;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::run_inherited;
#[cfg(windows)]
pub use windows::run_inherited;

pub(super) struct Job {
  #[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code, reason = "unsupported owners do not accept activation")
  )]
  pub(super) request: HotreloadRequest,
  pub(super) stream: Stream,
}

#[derive(Clone)]
pub(super) struct Control {
  status: Arc<Mutex<HotreloadStatus>>,
  pub(super) jobs: mpsc::Sender<Job>,
}

impl Control {
  pub(super) fn channel(
    sessions: &SessionManager,
    restored: Option<(u64, HotreloadOutcome)>,
  ) -> (Self, mpsc::Receiver<Job>) {
    let (generation, last_outcome) = restored
      .map(|(generation, outcome)| (generation, Some(outcome)))
      .unwrap_or_default();
    let status = HotreloadStatus {
      #[cfg(windows)]
      supported: sessions.supports_windows_handoff(),
      #[cfg(not(windows))]
      supported: cfg!(any(target_os = "linux", target_os = "macos")),
      pid: std::process::id(),
      instance_id: sessions.instance_id().into(),
      generation,
      last_outcome,
      recovery_allowed: false,
    };
    let (jobs, incoming) = mpsc::channel(1);
    (
      Self {
        status: Arc::new(Mutex::new(status)),
        jobs,
      },
      incoming,
    )
  }

  pub(super) fn status(&self) -> HotreloadStatus {
    self
      .status
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
  }

  pub(super) fn permits_recovery(
    &self,
    pid: u32,
    instance: &str,
    generation: u64,
    reload: &str,
  ) -> bool {
    let status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
    status.recovery_allowed
      && (status.pid, status.instance_id.as_str(), status.generation) == (pid, instance, generation)
      && status
        .last_outcome
        .as_ref()
        .is_some_and(|outcome| outcome.reload_id == reload)
  }

  #[cfg(any(target_os = "linux", target_os = "macos", windows))]
  fn set_recovery_allowed(&self, allowed: bool) {
    self
      .status
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .recovery_allowed = allowed;
  }

  #[cfg(any(target_os = "linux", target_os = "macos", windows))]
  fn record_failure(&self, reload_id: String, message: String, recovery_allowed: bool) {
    use ctmux_ipc::HotreloadResult;
    let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
    status.recovery_allowed = recovery_allowed;
    status.last_outcome = Some(HotreloadOutcome {
      reload_id,
      result: HotreloadResult::Failed { message },
    });
  }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) async fn activate(
  Job { mut stream, .. }: Job,
  _control: &Control,
  _config: &DaemonConfig,
  _endpoints: &DaemonEndpoints,
  _sessions: &SessionManager,
  _connections: &ConnectionTracker,
  _restart: &RestartCoordinator,
) {
  let _sent = super::send_local_control_error(
    &mut stream,
    ctmux_ipc::LocalControlErrorCode::InvalidRequest,
    "ctmuxd hotreload is unsupported on this platform",
  )
  .await;
}
