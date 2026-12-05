#[cfg(any(windows, test))]
mod conpty;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod handoff_file;
mod history_snapshot;
mod process_monitor;
mod server;
mod session;
#[cfg(unix)]
mod shell_reporter;
#[cfg(unix)]
mod unix_fd;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use server::run_inherited;
pub use server::{
  DEFAULT_ATTACHMENT_LIVENESS_TIMEOUT, DaemonConfig, DaemonError, MAX_ATTACHMENT_LIVENESS_TIMEOUT,
  MIN_ATTACHMENT_LIVENESS_TIMEOUT, run,
};
