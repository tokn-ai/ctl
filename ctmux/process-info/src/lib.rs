//! Read-only OS observations anchored to a known shell process.
//!
//! No shell commands, prompt parsing, argv, environment, or startup-file edits.
//! Calls are synchronous and may block in the OS (notably cwd on network
//! filesystems). Run them off UI, async-runtime, and PTY-ingestion threads.
//! Missing fields are expected: permissions, process exit, and process-table
//! races must never prevent a terminal from working.

mod inspect;
#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use std::io;
use std::path::PathBuf;

/// A PID plus an OS-specific birth token, not a portable timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessIdentity {
  pub pid: u32,
  pub start_time: u64,
}

/// Reads a PID's birth identity, including an exited child awaiting reaping.
///
/// # Errors
/// Returns an error if the PID is invalid, inaccessible, or no longer exists,
/// or if the platform does not support process identity lookup.
pub fn birth_identity(pid: u32) -> io::Result<ProcessIdentity> {
  platform().birth_identity(pid)
}

/// Process identity and executable name only; never arguments or environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
  pub identity: ProcessIdentity,
  pub parent_pid: u32,
  pub process_group: u32,
  pub name: Option<String>,
}

/// A terminal foreground group is not evidence of shell prompt/editing state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foreground {
  /// No reliable foreground observation (including inaccessible/exited jobs).
  Unknown,
  /// The terminal foreground group is the root shell's own process group.
  Shell,
  /// A foreground group member whose ancestry was verified against the shell.
  Child(ProcessInfo),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
  pub shell: ProcessInfo,
  /// The root shell's physical cwd, not the foreground child's directory or
  /// the shell's logical `$PWD` spelling through symbolic links.
  pub cwd: Option<PathBuf>,
  pub foreground: Foreground,
}

/// Retains only the shell's birth identity, never caches live process details.
#[derive(Debug, Clone)]
pub struct Inspector {
  shell: ProcessIdentity,
}

impl Inspector {
  /// Capture the identity of the child while the caller still owns its handle.
  ///
  /// # Errors
  /// Returns an error when the PID is invalid, inaccessible, or has exited.
  pub fn new(shell_pid: u32) -> io::Result<Self> {
    let shell = platform().process(shell_pid)?.identity;
    Ok(Self { shell })
  }

  /// Query current cwd and foreground job. Pass the terminal's foreground
  /// process-group ID, e.g. from `tcgetpgrp`, not an arbitrary child PID.
  ///
  /// # Errors
  /// Returns an error if the original shell cannot be verified or its PID was
  /// reused. Cwd/job failures are independent and yield absent/unknown fields.
  pub fn inspect(&self, foreground_process_group: Option<u32>) -> io::Result<Snapshot> {
    inspect::inspect(&platform(), self.shell, foreground_process_group)
  }
}

trait Source {
  fn process(&self, pid: u32) -> io::Result<ProcessInfo>;
  fn birth_identity(&self, pid: u32) -> io::Result<ProcessIdentity> {
    self.process(pid).map(|process| process.identity)
  }
  fn cwd(&self, pid: u32) -> io::Result<PathBuf>;
  fn group_members(&self, group: u32) -> io::Result<Vec<u32>>;
}

#[cfg(target_os = "macos")]
fn platform() -> macos::MacOs {
  macos::MacOs
}

#[cfg(target_os = "linux")]
fn platform() -> linux::Linux {
  linux::Linux::default()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform() -> Unsupported {
  Unsupported
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
struct Unsupported;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl Source for Unsupported {
  fn process(&self, _: u32) -> io::Result<ProcessInfo> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
  }
  fn cwd(&self, _: u32) -> io::Result<PathBuf> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
  }
  fn group_members(&self, _: u32) -> io::Result<Vec<u32>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
  }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn valid_pid(pid: u32) -> io::Result<i32> {
  i32::try_from(pid)
    .ok()
    .filter(|pid| *pid > 0)
    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn process_name(bytes: &[u8]) -> Option<String> {
  let name = std::str::from_utf8(bytes).ok()?;
  (!name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
  use super::{Inspector, birth_identity};
  use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
  };

  #[test]
  fn birth_identity_survives_until_the_parent_reaps_an_exited_child() {
    let mut child = Command::new("/bin/sh")
      .args(["-c", "IFS= read -r input; exit 37"])
      .env_clear()
      .stdin(Stdio::piped())
      .spawn()
      .unwrap();
    let pid = child.id();
    let live_identity = birth_identity(pid);
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    let inspectable = loop {
      if Inspector::new(pid).is_err() {
        break false;
      }
      if Instant::now() >= deadline {
        break true;
      }
      thread::sleep(Duration::from_millis(1));
    };
    // Do not use Child::try_wait here, since it would reap the child.
    let exited_identity = birth_identity(pid);
    if inspectable {
      let _ = child.kill();
    }
    let status = child.wait().unwrap();
    assert!(
      !inspectable,
      "the child did not exit while its status was unreaped"
    );
    assert_eq!(live_identity.unwrap(), exited_identity.unwrap());
    assert_eq!(status.code(), Some(37));
  }
}
