//! A private Windows console owner. The controller only uses the host for
//! lifecycle operations. All terminal I/O and child waits use kernel handles.
#![cfg(windows)]
mod command;
mod native;
mod protocol;

pub use native::successor_pipe;

use command::Launch;
use portable_pty::{CommandBuilder, PtySize};
use protocol::{Control, Operation, Response, VERSION};
use serde::{Deserialize, Serialize};
use std::{
  fs::File,
  io,
  os::windows::{
    io::{AsRawHandle, OwnedHandle},
    process::CommandExt as _,
  },
  path::Path,
  process::{Command, Stdio},
  sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
  },
};

/// Private entry point used only with anonymous pipes supplied by the controller.
pub const HOST_ARGUMENT: &str = "--internal-pty-host";

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Run the host until its last controller disconnects.
///
/// # Errors
/// Fails on a broken or incompatible private control stream.
pub fn serve() -> io::Result<()> {
  protocol::serve()
}

/// The single controller channel for a daemon endpoint.
#[derive(Clone)]
pub struct Host(Arc<Channel>);

struct Channel {
  process: OwnedHandle,
  control: Mutex<Control>,
  active: AtomicBool,
}

/// A private checkpoint of the host connection. Handle numbers belong to
/// the sending process. Restoring this makes no request to the live host.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
  version: u32,
  pid: u32,
  process: usize,
  requests: usize,
  responses: usize,
}

/// Opaque original handles, scoped to the host's process and console slot.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
  id: u64,
  child_pid: u32,
  child: usize,
  reader: usize,
  writer: usize,
}

/// The daemon-specific controller for one console.
pub struct Master {
  host: Host,
  slot: Slot,
}

/// A controller's direct access to a terminal.
pub struct Pane {
  pub master: Master,
  pub reader: File,
  pub writer: File,
  pub child: Child,
}

/// A waitable, duplicated process handle. Only the host owns the console.
pub struct Child(OwnedHandle);

impl Child {
  /// # Errors
  /// Returns a Windows wait or exit status error.
  pub fn wait(&self) -> io::Result<u32> {
    native::wait(&self.0)
  }
}

impl Host {
  /// Keep the console in this process for library users whose executable
  /// has no private host entry point. These sessions cannot be handed off.
  ///
  /// # Errors
  /// Fails if the process cannot duplicate its own handles.
  pub fn embedded() -> io::Result<Self> {
    Ok(Self(Arc::new(Channel {
      process: native::handle_source(std::process::id())?,
      control: Mutex::new(Control::Embedded(protocol::Consoles::default())),
      active: AtomicBool::new(true),
    })))
  }

  fn active_control(&self) -> io::Result<std::sync::MutexGuard<'_, Control>> {
    if !self.0.active.load(Ordering::Acquire) {
      return Err(invalid("PTY controller has not committed"));
    }
    Ok(
      self
        .0
        .control
        .lock()
        .unwrap_or_else(PoisonError::into_inner),
    )
  }

  /// Launch a private owner using the installed daemon's host mode.
  ///
  /// # Errors
  /// Fails if the pipes, process or host handshake cannot be established.
  pub fn start(executable: &Path) -> io::Result<Self> {
    let (input, requests) = io::pipe()?;
    let (responses, output) = io::pipe()?;
    let child = Command::new(executable)
      .arg(HOST_ARGUMENT)
      .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
      .stdin(input)
      .stdout(output)
      .stderr(Stdio::null())
      .spawn()?;
    let mut control = Control::Remote {
      requests: File::from(OwnedHandle::from(requests)),
      responses: File::from(OwnedHandle::from(responses)),
    };
    control.expect_ok(Operation::Hello)?;
    Ok(Self(Arc::new(Channel {
      process: child.into(),
      control: Mutex::new(control),
      active: AtomicBool::new(true),
    })))
  }

  /// # Errors
  /// Fails if a console operation is still in progress or the host is invalid.
  pub fn checkpoint(&self) -> io::Result<Connection> {
    let control = self
      .0
      .control
      .try_lock()
      .map_err(|_| io::Error::other("PTY host busy"))?;
    let Control::Remote {
      requests,
      responses,
    } = &*control
    else {
      return Err(invalid("cannot transfer an embedded console owner"));
    };
    Ok(Connection {
      version: VERSION,
      pid: native::pid(&self.0.process)?,
      process: self.0.process.as_raw_handle() as usize,
      requests: requests.as_raw_handle() as usize,
      responses: responses.as_raw_handle() as usize,
    })
  }

  /// # Errors
  /// Fails on launch, handshake or direct handle duplication failure.
  pub fn create(&self, size: PtySize, command: &CommandBuilder) -> io::Result<Pane> {
    let launch = Launch::from_command(command)?;
    let response = self.active_control()?.exchange(Operation::Create {
      columns: size.cols,
      rows: size.rows,
      launch,
    })?;
    let Response::Created(slot) = response else {
      return Err(invalid("unexpected console creation response"));
    };
    self.acquire(slot)
  }

  /// Acquire direct handles without consuming input or output. A restored
  /// controller is passive until the old controller explicitly commits.
  ///
  /// # Errors
  /// Rejects missing handles and child identity mismatches.
  pub fn acquire(&self, slot: Slot) -> io::Result<Pane> {
    let master = Master {
      host: self.clone(),
      slot,
    };
    let source = &self.0.process;
    let slot = &master.slot;
    let child = native::duplicate(source, slot.child)?;
    if slot.id == 0 || native::pid(&child)? != slot.child_pid || slot.reader == slot.writer {
      return Err(invalid("console child or pipe identity changed"));
    }
    Ok(Pane {
      child: Child(child),
      reader: native::pipe(source, slot.reader)?,
      writer: native::pipe(source, slot.writer)?,
      master,
    })
  }

  /// Enable lifecycle operations after the previous daemon commits.
  pub fn activate(&self) {
    self.0.active.store(true, Ordering::Release);
  }
}

impl Slot {
  #[must_use]
  pub fn id(&self) -> u64 {
    self.id
  }
}

impl Master {
  #[must_use]
  pub fn checkpoint(&self) -> Slot {
    self.slot.clone()
  }

  /// # Errors
  /// Returns a host error or a native resize failure.
  pub fn resize(&self, size: PtySize) -> io::Result<()> {
    self.host.active_control()?.expect_ok(Operation::Resize {
      id: self.slot.id,
      columns: size.cols,
      rows: size.rows,
    })
  }
}

impl Drop for Master {
  fn drop(&mut self) {
    if let Ok(mut control) = self.host.active_control() {
      let _ = control.expect_ok(Operation::Close { id: self.slot.id });
    }
  }
}

/// A restricted source process, validated against the bootstrap pipe creator.
pub struct Sender(OwnedHandle);
impl Sender {
  /// # Errors
  /// Rejects a sender that does not own the inherited bootstrap pipe.
  pub fn from_stdin(pid: u32) -> io::Result<Self> {
    native::sender(pid).map(Self)
  }

  /// # Errors
  /// Rejects incompatible or stale host resources.
  pub fn restore(&self, saved: &Connection) -> io::Result<Host> {
    if saved.version != VERSION || saved.requests == saved.responses {
      return Err(invalid("incompatible PTY host connection"));
    }
    let process = native::duplicate(&self.0, saved.process)?;
    if native::pid(&process)? != saved.pid {
      return Err(invalid("PTY host identity changed"));
    }
    Ok(Host(Arc::new(Channel {
      process,
      control: Mutex::new(Control::Remote {
        requests: native::pipe(&self.0, saved.requests)?,
        responses: native::pipe(&self.0, saved.responses)?,
      }),
      active: AtomicBool::new(false),
    })))
  }

  /// Duplicate the WSL working-directory report without reopening its path.
  ///
  /// # Errors
  /// Rejects missing handles and non-file handles.
  pub fn duplicate_file(&self, handle: usize) -> io::Result<File> {
    native::disk(&self.0, handle)
  }
}

/// Wake an idle synchronous reader during a handoff. A separate acknowledgement
/// is required because the read may have completed concurrently.
pub fn interrupt_read(thread: &OwnedHandle) {
  native::cancel(thread);
}

/// Host-wide monotonic time used for attachment deadlines across processes.
#[must_use]
pub fn uptime_ms() -> u64 {
  native::uptime_ms()
}
