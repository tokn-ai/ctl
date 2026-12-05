#[cfg(any(windows, test))]
mod conpty;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod handoff_file;
mod history_snapshot;
mod history_store;
mod process_monitor;
mod server;
mod session;
#[cfg(unix)]
mod shell_reporter;
#[cfg(unix)]
mod unix_fd;
mod workspace_runtime;
mod workspace_store;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use server::run_inherited;
#[doc(hidden)]
pub use server::run_with_workspace;
pub use server::{
  DEFAULT_ATTACHMENT_LIVENESS_TIMEOUT, DaemonConfig, DaemonError, MAX_ATTACHMENT_LIVENESS_TIMEOUT,
  MIN_ATTACHMENT_LIVENESS_TIMEOUT, run,
};
