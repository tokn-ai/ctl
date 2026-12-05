#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use super::{ConnectionTracker, DaemonConfig, DaemonEndpoints, RestartCoordinator, SessionManager};
use ctmux_ipc::{HotreloadOutcome, HotreloadRequest, HotreloadStatus, Stream};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::activate;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::run_inherited;

pub(super) struct Job {
  #[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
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
    instance_id: &str,
    restored: Option<(u64, HotreloadOutcome)>,
  ) -> (Self, mpsc::Receiver<Job>) {
    let (generation, last_outcome) = restored
      .map(|(generation, outcome)| (generation, Some(outcome)))
      .unwrap_or_default();
    let status = HotreloadStatus {
      supported: cfg!(any(target_os = "linux", target_os = "macos")),
      pid: std::process::id(),
      instance_id: instance_id.into(),
      generation,
      last_outcome,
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

  #[cfg(any(target_os = "linux", target_os = "macos"))]
  fn record_failure(&self, reload_id: String, message: String) {
    use ctmux_ipc::HotreloadResult;
    self
      .status
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .last_outcome = Some(HotreloadOutcome {
      reload_id,
      result: HotreloadResult::Failed { message },
    });
  }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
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
