//! Private same-process handoff. The caller has stopped accepting client work
//! and drained the existing connections before staging, and has verified the
//! source image and descriptor set before importing during startup.

use super::{
  NewTerminal, SessionLifecycle, SessionManager, ShellReportTarget, Terminal, TerminalPty,
  TerminalState, UnixChild, UnixPty, UnixReader, UnixWorkers, attach_shell_report_target,
  attachment_checkpoint::AttachmentCheckpoint, checkpoint::CheckpointLimits, deliver_shell_report,
  lock, registry_checkpoint::RegistryCheckpoint, start_session_workers,
};
use crate::shell_reporter::handoff::{ParkedReporter, PreparedReporter, ReporterCheckpoint};
use ctmux_process_info::{Inspector, birth_identity};
use rustix::io::{FdFlags, fcntl_setfd};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) const MAX_CHECKPOINT_BYTES: usize = 256 * 1024 * 1024;
const MAX_TERMINAL_BYTES: usize = 64 * 1024 * 1024;
const COMPACT_MAGIC: &[u8] = b"ctmuxd handoff 2\n";

#[derive(Clone, Copy)]
pub(crate) enum HandoffEncoding {
  Legacy,
  Compact,
}

impl HandoffEncoding {
  const fn version(self) -> u32 {
    match self {
      Self::Legacy => 1,
      Self::Compact => 2,
    }
  }
}

pub(crate) struct StagedHandoff {
  encoding: HandoffEncoding,
  saved: SavedDaemon,
  descriptors: Vec<OwnedFd>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedDaemon {
  version: u32,
  pid: u32,
  registry: RegistryCheckpoint,
  panes: Vec<SavedPane>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPane {
  id: String,
  child_pid: u32,
  child_start_time: u64,
  pty_fd: RawFd,
  pty_name: Vec<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  state: Option<Box<RawValue>>,
  #[serde(skip)]
  compact_state: Vec<u8>,
  attachments: AttachmentCheckpoint,
  reporter: Option<ReporterCheckpoint>,
  #[serde(default, skip_serializing_if = "WorkspaceFlags::is_empty")]
  workspace: WorkspaceFlags,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceFlags {
  recovered: bool,
  closing: bool,
}

impl WorkspaceFlags {
  fn is_empty(&self) -> bool {
    !self.recovered && !self.closing
  }
}

struct PreparedPane {
  creation: NewTerminal,
  state: TerminalState,
  attachments: AttachmentCheckpoint,
  reporter: Option<PreparedReporter>,
  master: UnixPty,
  child: UnixChild,
  inspector: Option<Inspector>,
  workspace: WorkspaceFlags,
}

struct ReadyPane {
  terminal: Arc<Terminal>,
  reader: UnixReader,
  inspector: Option<Inspector>,
  report_target: Arc<Mutex<ShellReportTarget>>,
}

impl SessionManager {
  pub(crate) fn with_staged_handoff<T>(
    &self,
    timeout: Duration,
    encoding: HandoffEncoding,
    cutover: impl FnOnce(&StagedHandoff) -> io::Result<T>,
  ) -> io::Result<T> {
    let start = Instant::now();
    let mut terminals: Vec<_> = try_lock(&self.inner.registry)?
      .terminals
      .values()
      .cloned()
      .collect();
    terminals.sort_by(|left, right| left.id.cmp(&right.id));
    let _writers = terminals
      .iter()
      .map(|terminal| try_lock(&terminal.writer))
      .collect::<io::Result<Vec<_>>>()?;
    let remaining = || timeout.saturating_sub(start.elapsed());
    let _workers = terminals
      .iter()
      .map(|terminal| terminal.workers.park(remaining()))
      .collect::<io::Result<Vec<_>>>()?;
    let reporters = terminals
      .iter()
      .map(|terminal| try_lock(&terminal.shell_reporter))
      .collect::<io::Result<Vec<_>>>()?;
    let reporters_parked = reporters
      .iter()
      .map(|reporter| {
        reporter
          .as_ref()
          .map(|reporter| reporter.park_handoff(remaining()))
          .transpose()
      })
      .collect::<io::Result<Vec<_>>>()?;
    // Park before taking publication gates. An admitted raw byte or shell
    // report has to commit its state and event before it can acknowledge.
    let _publications = terminals
      .iter()
      .map(|terminal| try_lock(&terminal.shell_state_publisher.gate))
      .collect::<io::Result<Vec<_>>>()?;

    let registry = RegistryCheckpoint::capture(self).map_err(io::Error::other)?;
    let mut descriptors = Vec::new();
    let mut panes = Vec::with_capacity(terminals.len());
    let mut remaining_bytes = MAX_CHECKPOINT_BYTES;
    for (terminal, reporter) in terminals.iter().zip(&reporters_parked) {
      if remaining().is_zero() {
        return Err(checkpoint_timeout());
      }
      let pane = SavedPane::capture(
        terminal,
        reporter.as_ref(),
        &mut descriptors,
        pane_limits(
          remaining_bytes.min(MAX_TERMINAL_BYTES),
          registry.journal_capacity_bytes(),
        ),
        encoding,
      )?;
      remaining_bytes -= pane
        .state
        .as_ref()
        .map_or(pane.compact_state.len(), |raw| raw.get().len());
      panes.push(pane);
    }
    let saved = SavedDaemon {
      version: encoding.version(),
      pid: std::process::id(),
      registry,
      panes,
    };
    saved.validate(&[], encoding)?;
    if start.elapsed() >= timeout {
      return Err(checkpoint_timeout());
    }
    cutover(&StagedHandoff {
      encoding,
      saved,
      descriptors,
    })
  }

  pub(crate) fn restore_handoff(
    runtime_directory: PathBuf,
    reader: impl Read,
    reserved_fds: &[RawFd],
  ) -> io::Result<Self> {
    let mut reader = reader.take((MAX_CHECKPOINT_BYTES + 1) as u64);
    let mut first = [0];
    reader.read_exact(&mut first)?;
    if first[0] == COMPACT_MAGIC[0] {
      let mut rest = [0; COMPACT_MAGIC.len() - 1];
      reader.read_exact(&mut rest)?;
      if rest != COMPACT_MAGIC[1..] {
        return Err(invalid("incompatible daemon checkpoint format"));
      }
      let manifest = read_section(&mut reader, MAX_CHECKPOINT_BYTES)?;
      let saved: SavedDaemon = serde_json::from_slice(&manifest).map_err(io::Error::other)?;
      drop(manifest);
      saved.validate(reserved_fds, HandoffEncoding::Compact)?;
      return saved.restore(runtime_directory, HandoffEncoding::Compact, reader);
    }
    let mut bytes = Vec::from(first);
    reader.read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CHECKPOINT_BYTES {
      return Err(invalid("daemon checkpoint byte limit exceeded"));
    }
    let saved: SavedDaemon = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    drop(bytes);
    saved.validate(reserved_fds, HandoffEncoding::Legacy)?;
    saved.restore(
      runtime_directory,
      HandoffEncoding::Legacy,
      io::empty().take(1),
    )
  }
}

fn checkpoint_timeout() -> io::Error {
  io::Error::new(
    io::ErrorKind::TimedOut,
    "ctmuxd handoff checkpoint exceeded its deadline",
  )
}

impl StagedHandoff {
  pub(crate) fn write_checkpoint(&self, writer: impl Write) -> io::Result<()> {
    let mut out = BoundedWriter {
      writer,
      remaining: MAX_CHECKPOINT_BYTES,
    };
    if matches!(self.encoding, HandoffEncoding::Legacy) {
      return serde_json::to_writer(out, &self.saved).map_err(io::Error::other);
    }
    out.write_all(COMPACT_MAGIC)?;
    let mut manifest = BoundedWriter {
      writer: Vec::new(),
      remaining: out.remaining,
    };
    serde_json::to_writer(&mut manifest, &self.saved).map_err(io::Error::other)?;
    write_section(&mut out, &manifest.writer)?;
    for pane in &self.saved.panes {
      write_section(&mut out, &pane.compact_state)?;
    }
    Ok(())
  }

  /// Call immediately before exec. The owned duplicates close when exec
  /// returns an error, while the original daemon keeps its descriptor set.
  pub(crate) fn enable_inheritance(&self) -> io::Result<()> {
    for fd in &self.descriptors {
      fcntl_setfd(fd, FdFlags::empty())?;
    }
    Ok(())
  }
}

impl SavedDaemon {
  fn validate(&self, reserved_fds: &[RawFd], encoding: HandoffEncoding) -> io::Result<()> {
    if self.version != encoding.version() || self.pid != std::process::id() {
      return Err(invalid("incompatible daemon checkpoint version or PID"));
    }
    self.registry.validate().map_err(io::Error::other)?;
    let mut ids: HashSet<_> = self.registry.terminal_ids().collect();
    let mut fds: HashSet<_> = reserved_fds.iter().copied().collect();
    if fds.len() != reserved_fds.len() || fds.iter().any(|&fd| fd < 3) {
      return Err(invalid("invalid reserved descriptor set"));
    }
    let mut children = HashSet::new();
    let mut attachments = HashMap::new();
    for pane in &self.panes {
      if !ids.remove(pane.id.as_str())
        || pane.child_pid == 0
        || !children.insert(pane.child_pid)
        || pane.pty_fd < 3
        || !fds.insert(pane.pty_fd)
        || pane.pty_name.is_empty()
        || pane.pty_name.contains(&0)
        || match (&pane.state, encoding) {
          (Some(state), HandoffEncoding::Legacy) => state.get().len() > MAX_TERMINAL_BYTES,
          (None, HandoffEncoding::Compact) => false,
          _ => true,
        }
      {
        return Err(invalid("invalid terminal handoff entry"));
      }
      if let Some(reporter) = &pane.reporter {
        reporter.validate()?;
        if !fds.insert(reporter.inherited_fd()) {
          return Err(invalid("repeated shell reporter descriptor"));
        }
      }
      pane.attachments.validate().map_err(io::Error::other)?;
      for attachment in pane.attachments.attachment_ids() {
        if attachments.insert(attachment, pane.id.as_str()).is_some() {
          return Err(invalid("repeated attachment identity"));
        }
      }
    }
    if !ids.is_empty() {
      return Err(invalid("missing terminal handoff entries"));
    }
    self
      .registry
      .validate_layout_lease_owners(|id| attachments.get(id).copied())
      .map_err(io::Error::other)?;
    Ok(())
  }

  fn restore(
    self,
    directory: PathBuf,
    encoding: HandoffEncoding,
    mut reader: io::Take<impl Read>,
  ) -> io::Result<SessionManager> {
    let inherited = self
      .panes
      .iter()
      .flat_map(|pane| {
        std::iter::once(pane.pty_fd)
          .chain(pane.reporter.as_ref().map(ReporterCheckpoint::inherited_fd))
      })
      .collect::<Vec<_>>();
    let mut prepared = Vec::with_capacity(self.panes.len());
    for pane in self.panes {
      let pane = pane.prepare(&self.registry, &directory, encoding, &mut reader)?;
      prepared.push(pane);
    }
    if reader.limit() == 0 || reader.read(&mut [0])? != 0 {
      return Err(invalid("trailing daemon handoff data"));
    }
    // Close the original slots after every resource has been verified through
    // a close-on-exec copy. Validation never reuses a source descriptor number.
    for fd in inherited {
      nix::unistd::close(fd).map_err(io::Error::from)?;
    }
    let manager = self
      .registry
      .new_manager(directory)
      .map_err(io::Error::other)?;
    let mut workers = Vec::with_capacity(prepared.len());
    let mut terminals = HashMap::with_capacity(prepared.len());
    let mut expired = HashSet::new();
    for pane in prepared {
      let ready = pane.activate(&manager, &mut expired)?;
      terminals.insert(ready.terminal.id.clone(), Arc::clone(&ready.terminal));
      workers.push(ready);
    }
    self
      .registry
      .install(&manager, terminals, &expired)
      .map_err(io::Error::other)?;
    let mut report_targets = Vec::with_capacity(workers.len());
    for ReadyPane {
      terminal,
      reader,
      inspector,
      report_target,
    } in workers
    {
      terminal.rearm_attachment_deadlines();
      if let (Some(monitor), Some(inspector)) = (&manager.inner.process_monitor, inspector) {
        monitor.register(inspector, &terminal);
      }
      start_session_workers(reader, &terminal, &manager.inner).map_err(io::Error::other)?;
      report_targets.push((terminal, report_target));
    }
    for (terminal, target) in report_targets {
      let running = *lock(&terminal.lifecycle) == SessionLifecycle::Running;
      if running {
        attach_shell_report_target(&target, &terminal);
      }
    }
    Ok(manager)
  }
}

impl SavedPane {
  fn capture(
    terminal: &Terminal,
    reporter: Option<&ParkedReporter<'_>>,
    descriptors: &mut Vec<OwnedFd>,
    limits: CheckpointLimits,
    encoding: HandoffEncoding,
  ) -> io::Result<Self> {
    let child_pid = terminal.child.pid();
    let child_start_time = birth_identity(child_pid)?.start_time;
    let (pty_fd, pty_name) = {
      let master = lock(&terminal.master);
      let master = master
        .as_ref()
        .ok_or_else(|| invalid("terminal PTY is closed"))?;
      (master.stage_for_exec()?, master.slave_name()?)
    };
    let (state, compact_state) = {
      let terminal_state = lock(&terminal.state);
      match encoding {
        HandoffEncoding::Legacy => (
          Some(stage_legacy_terminal(&terminal_state, limits)?),
          vec![],
        ),
        HandoffEncoding::Compact => (
          None,
          terminal_state
            .encode_compact_runtime_checkpoint(limits)
            .map_err(io::Error::other)?,
        ),
      }
    };
    let saved = Self {
      id: terminal.id.clone(),
      child_pid,
      child_start_time,
      pty_fd: pty_fd.as_raw_fd(),
      pty_name,
      state,
      compact_state,
      attachments: AttachmentCheckpoint::capture(terminal).map_err(io::Error::other)?,
      reporter: reporter
        .map(|reporter| {
          let (fd, snapshot) = reporter.checkpoint()?;
          descriptors.push(fd);
          Ok::<_, io::Error>(snapshot)
        })
        .transpose()?,
      workspace: WorkspaceFlags {
        recovered: terminal.requires_fresh_workspace_attach(),
        closing: terminal.workspace_closed.load(Ordering::Acquire),
      },
    };
    descriptors.push(pty_fd);
    Ok(saved)
  }

  fn prepare(
    self,
    registry: &RegistryCheckpoint,
    directory: &Path,
    encoding: HandoffEncoding,
    reader: impl Read,
  ) -> io::Result<PreparedPane> {
    let limits = pane_limits(MAX_TERMINAL_BYTES, registry.journal_capacity_bytes());
    let state = match encoding {
      HandoffEncoding::Legacy => {
        let state = self
          .state
          .as_ref()
          .ok_or_else(|| invalid("missing legacy pane state"))?;
        TerminalState::decode_runtime_checkpoint(state.get().as_bytes(), limits)
      }
      HandoffEncoding::Compact => {
        let bytes = read_section(reader, limits.max_encoded_bytes)?;
        TerminalState::decode_compact_runtime_checkpoint(&bytes, limits)
      }
    }
    .map_err(io::Error::other)?;
    if birth_identity(self.child_pid)?.start_time != self.child_start_time {
      return Err(invalid("terminal child birth identity changed across exec"));
    }
    let child = UnixChild::new(self.child_pid)?;
    let inspector = Inspector::new(self.child_pid).ok();
    let master = UnixPty::duplicate_inherited(self.pty_fd)?;
    if master.slave_name()? != self.pty_name {
      return Err(invalid("inherited PTY does not belong to the saved pane"));
    }
    // The kernel keeps the actual size with the inherited PTY. A job may
    // change it with stty independently of ctmuxd's parser and layout state.
    let reporter = self
      .reporter
      .map(|reporter| reporter.prepare(directory))
      .transpose()?;
    Ok(PreparedPane {
      creation: registry
        .terminal_creation(&self.id, inspector.is_some())
        .map_err(io::Error::other)?,
      state,
      attachments: self.attachments,
      reporter,
      master,
      child,
      inspector,
      workspace: self.workspace,
    })
  }
}

fn pane_limits(max_encoded_bytes: usize, max_journal_bytes: usize) -> CheckpointLimits {
  CheckpointLimits {
    max_encoded_bytes,
    max_journal_bytes,
    vt: avt::StateLimits::default(),
  }
}

fn stage_legacy_terminal(
  state: &TerminalState,
  limits: CheckpointLimits,
) -> io::Result<Box<RawValue>> {
  let bytes = state
    .encode_runtime_checkpoint(limits.max_encoded_bytes)
    .map_err(io::Error::other)?;
  // Verify the successor can restore this state while the old owner can abort.
  TerminalState::decode_runtime_checkpoint(&bytes, limits).map_err(io::Error::other)?;
  RawValue::from_string(String::from_utf8(bytes).map_err(io::Error::other)?)
    .map_err(io::Error::other)
}

fn read_section(mut reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
  let mut header = [0; 4];
  reader.read_exact(&mut header)?;
  let size = u32::from_be_bytes(header) as usize;
  if !(1..=limit).contains(&size) {
    return Err(invalid("invalid daemon handoff section length"));
  }
  let mut section = Vec::new();
  reader.take(size as u64).read_to_end(&mut section)?;
  if section.len() != size {
    return Err(invalid("truncated daemon handoff section"));
  }
  Ok(section)
}

fn write_section(mut writer: impl Write, bytes: &[u8]) -> io::Result<()> {
  let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
  writer.write_all(&size.to_be_bytes())?;
  writer.write_all(bytes)
}

impl PreparedPane {
  fn activate(
    self,
    manager: &SessionManager,
    expired: &mut HashSet<String>,
  ) -> io::Result<ReadyPane> {
    let writer = Box::new(self.master.try_clone_writer()?);
    let (workers, reader) = UnixWorkers::new(self.master.try_clone_reader()?)?;
    let report_target = Arc::new(Mutex::new(ShellReportTarget::default()));
    let shell_reporter = self
      .reporter
      .map(|reporter| {
        let target = Arc::clone(&report_target);
        reporter.start(move |report| deliver_shell_report(&target, report))
      })
      .transpose()
      .map_err(io::Error::other)?;
    let terminal = Arc::new(Terminal::new(
      &manager.inner,
      self.creation,
      self.state,
      TerminalPty {
        master: self.master,
        writer,
        child: self.child,
        workers,
        shell_reporter,
      },
    ));
    terminal
      .workspace_recovered
      .store(self.workspace.recovered, Ordering::Release);
    terminal
      .workspace_closed
      .store(self.workspace.closing, Ordering::Release);
    expired.extend(
      self
        .attachments
        .restore(&terminal)
        .map_err(io::Error::other)?,
    );
    Ok(ReadyPane {
      terminal,
      reader,
      inspector: self.inspector,
      report_target,
    })
  }
}

fn try_lock<T>(mutex: &Mutex<T>) -> io::Result<MutexGuard<'_, T>> {
  mutex.try_lock().map_err(|_| {
    io::Error::new(
      io::ErrorKind::WouldBlock,
      "terminal mutation is still active",
    )
  })
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

struct BoundedWriter<W> {
  writer: W,
  remaining: usize,
}

impl<W: Write> Write for BoundedWriter<W> {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    if bytes.len() > self.remaining {
      return Err(invalid("daemon checkpoint byte limit exceeded"));
    }
    let written = self.writer.write(bytes)?;
    self.remaining -= written;
    Ok(written)
  }

  fn flush(&mut self) -> io::Result<()> {
    self.writer.flush()
  }
}

#[test]
fn capture_refuses_a_running_pane_outside_the_successor_geometry_limit() {
  let limits = pane_limits(MAX_TERMINAL_BYTES, 32 * 1024);
  let columns = u16::try_from(limits.vt.max_cols + 1).unwrap();
  let state = TerminalState::new(
    ctmux_proto::TerminalSize {
      columns,
      rows: 1,
      ..ctmux_proto::TerminalSize::default()
    },
    limits.max_journal_bytes,
    32 * 1024,
  );
  assert!(
    state
      .encode_runtime_checkpoint(limits.max_encoded_bytes)
      .is_ok()
  );
  assert!(stage_legacy_terminal(&state, limits).is_err());
  assert!(state.encode_compact_runtime_checkpoint(limits).is_err());
}

#[test]
fn stage_keeps_the_legacy_pane_representation() {
  let limits = pane_limits(64 * 1024, 32 * 1024);
  let mut state = TerminalState::new(
    ctmux_proto::TerminalSize {
      columns: 20,
      rows: 3,
      ..ctmux_proto::TerminalSize::default()
    },
    limits.max_journal_bytes,
    32 * 1024,
  );
  state.append_output(b"old\r\n\x1b[31mnew\r\nmore\r\nlast", 1);
  let expected = state
    .encode_runtime_checkpoint(limits.max_encoded_bytes)
    .unwrap();
  assert_eq!(
    stage_legacy_terminal(&state, limits)
      .unwrap()
      .get()
      .as_bytes(),
    expected
  );
}

#[test]
fn compact_sections_consume_only_their_declared_bytes() {
  let mut bytes = Vec::new();
  write_section(&mut bytes, b"first").unwrap();
  write_section(&mut bytes, b"next").unwrap();
  let mut reader = bytes.as_slice();
  assert_eq!(read_section(&mut reader, 5).unwrap(), b"first");
  assert_eq!(read_section(&mut reader, 4).unwrap(), b"next");
  assert_eq!(reader, b"");
  assert!(read_section(bytes.as_slice(), 4).is_err());
  assert!(read_section(&bytes[..8], 5).is_err());
}
