use super::{
  MAX_COMMAND_LINE_BYTES, MAX_FIELD_BYTES, MAX_RECORD_BYTES, REPORT_FIELD_COUNT, RecordParser,
  ReportDispatcher, ShellReport, ShellReporter, ShellReporterError, lock, open_fifo,
};
use crate::session::unix_workers::ParkedWorkers;
use crate::unix_fd::duplicate;
use rustix::fs::{OFlags, fcntl_getfl};
use rustix::io::fcntl_dupfd_cloexec;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

pub(crate) struct ParkedReporter<'a> {
  reporter: &'a ShellReporter,
  _delivery: ParkedDelivery<'a>,
  _reader: ParkedWorkers<'a>,
}

struct ParkedDelivery<'a>(&'a ReportDispatcher);

impl Drop for ParkedDelivery<'_> {
  fn drop(&mut self) {
    lock(&self.0.state).paused = false;
    self.0.changed.notify_all();
  }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReporterCheckpoint {
  name: String,
  inherited_fd: RawFd,
  parser: RecordParser,
  pending_report: Option<ShellReport>,
}

pub(crate) struct PreparedReporter {
  path: PathBuf,
  keepalive: File,
  reader: File,
  saved: ReporterCheckpoint,
}

impl ShellReporter {
  pub(crate) fn park_handoff(&self, timeout: Duration) -> io::Result<ParkedReporter<'_>> {
    let start = Instant::now();
    let reader = self.reader_workers.park(timeout)?;
    let delivery = self
      .dispatcher
      .park(timeout.saturating_sub(start.elapsed()))?;
    Ok(ParkedReporter {
      reporter: self,
      _delivery: delivery,
      _reader: reader,
    })
  }
}

impl ReportDispatcher {
  fn park(&self, timeout: Duration) -> io::Result<ParkedDelivery<'_>> {
    let mut state = lock(&self.state);
    if state.stopped || state.paused {
      return Err(invalid(
        "shell report delivery is already parked or stopped",
      ));
    }
    state.paused = true;
    let paused = ParkedDelivery(self);
    let (state, _) = self
      .changed
      .wait_timeout_while(state, timeout, |state| state.delivering && !state.stopped)
      .unwrap_or_else(PoisonError::into_inner);
    let parked = !state.delivering && !state.stopped;
    drop(state);
    if !parked {
      return Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "shell report delivery did not park",
      ));
    }
    Ok(paused)
  }
}

impl ParkedReporter<'_> {
  pub(crate) fn checkpoint(&self) -> io::Result<(OwnedFd, ReporterCheckpoint)> {
    let reporter = self.reporter;
    let keepalive = reporter
      .keepalive
      .as_ref()
      .ok_or_else(|| invalid("shell reporter is closed"))?;
    let name = reporter
      .path
      .file_name()
      .and_then(|name| name.to_str())
      .ok_or_else(|| invalid("invalid shell reporter name"))?;
    verify_endpoint(keepalive, &reporter.path)?;
    let fd = fcntl_dupfd_cloexec(keepalive, 3)?;
    let saved = ReporterCheckpoint {
      name: name.to_owned(),
      inherited_fd: fd.as_raw_fd(),
      parser: lock(&reporter.parser).clone(),
      pending_report: lock(&reporter.dispatcher.state).pending_report.clone(),
    };
    saved.validate()?;
    Ok((fd, saved))
  }
}

impl ReporterCheckpoint {
  pub(crate) fn inherited_fd(&self) -> RawFd {
    self.inherited_fd
  }

  pub(crate) fn validate(&self) -> io::Result<()> {
    let id = self
      .name
      .strip_prefix("ctmux-shell-")
      .and_then(|name| name.strip_suffix(".fifo"));
    if self.inherited_fd < 3
      || !id.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id))
      || !self.parser.valid_checkpoint()
    {
      return Err(invalid("invalid shell reporter checkpoint"));
    }
    if let Some(report) = &self.pending_report
      && (report
        .cwd
        .as_ref()
        .is_some_and(|cwd| cwd.len() > MAX_FIELD_BYTES || cwd.contains('\0'))
        || report.current_command_line.as_ref().is_some_and(|line| {
          line.text.len() > MAX_COMMAND_LINE_BYTES
            || line.text.contains('\0')
            || !line.has_valid_cursor()
        })
        || report
          .running_command
          .as_deref()
          .is_some_and(|command| !ctmux_proto::is_valid_running_command(command))
        || (report.current_command_line.is_some() && report.running_command.is_some()))
    {
      return Err(invalid("invalid pending shell report"));
    }
    Ok(())
  }

  pub(crate) fn prepare(self, directory: &Path) -> io::Result<PreparedReporter> {
    self.validate()?;
    let path = directory.join(&self.name);
    let keepalive = duplicate(self.inherited_fd)?;
    let identity = verify_endpoint(&keepalive, &path)?;
    let reader = open_fifo(&path, OFlags::RDONLY)?;
    let reader_meta = reader.metadata()?;
    if identity != (reader_meta.dev(), reader_meta.ino()) {
      return Err(invalid("shell reporter path changed across exec"));
    }
    Ok(PreparedReporter {
      path,
      keepalive,
      reader,
      saved: self,
    })
  }
}

fn verify_endpoint(keepalive: &File, path: &Path) -> io::Result<(u64, u64)> {
  let file = keepalive.metadata()?;
  let entry = std::fs::symlink_metadata(path)?;
  let flags = fcntl_getfl(keepalive)?;
  let identity = (file.dev(), file.ino());
  if !file.file_type().is_fifo()
    || (entry.dev(), entry.ino()) != identity
    || file.mode() & 0o777 != 0o600
    || file.uid() != rustix::process::geteuid().as_raw()
    || flags.intersection(OFlags::ACCMODE) != OFlags::RDWR
    || !flags.contains(OFlags::NONBLOCK)
  {
    return Err(invalid("invalid shell reporter descriptor or path"));
  }
  Ok(identity)
}

impl PreparedReporter {
  pub(crate) fn start(
    self,
    on_report: impl FnMut(ShellReport) + Send + 'static,
  ) -> Result<ShellReporter, ShellReporterError> {
    ShellReporter::launch(
      self.path,
      self.keepalive,
      self.reader,
      self.saved.parser,
      self.saved.pending_report,
      on_report,
    )
  }
}

impl RecordParser {
  fn valid_checkpoint(&self) -> bool {
    self.fields.len() < REPORT_FIELD_COUNT
      && self
        .fields
        .iter()
        .chain(std::iter::once(&self.field))
        .all(|field| field.len() <= MAX_FIELD_BYTES && !field.contains(&0))
      && self.record_bytes == self.fields.iter().map(Vec::len).sum::<usize>() + self.field.len()
      && self.record_bytes <= MAX_RECORD_BYTES
      && self.discard_delimiters_remaining.is_none_or(|remaining| {
        (1..=REPORT_FIELD_COUNT).contains(&remaining)
          && self.fields.is_empty()
          && self.field.is_empty()
      })
  }
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

#[test]
fn restores_a_partial_record_and_bytes_queued_in_the_original_fifo() {
  use std::fs::{self, OpenOptions};
  use std::io::Write as _;
  use std::os::unix::fs::DirBuilderExt as _;
  use std::sync::mpsc;
  use std::thread;

  struct Scratch(PathBuf);
  impl Drop for Scratch {
    fn drop(&mut self) {
      let _removed = fs::remove_dir_all(&self.0);
    }
  }
  let directory = std::env::temp_dir().join(format!("ctmux-fifo-{}", uuid::Uuid::new_v4()));
  fs::DirBuilder::new()
    .mode(0o700)
    .create(&directory)
    .unwrap();
  let scratch = Scratch(directory);
  let source = ShellReporter::new(&scratch.0, |_| {}).unwrap();
  let mut input = OpenOptions::new().write(true).open(source.path()).unwrap();
  input
    .write_all(b"ctmux-shell-v2\0zsh\x001\0cwd,prompt_phase,running_command\0/tmp/example\0running\x001\0ech")
    .unwrap();
  let timeout = Duration::from_secs(3);
  let start = Instant::now();
  while lock(&source.parser).field != b"ech" {
    assert!(
      start.elapsed() < timeout,
      "report reader did not consume the prefix"
    );
    thread::sleep(Duration::from_millis(1));
  }

  let paused = source.park_handoff(timeout).unwrap();
  let (fd, saved) = paused.checkpoint().unwrap();
  assert_eq!(fd.as_raw_fd(), saved.inherited_fd());
  input.write_all(b"o continued\0\0").unwrap();
  let (send, receive) = mpsc::channel();
  let restored = saved
    .prepare(&scratch.0)
    .unwrap()
    .start(move |report| {
      let _sent = send.send(report);
    })
    .unwrap();
  drop(fd);
  let report = receive.recv_timeout(timeout).unwrap();
  assert_eq!(report.running_command.as_deref(), Some("echo continued"));
  assert_eq!(report.cwd.as_deref(), Some("/tmp/example"));
  drop(input);
  drop(restored);
  drop(paused);
}
