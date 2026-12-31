//! The old daemon keeps every original handle and all readers parked
//! throughout staging. The successor opens only passive duplicates until
//! commit. Neither side replays the `ConPTY` startup handshake.
use super::{
  SessionManager, Terminal, TerminalPty, TerminalState, WindowsWorkers,
  attachment_checkpoint::AttachmentCheckpoint,
  lock,
  registry_checkpoint::RegistryCheckpoint,
  start_session_workers,
  transfer::{
    BoundedWriter, MAX_CHECKPOINT_BYTES, MAX_TERMINAL_BYTES, checkpoint_timeout, invalid,
    pane_limits, read_section, try_lock, write_section,
  },
  wsl,
};
use ctmux_pty_host::{Connection, Host, Pane, Sender, Slot};
use serde::{Deserialize, Serialize};
use std::{
  collections::{HashMap, HashSet},
  io::{self, Read, Write},
  path::PathBuf,
  sync::{Arc, atomic::Ordering},
  time::Instant,
};

/// Only the packaged daemon (or an explicitly opted-in launcher) accepts
/// --internal-pty-host. Library callers may be running inside any executable.
#[derive(Default)]
pub(super) enum WindowsHost {
  #[default]
  Embedded,
  Standalone(Option<Host>),
}

impl WindowsHost {
  pub(super) fn controller(&mut self) -> io::Result<Host> {
    match self {
      Self::Embedded => Host::embedded(),
      Self::Standalone(Some(host)) => Ok(host.clone()),
      Self::Standalone(slot @ None) => {
        let host = Host::start(&std::env::current_exe()?)?;
        *slot = Some(host.clone());
        Ok(host)
      }
    }
  }

  fn checkpoint(&self) -> io::Result<Option<Connection>> {
    let Self::Standalone(host) = self else {
      return Err(invalid("cannot replace an embedded daemon"));
    };
    host.as_ref().map(Host::checkpoint).transpose()
  }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSessions {
  registry: RegistryCheckpoint,
  host: Option<Connection>,
  panes: Vec<SavedPane>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPane {
  id: String,
  slot: Slot,
  wsl_profile: bool,
  wsl_report: Option<usize>,
  attachments: AttachmentCheckpoint,
  workspace_recovered: bool,
  workspace_closed: bool,
  #[serde(skip)]
  state: Vec<u8>,
}

pub(crate) struct StagedHandoff(SavedSessions);

impl StagedHandoff {
  pub(crate) fn write(self, writer: impl Write) -> io::Result<()> {
    let mut output = BoundedWriter {
      writer,
      remaining: MAX_CHECKPOINT_BYTES,
    };
    let mut manifest = BoundedWriter {
      writer: Vec::new(),
      remaining: output.remaining,
    };
    serde_json::to_writer(&mut manifest, &self.0)?;
    write_section(&mut output, &manifest.writer)?;
    for pane in self.0.panes {
      write_section(&mut output, &pane.state)?;
    }
    output.flush()
  }
}

impl SessionManager {
  pub(crate) fn enable_windows_handoff(&self) {
    *lock(&self.inner.host) = WindowsHost::Standalone(None);
  }

  pub(crate) fn supports_windows_handoff(&self) -> bool {
    matches!(*lock(&self.inner.host), WindowsHost::Standalone(_))
  }

  pub(crate) fn with_windows_handoff<T>(
    &self,
    deadline: Instant,
    cutover: impl FnOnce(StagedHandoff) -> io::Result<T>,
  ) -> io::Result<T> {
    let mut terminals = try_lock(&self.inner.registry)?
      .terminals
      .values()
      .cloned()
      .collect::<Vec<_>>();
    terminals.sort_by(|a, b| a.id.cmp(&b.id));
    let _workers = terminals
      .iter()
      .map(|terminal| terminal.workers.park(deadline))
      .collect::<io::Result<Vec<_>>>()?;
    let _writers = terminals
      .iter()
      .map(|terminal| try_lock(&terminal.writer))
      .collect::<io::Result<Vec<_>>>()?;
    let _publications = terminals
      .iter()
      .map(|terminal| try_lock(&terminal.shell_state_publisher.gate))
      .collect::<io::Result<Vec<_>>>()?;

    let registry = RegistryCheckpoint::capture(self).map_err(io::Error::other)?;
    let host = try_lock(&self.inner.host)?.checkpoint()?;
    let mut remaining = MAX_CHECKPOINT_BYTES;
    let mut panes = Vec::with_capacity(terminals.len());
    for terminal in &terminals {
      if Instant::now() >= deadline {
        return Err(checkpoint_timeout());
      }
      if terminal.pending_replies.load(Ordering::Acquire) != 0 {
        return Err(io::Error::other("terminal status reply is pending"));
      }
      let slot = try_lock(&terminal.master)?
        .as_ref()
        .ok_or_else(|| invalid("console is closing"))?
        .checkpoint();
      let limits = pane_limits(
        remaining.min(MAX_TERMINAL_BYTES),
        registry.journal_capacity_bytes(),
      );
      let state = try_lock(&terminal.state)?
        .encode_compact_runtime_checkpoint(limits)
        .map_err(io::Error::other)?;
      remaining -= state.len();
      panes.push(SavedPane {
        id: terminal.id.clone(),
        slot,
        wsl_profile: terminal.wsl_profile,
        wsl_report: terminal
          .wsl_inspector
          .as_ref()
          .map(wsl::Inspector::checkpoint),
        attachments: AttachmentCheckpoint::capture(terminal).map_err(io::Error::other)?,
        workspace_recovered: terminal.requires_fresh_workspace_attach(),
        workspace_closed: terminal.workspace_closed.load(Ordering::Acquire),
        state,
      });
    }
    let saved = SavedSessions {
      registry,
      host,
      panes,
    };
    saved.validate()?;
    if Instant::now() >= deadline {
      return Err(checkpoint_timeout());
    }
    cutover(StagedHandoff(saved))
  }

  pub(crate) fn stage_windows_successor(
    socket: PathBuf,
    sender: &Sender,
    reader: impl Read,
  ) -> io::Result<Self> {
    let mut reader = reader.take(MAX_CHECKPOINT_BYTES as u64);
    let manifest = read_section(&mut reader, MAX_CHECKPOINT_BYTES)?;
    let saved: SavedSessions = serde_json::from_slice(&manifest)?;
    drop(manifest);
    saved.validate()?;
    let manager = saved
      .registry
      .new_manager(socket)
      .map_err(io::Error::other)?;
    let host = saved
      .host
      .as_ref()
      .map(|connection| sender.restore(connection))
      .transpose()?;
    let limits = pane_limits(MAX_TERMINAL_BYTES, saved.registry.journal_capacity_bytes());
    let mut prepared = Vec::with_capacity(saved.panes.len());
    let mut terminals = HashMap::new();
    let mut expired = HashSet::new();
    for pane in saved.panes {
      let state = read_section(&mut reader, MAX_TERMINAL_BYTES)?;
      let state = TerminalState::decode_compact_runtime_checkpoint(&state, limits)
        .map_err(io::Error::other)?;
      let Pane {
        master,
        reader,
        writer,
        child,
      } = host
        .as_ref()
        .ok_or_else(|| invalid("missing PTY host"))?
        .acquire(pane.slot)?;
      let wsl_inspector = pane
        .wsl_report
        .map(|value| sender.duplicate_file(value).map(wsl::Inspector::restore))
        .transpose()?;
      let creation = saved
        .registry
        .terminal_creation(&pane.id, wsl_inspector.is_some())
        .map_err(io::Error::other)?;
      let terminal = Arc::new(Terminal::new(
        &manager.inner,
        creation,
        state,
        TerminalPty {
          master,
          writer: Box::new(writer),
          workers: WindowsWorkers::staged(),
          wsl_inspector,
        },
        pane.wsl_profile,
      ));
      terminal
        .workspace_recovered
        .store(pane.workspace_recovered, Ordering::Release);
      terminal
        .workspace_closed
        .store(pane.workspace_closed, Ordering::Release);
      expired.extend(
        pane
          .attachments
          .restore(&terminal)
          .map_err(io::Error::other)?,
      );
      terminals.insert(pane.id, Arc::clone(&terminal));
      prepared.push((terminal, child, reader));
    }
    saved
      .registry
      .install(&manager, terminals, &expired)
      .map_err(io::Error::other)?;
    *lock(&manager.inner.host) = WindowsHost::Standalone(host);
    for (terminal, child, reader) in prepared {
      start_session_workers(child, Box::new(reader), &terminal, &manager.inner)
        .map_err(io::Error::other)?;
    }
    Ok(manager)
  }

  pub(crate) fn activate_windows_successor(&self) {
    if let WindowsHost::Standalone(Some(host)) = &*lock(&self.inner.host) {
      host.activate();
    }
    let terminals = lock(&self.inner.registry)
      .terminals
      .values()
      .cloned()
      .collect::<Vec<_>>();
    for terminal in terminals {
      terminal.rearm_attachment_deadlines();
      if let (Some(monitor), Some(inspector)) =
        (&self.inner.process_monitor, &terminal.wsl_inspector)
      {
        monitor.register(inspector.clone(), &terminal);
      }
      terminal.workers.resume();
    }
  }
}

impl SavedSessions {
  fn validate(&self) -> io::Result<()> {
    self.registry.validate().map_err(io::Error::other)?;
    let mut ids = self.registry.terminal_ids().collect::<HashSet<_>>();
    let mut slots = HashSet::new();
    let mut attachments = HashMap::new();
    for pane in &self.panes {
      if self.host.is_none() || !ids.remove(pane.id.as_str()) || !slots.insert(pane.slot.id()) {
        return Err(invalid("unknown or repeated console in handoff"));
      }
      pane.attachments.validate().map_err(io::Error::other)?;
      for id in pane.attachments.attachment_ids() {
        if attachments.insert(id, pane.id.as_str()).is_some() {
          return Err(invalid("repeated attachment in handoff"));
        }
      }
    }
    if !ids.is_empty() {
      return Err(invalid("missing console in handoff"));
    }
    self
      .registry
      .validate_layout_lease_owners(|id| attachments.get(id).copied())
      .map_err(io::Error::other)
  }
}
