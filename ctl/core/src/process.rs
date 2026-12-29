//! Console policy for unattended child processes. Interactive commands, PTYs
//! and detached service owners have separate launch requirements.

use std::ffi::OsStr;
use std::process::Command;
#[cfg(windows)]
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Apply to a fresh command when its interaction mode is chosen at runtime.
/// Piping stdio alone does not stop Windows from allocating a new console.
/// This leaves streams, arguments, environment and cancellation to the caller.
pub fn configure_background(command: &mut Command) {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt as _;
    command.creation_flags(CREATE_NO_WINDOW.0);
  }
  #[cfg(not(windows))]
  let _ = command;
}

/// Build an unattended command for a synchronous caller.
#[must_use]
pub fn background_std_command(program: impl AsRef<OsStr>) -> Command {
  let mut command = Command::new(program);
  configure_background(&mut command);
  command
}

/// Build an unattended command for an async caller.
#[cfg(feature = "background-async")]
#[must_use]
pub fn background_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
  background_std_command(program).into()
}

/// A Windows child whose entire process tree is owned by a Job Object.
#[cfg(all(windows, feature = "background-job"))]
pub type BackgroundChild = Box<dyn process_wrap::tokio::ChildWrapper>;

/// Start a background process tree and terminate it on drop.
///
/// # Errors
/// Returns errors from creating the process or assigning it to the job.
#[cfg(all(windows, feature = "background-job"))]
pub fn spawn_background_job(command: tokio::process::Command) -> std::io::Result<BackgroundChild> {
  use process_wrap::tokio::{CommandWrap, CreationFlags, JobObject, KillOnDrop};
  // JobObject replaces raw creation flags to suspend the child until assignment.
  // Register the console policy with the wrapper so both flags survive.
  CommandWrap::from(command)
    .wrap(KillOnDrop)
    .wrap(CreationFlags(CREATE_NO_WINDOW))
    .wrap(JobObject)
    .spawn()
}

/// A synchronous Windows child and its process tree.
#[cfg(all(windows, feature = "background-std-job"))]
pub type BackgroundStdChild = Box<dyn process_wrap::std::ChildWrapper>;

/// Start a synchronous background process tree under an owned Job Object.
///
/// # Errors
/// Returns errors from creating the process or assigning it to the job.
#[cfg(all(windows, feature = "background-std-job"))]
pub fn spawn_background_std_job(command: Command) -> std::io::Result<BackgroundStdChild> {
  use process_wrap::std::{CommandWrap, CreationFlags, JobObject};
  CommandWrap::from(command)
    .wrap(CreationFlags(CREATE_NO_WINDOW))
    .wrap(JobObject)
    .spawn()
}
