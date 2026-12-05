//! Owned Unix PTY descriptors and child identity, independent of portable-pty's writer.

use crate::unix_fd::duplicate;
use portable_pty::{MasterPty, PtySize};
use rustix::{
  event::{PollFd, PollFlags, poll},
  fs::{OFlags, fcntl_getfl, fcntl_setfl},
  io::{Errno, fcntl_dupfd_cloexec},
  process::{Pid, Signal, WaitId, WaitIdOptions, WaitOptions, kill_process, waitid, waitpid},
  pty::ptsname,
  termios::{Winsize, tcgetpgrp, tcgetwinsize, tcsetwinsize},
};
use std::{
  fs::File,
  io::{self, Write},
  os::fd::{OwnedFd, RawFd},
  sync::Mutex,
};

pub(super) struct UnixPty {
  master: File,
}

impl UnixPty {
  pub(super) fn from_master(master: &dyn MasterPty) -> io::Result<Self> {
    let raw = master
      .as_raw_fd()
      .ok_or_else(|| io::Error::other("Unix PTY master has no descriptor"))?;
    Self::new(duplicate(raw)?)
  }

  fn new(master: File) -> io::Result<Self> {
    let flags = fcntl_getfl(&master)?;
    if flags.intersection(OFlags::ACCMODE) != OFlags::RDWR {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "PTY master must be open for reading and writing",
      ));
    }
    // Verify the descriptor is the master side of a PTY before changing any
    // open-file status flags shared with the source descriptor.
    ptsname(&master, Vec::new())?;
    tcgetwinsize(&master)?;
    if !flags.contains(OFlags::NONBLOCK) {
      fcntl_setfl(&master, flags | OFlags::NONBLOCK)?;
    }
    Ok(Self { master })
  }

  pub(super) fn try_clone_reader(&self) -> io::Result<File> {
    self.master.try_clone()
  }

  pub(super) fn try_clone_writer(&self) -> io::Result<Self> {
    Ok(Self {
      master: self.master.try_clone()?,
    })
  }

  pub(super) fn resize(&self, size: PtySize) -> io::Result<()> {
    tcsetwinsize(
      &self.master,
      Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
      },
    )?;
    Ok(())
  }

  pub(super) fn foreground_pgid(&self) -> Option<u32> {
    u32::try_from(tcgetpgrp(&self.master).ok()?.as_raw_nonzero().get()).ok()
  }

  #[cfg(test)]
  pub(super) fn slave_name(&self) -> io::Result<Vec<u8>> {
    Ok(ptsname(&self.master, Vec::new())?.into_bytes())
  }

  /// Stage one extra descriptor, leaving it close-on-exec until commit.
  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  pub(super) fn stage_for_exec(&self) -> io::Result<OwnedFd> {
    Ok(fcntl_dupfd_cloexec(&self.master, 3)?)
  }

  /// Claim a descriptor from a verified handoff during single-threaded
  /// startup. Only the caller may own or access the inherited descriptor.
  /// On validation failure the original descriptor remains untouched.
  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  pub(super) fn adopt_inherited(raw: RawFd) -> io::Result<Self> {
    let pty = Self::duplicate_inherited(raw)?;
    nix::unistd::close(raw).map_err(io::Error::from)?;
    Ok(pty)
  }

  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  pub(super) fn duplicate_inherited(raw: RawFd) -> io::Result<Self> {
    if raw < 3 {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "inherited PTY descriptor must be at least 3",
      ));
    }
    Self::new(duplicate(raw)?)
  }

  fn wait_writable(&self) -> io::Result<()> {
    let mut descriptors = [PollFd::new(&self.master, PollFlags::OUT)];
    loop {
      match poll(&mut descriptors, None) {
        Err(Errno::INTR) => continue,
        Err(error) => return Err(error.into()),
        Ok(_) => {}
      }
      let events = descriptors[0].revents();
      if events.contains(PollFlags::NVAL) {
        return Err(Errno::BADF.into());
      }
      if events.intersects(PollFlags::ERR | PollFlags::HUP) {
        return Err(io::ErrorKind::BrokenPipe.into());
      }
      if events.contains(PollFlags::OUT) {
        return Ok(());
      }
    }
  }
}

impl Write for UnixPty {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    loop {
      match self.master.write(bytes) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => self.wait_writable()?,
        result => return result,
      }
    }
  }

  fn flush(&mut self) -> io::Result<()> {
    self.master.flush()
  }
}

/// Serializes reaping and signaling for one direct child.
pub(super) struct UnixChild {
  pid: Pid,
  status: Mutex<ChildStatus>,
}

#[derive(Default, Clone, Copy)]
enum ChildStatus {
  #[default]
  Running,
  Finished(Option<u32>),
}

impl UnixChild {
  pub(super) fn new(pid: u32) -> io::Result<Self> {
    let pid = i32::try_from(pid)
      .ok()
      .and_then(Pid::from_raw)
      .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid PTY child PID"))?;
    let child = Self {
      pid,
      status: Mutex::default(),
    };
    // Confirm parenthood without consuming the status if the child has already exited.
    child.observe_exit(WaitIdOptions::NOHANG)?;
    Ok(child)
  }

  #[cfg_attr(not(test), expect(dead_code, reason = "private exec handoff stage"))]
  pub(super) fn pid(&self) -> u32 {
    self.pid.as_raw_nonzero().get().cast_unsigned()
  }

  pub(super) fn wait_for_exit(&self) -> io::Result<()> {
    if self.observe_exit(WaitIdOptions::empty())? {
      return Ok(());
    }
    Err(io::Error::other("PTY child wait returned no status"))
  }

  fn observe_exit(&self, options: WaitIdOptions) -> io::Result<bool> {
    loop {
      match waitid(
        WaitId::Pid(self.pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | options,
      ) {
        Err(Errno::INTR) => {}
        Err(Errno::CHILD) => {
          *super::lock(&self.status) = ChildStatus::Finished(None);
          return Err(Errno::CHILD.into());
        }
        result => return Ok(result?.is_some()),
      }
    }
  }

  pub(super) fn reap_child(&self) -> io::Result<Option<u32>> {
    let mut child = super::lock(&self.status);
    if let ChildStatus::Finished(exit_code) = *child {
      return Ok(exit_code);
    }
    loop {
      match waitpid(Some(self.pid), WaitOptions::NOHANG) {
        Err(Errno::INTR) => {}
        Err(Errno::CHILD) => {
          *child = ChildStatus::Finished(None);
          return Err(Errno::CHILD.into());
        }
        Err(error) => return Err(error.into()),
        Ok(None) => return Ok(None),
        Ok(Some((_, status))) => {
          let exit_code = if let Some(code) = status.exit_status() {
            Some(u32::try_from(code).unwrap_or(1))
          } else if status.signaled() {
            // portable-pty exposes a separate signal and uses exit code 1.
            Some(1)
          } else {
            None
          };
          if exit_code.is_some() {
            *child = ChildStatus::Finished(exit_code);
          }
          return Ok(exit_code);
        }
      }
    }
  }

  pub(super) fn hangup(&self) -> io::Result<()> {
    self.signal(Signal::HUP)
  }

  /// Worker creation failed before any thread could own the child.
  pub(super) fn abort_start(&self) -> io::Result<Option<u32>> {
    self.signal(Signal::KILL)?;
    self.wait_for_exit()?;
    self.reap_child()
  }

  fn signal(&self, signal: Signal) -> io::Result<()> {
    // Hold the same lock as reaping: once the child is reaped, the kernel can
    // recycle its numeric PID and it is no longer safe to signal it.
    let child = super::lock(&self.status);
    if matches!(*child, ChildStatus::Running) {
      kill_process(self.pid, signal)?;
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use portable_pty::native_pty_system;
  use rustix::io::{FdFlags, fcntl_getfd};
  use std::{os::fd::IntoRawFd, process::Command};

  #[test]
  fn adopted_master_keeps_geometry_and_returns_to_close_on_exec() {
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let pty = UnixPty::from_master(pair.master.as_ref()).unwrap();
    let staged = pty.stage_for_exec().unwrap();
    assert!(fcntl_getfd(&staged).unwrap().contains(FdFlags::CLOEXEC));

    let adopted = UnixPty::adopt_inherited(staged.into_raw_fd()).unwrap();
    assert!(
      fcntl_getfd(&adopted.master)
        .unwrap()
        .contains(FdFlags::CLOEXEC)
    );
    let size = PtySize {
      rows: 31,
      cols: 99,
      pixel_width: 990,
      pixel_height: 620,
    };
    adopted.resize(size).unwrap();
    let current = tcgetwinsize(&pty.master).unwrap();
    assert_eq!((current.ws_row, current.ws_col), (size.rows, size.cols));
    assert_eq!(
      (current.ws_xpixel, current.ws_ypixel),
      (size.pixel_width, size.pixel_height)
    );
    let reader = adopted.try_clone_reader().unwrap();
    assert!(fcntl_getfl(&reader).unwrap().contains(OFlags::NONBLOCK));
  }

  #[test]
  fn exit_observation_leaves_the_child_waitable() {
    let child = Command::new("/bin/sh")
      .args(["-c", "exit 41"])
      .spawn()
      .unwrap();
    let tracked = UnixChild::new(child.id()).unwrap();
    assert_eq!(tracked.pid(), child.id());
    drop(child);

    tracked.wait_for_exit().unwrap();
    assert_eq!(tracked.reap_child().unwrap(), Some(41));
    assert_eq!(tracked.reap_child().unwrap(), Some(41));
    tracked.hangup().unwrap();
  }
}
