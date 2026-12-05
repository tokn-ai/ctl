//! Local recovery history. Persist only typed metadata and known failure categories.
use crate::stats::Connection;
use ctream_proto::{CaptureScope, CaptureSystem, Target};
use serde::Serialize;
use std::{
  fs::{self, DirBuilder, File, OpenOptions},
  io::{self, Read, Seek, SeekFrom, Write},
  path::{Path, PathBuf},
  sync::{OnceLock, mpsc},
  thread,
  time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const SEGMENT_BYTES: u64 = 1024 * 1024;
const QUEUE_CAPACITY: usize = 128;

pub(super) fn path() -> Option<PathBuf> {
  let state = dirs::state_dir().or_else(dirs::data_local_dir)?;
  Some(state.join("ctream").join("preview").join("streams.jsonl"))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Event {
  Attempt,
  Opened,
  OpenFailed,
  ReadFailed,
  Eof,
  Stalled,
  RetryScheduled,
  Recovered,
  WindowGone,
  FirstFrame,
  Cancelled,
}

#[derive(Clone, Serialize)]
pub(super) struct StreamLog {
  stream_id: String,
  target: CaptureSystem,
  scope: CaptureScope,
  connection: &'static str,
  requested_driver: &'static str,
  #[serde(skip_serializing_if = "Option::is_none")]
  driver: Option<&'static str>,
}

impl StreamLog {
  pub(super) fn new(
    target: Target,
    window: bool,
    driver: &str,
    connection: Option<&Connection>,
  ) -> Self {
    Self {
      stream_id: Uuid::new_v4().to_string(),
      target: target.system(),
      scope: if window {
        CaptureScope::Window
      } else {
        CaptureScope::Display
      },
      connection: match connection {
        Some(Connection::Local) => "local",
        Some(Connection::Ssh(_)) => "ssh",
        None => "unknown",
      },
      requested_driver: driver_name(driver),
      driver: None,
    }
  }

  pub(super) fn with_driver(&mut self, driver: Option<&str>) {
    self.driver = driver.map(driver_name);
  }

  pub(super) fn record(&self, event: Event, attempt: u32, elapsed: Duration) {
    self.write(event, attempt, elapsed, None);
  }

  pub(super) fn failure(&self, event: Event, attempt: u32, elapsed: Duration, error: &io::Error) {
    self.write(event, attempt, elapsed, Some(Failure::from_error(error)));
  }

  fn write(&self, event: Event, attempt: u32, elapsed: Duration, failure: Option<Failure>) {
    // Headless preview tests exercise the real viewer without touching user history.
    if cfg!(test) {
      return;
    }
    let timestamp_ms = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default()
      .as_millis();
    if let Some(writer) = WRITER.get_or_init(start_writer) {
      let _ = writer.try_send(Entry::Record(Box::new(Record {
        timestamp_ms,
        event,
        attempt,
        elapsed_ms: elapsed.as_millis(),
        stream: self.clone(),
        failure,
      })));
    }
  }
}

fn driver_name(driver: &str) -> &'static str {
  // The protocol permits custom driver IDs. Only persist shipped identifiers.
  match driver {
    "auto" => "auto",
    "linux.x11.ffmpeg" => "linux.x11.ffmpeg",
    "linux.x11.composite" => "linux.x11.composite",
    "linux.wayland.grim" => "linux.wayland.grim",
    "linux.wayland.image_copy" => "linux.wayland.image_copy",
    "macos.screencapturekit" => "macos.screencapturekit",
    "windows.dxgi" => "windows.dxgi",
    "windows.wgc" => "windows.wgc",
    _ => "custom",
  }
}

#[derive(Serialize)]
struct Record {
  timestamp_ms: u128,
  event: Event,
  attempt: u32,
  elapsed_ms: u128,
  #[serde(flatten)]
  stream: StreamLog,
  #[serde(skip_serializing_if = "Option::is_none")]
  failure: Option<Failure>,
}

#[derive(Serialize)]
struct Failure {
  category: &'static str,
  io_kind: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  os_error: Option<i32>,
  #[serde(skip_serializing_if = "Option::is_none")]
  process_exit: Option<ProcessExit>,
  #[serde(skip_serializing_if = "Option::is_none")]
  backend_exit: Option<ProcessExit>,
}

impl Failure {
  fn from_error(error: &io::Error) -> Self {
    let message = error.to_string();
    let process_exit = ProcessExit::parse(&message);
    let backend_exit = message
      .split_once("capture backend exited with ")
      .map(|(_, status)| ProcessExit::from_status("capture_backend", status));
    let text = message.to_ascii_lowercase();
    let keepalive_expired = text
      .lines()
      .any(|line| line.starts_with("timeout, server ") && line.ends_with(" not responding."));
    let category = [
      (
        "compositor denied the window list",
        "wayland_window_list_denied",
      ),
      (
        "requested global was not found in the registry",
        "wayland_protocol_missing",
      ),
      (
        "requested version of the global is not supported",
        "wayland_protocol_version",
      ),
      (
        "compositor offers no supported rgb shared-memory format",
        "wayland_format_unsupported",
      ),
      (
        "could not find wayland compositor",
        "wayland_compositor_unavailable",
      ),
      (
        "failed to connect to the wayland server",
        "wayland_compositor_unavailable",
      ),
      ("toplevel capture failed", "wayland_capture_failed"),
      ("permission denied", "permission_denied"),
      ("host key verification failed", "host_key_rejected"),
      ("could not resolve hostname", "ssh_name_resolution"),
      ("connection refused", "connection_refused"),
      ("connection reset", "connection_reset"),
      ("connection closed", "connection_closed"),
      ("broken pipe", "broken_pipe"),
      ("timed out", "timeout"),
      (
        "encoded capture ended without an end packet",
        "encoded_stream_truncated",
      ),
      ("ffmpeg decoder exited", "decoder_exit"),
      ("ffmpeg encoder exited", "encoder_exit"),
      ("capture startup handshake", "startup_handshake"),
      ("no such window", "window_missing"),
      ("window is no longer available", "window_missing"),
      ("invalid window", "window_invalid"),
      ("capture backend exited", "capture_backend_exit"),
    ]
    .into_iter()
    .find_map(|(known, category)| text.contains(known).then_some(category))
    .or_else(|| {
      process_exit
        .as_ref()
        .map(|exit| match (exit.process, exit.code) {
          ("agent", Some(255)) => "ssh_exit",
          ("agent", _) => "agent_exit",
          ("decoder", _) => "decoder_exit",
          _ => "encoder_exit",
        })
    })
    .unwrap_or(match error.kind() {
      io::ErrorKind::UnexpectedEof => "unexpected_eof",
      io::ErrorKind::InvalidData => "invalid_data",
      io::ErrorKind::TimedOut => "timeout",
      _ => "io_error",
    });
    Self {
      category: if keepalive_expired {
        "ssh_keepalive_timeout"
      } else {
        category
      },
      io_kind: format!("{:?}", error.kind()),
      os_error: error.raw_os_error(),
      process_exit,
      backend_exit,
    }
  }
}

#[derive(Serialize)]
struct ProcessExit {
  process: &'static str,
  code: Option<u32>,
  signal: Option<u32>,
}

impl ProcessExit {
  fn parse(message: &str) -> Option<Self> {
    // ProcessReader and FFmpeg errors put these status prefixes before any
    // variable stderr tail. Only numeric exit codes/signals cross this boundary.
    let (process, status) = [
      ("agent", "agent channel exited with "),
      ("decoder", "FFmpeg decoder exited with "),
      ("encoder", "FFmpeg encoder exited with "),
    ]
    .into_iter()
    .find_map(|(process, prefix)| message.strip_prefix(prefix).map(|status| (process, status)))?;
    Some(Self::from_status(process, status))
  }

  fn from_status(process: &'static str, status: &str) -> Self {
    let field = |prefix| {
      status
        .strip_prefix(prefix)?
        .split_ascii_whitespace()
        .next()
        .map(|number| number.trim_end_matches(':'))
    };
    let code = field("exit status: ")
      .or_else(|| field("exit code: "))
      .and_then(|number| {
        if let Some(hex) = number.strip_prefix("0x") {
          u32::from_str_radix(hex, 16).ok()
        } else {
          number.parse().ok()
        }
      });
    let signal = field("signal: ").and_then(|number| number.parse().ok());
    Self {
      process,
      code,
      signal,
    }
  }
}

enum Entry {
  Record(Box<Record>),
  Flush(mpsc::Sender<()>),
}

static WRITER: OnceLock<Option<mpsc::SyncSender<Entry>>> = OnceLock::new();

/// Drain pending history briefly on normal process exit.
pub(super) fn flush() {
  if let Some(Some(writer)) = WRITER.get() {
    let (done, flushed) = mpsc::channel();
    if writer.try_send(Entry::Flush(done)).is_ok() {
      let _ = flushed.recv_timeout(Duration::from_millis(200));
    }
  }
}

fn start_writer() -> Option<mpsc::SyncSender<Entry>> {
  let path = path()?;
  let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
  thread::Builder::new()
    .name("ctream-stream-history".into())
    .spawn(move || {
      let mut warned = false;
      for entry in receiver {
        match entry {
          Entry::Record(record) => {
            if let Err(error) = append(&path, &record, SEGMENT_BYTES)
              && !warned
            {
              eprintln!(
                "ctream: cannot save stream diagnostics ({:?})",
                error.kind()
              );
              warned = true;
            }
          }
          Entry::Flush(done) => {
            let _ = done.send(());
          }
        }
      }
    })
    .ok()?;
  Some(sender)
}

fn append(path: &Path, record: &Record, limit: u64) -> io::Result<()> {
  let mut line = serde_json::to_vec(record)?;
  line.push(b'\n');
  let directory = path.parent().expect("preview history directory");
  let product = directory.parent().expect("ctream state directory");
  prepare_directory(product, directory)?;
  // A stable lock file serializes rotation across viewer processes.
  let lock = open_checked(&path.with_extension("lock"))?;
  lock.lock()?;
  let mut file = open_checked(path)?;
  let mut size = file.metadata()?.len();
  if size > 0 {
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    if last[0] != b'\n' {
      // A previous exit interrupted an append. Keep complete JSONL records.
      let start = size.saturating_sub(limit);
      file.seek(SeekFrom::Start(start))?;
      let mut tail = Vec::new();
      (&mut file).take(limit).read_to_end(&mut tail)?;
      size = tail
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |end| start + end as u64 + 1);
      file.set_len(size)?;
      file.seek(SeekFrom::Start(size))?;
    }
  }
  if size.saturating_add(line.len() as u64) > limit {
    drop(file);
    let archive = path.with_extension("1.jsonl");
    if check_file(&archive)? {
      fs::remove_file(&archive)?;
    }
    fs::rename(path, archive)?;
    file = open_checked(path)?;
  }
  file.write_all(&line)
}

fn prepare_directory(product: &Path, directory: &Path) -> io::Result<()> {
  fs::create_dir_all(product.parent().expect("user state directory"))?;
  let builder = DirBuilder::new();
  #[cfg(unix)]
  let mut builder = builder;
  #[cfg(unix)]
  {
    use std::os::unix::fs::DirBuilderExt as _;
    builder.mode(0o700);
  }
  for (path, forbidden_permissions) in [(product, 0o022), (directory, 0o077)] {
    match builder.create(path) {
      Ok(()) => {}
      Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
      Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !safe_permissions(&metadata, forbidden_permissions) {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unsafe diagnostics directory",
      ));
    }
  }
  Ok(())
}

fn safe_permissions(metadata: &fs::Metadata, forbidden: u32) -> bool {
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt as _;
    metadata.mode() & forbidden == 0 && (metadata.is_dir() || metadata.nlink() == 1)
  }
  #[cfg(windows)]
  {
    use std::os::windows::fs::MetadataExt as _;
    let _ = forbidden;
    metadata.file_attributes() & 0x400 == 0 // FILE_ATTRIBUTE_REPARSE_POINT
  }
}

fn check_file(path: &Path) -> io::Result<bool> {
  match fs::symlink_metadata(path) {
    Ok(metadata) if metadata.is_file() && safe_permissions(&metadata, 0o077) => Ok(true),
    Ok(_) => Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "unsafe diagnostics file",
    )),
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
    Err(error) => Err(error),
  }
}

fn open_checked(path: &Path) -> io::Result<File> {
  check_file(path)?;
  let mut options = OpenOptions::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt as _;
    options.mode(0o600);
  }
  let file = options
    .read(true)
    .write(true)
    .create(true)
    .truncate(false)
    .open(path)?;
  let metadata = file.metadata()?;
  if !metadata.is_file() || !safe_permissions(&metadata, 0o077) {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "unsafe diagnostics file",
    ));
  }
  Ok(file)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn classifies_exit_details_without_persisting_stderr_or_target_identity() {
    let mut stream = StreamLog::new(
      Target::X11(17),
      true,
      "private-driver.example.invalid",
      Some(&Connection::Ssh("desktop.example.invalid".into())),
    );
    stream.with_driver(Some("linux.x11.composite"));
    let error = io::Error::other(
      "agent channel exited with exit status: 255\nConnection reset by 192.0.2.1\nsecret_token",
    );
    let record = Record {
      timestamp_ms: 100,
      event: Event::ReadFailed,
      attempt: 2,
      elapsed_ms: 300,
      stream,
      failure: Some(Failure::from_error(&error)),
    };
    let json = serde_json::to_value(record).unwrap();
    assert_eq!(json["requested_driver"], "custom");
    assert_eq!(json["driver"], "linux.x11.composite");
    assert_eq!(json["scope"], "window");
    assert_eq!(json["connection"], "ssh");
    assert_eq!(json["failure"]["category"], "connection_reset");
    assert_eq!(json["failure"]["process_exit"]["code"], 255);
    let line = json.to_string();
    for private in ["example.invalid", "secret_token", "192.0.2.1"] {
      assert!(!line.contains(private));
    }
    let error = io::Error::other("FFmpeg decoder exited with signal: 15 (SIGTERM): diagnostic");
    let failure = Failure::from_error(&error);
    assert_eq!(failure.category, "decoder_exit");
    assert_eq!(failure.process_exit.unwrap().signal, Some(15));

    let error = io::Error::other(
      "agent channel exited with exit status: 255\nTimeout, server desktop.example.invalid not responding.",
    );
    let failure = serde_json::to_value(Failure::from_error(&error)).unwrap();
    assert_eq!(failure["category"], "ssh_keepalive_timeout");
    assert!(!failure.to_string().contains("example.invalid"));
  }

  #[test]
  fn distinguishes_wayland_protocol_errors_and_closed_windows_from_agent_exit() {
    for (stderr, expected) in [
      (
        "Error: selected window is no longer available",
        "window_missing",
      ),
      (
        "Error: the requested global was not found in the registry",
        "wayland_protocol_missing",
      ),
      (
        "Error: compositor denied the window list",
        "wayland_window_list_denied",
      ),
      (
        "Error: Could not find wayland compositor",
        "wayland_compositor_unavailable",
      ),
      (
        "Error: toplevel capture failed: Some(Err(Unknown(5)))",
        "wayland_capture_failed",
      ),
    ] {
      let error = io::Error::other(format!(
        "agent channel exited with exit status: 1\nctream-agent: capture backend exited with exit status: 9: {stderr}"
      ));
      let failure = Failure::from_error(&error);
      assert_eq!(failure.category, expected);
      assert_eq!(failure.process_exit.unwrap().code, Some(1));
      assert_eq!(failure.backend_exit.unwrap().code, Some(9));
    }
  }

  #[test]
  fn retains_two_bounded_segments_and_separates_interrupted_lines() {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
      fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
      }
    }
    let state = Fixture(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("ctream-diagnostics-{}", Uuid::new_v4())),
    );
    let path = state.0.join("ctream/preview/streams.jsonl");
    let mut record = Record {
      timestamp_ms: 100,
      event: Event::Attempt,
      attempt: 1,
      elapsed_ms: 300,
      stream: StreamLog::new(Target::X11(0), false, "auto", None),
      failure: None,
    };
    let limit = 2 * serde_json::to_vec(&record).unwrap().len() as u64 + 16;
    append(&path, &record, limit).unwrap();
    let mut file = open_checked(&path).unwrap();
    file.seek(SeekFrom::End(0)).unwrap();
    file.write_all(b"{partial").unwrap();
    drop(file);
    append(&path, &record, limit).unwrap();
    let lines = fs::read_to_string(&path).unwrap();
    assert_eq!(lines.lines().count(), 2);
    assert!(
      lines
        .lines()
        .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok())
    );
    for i in 2..12 {
      record.attempt = i;
      append(&path, &record, limit).unwrap();
    }
    let archive = path.with_extension("1.jsonl");
    for path in [path, archive] {
      assert!(path.metadata().unwrap().len() <= limit);
      assert!(
        fs::read_to_string(path)
          .unwrap()
          .lines()
          .all(|line| { serde_json::from_str::<serde_json::Value>(line).is_ok() })
      );
    }
  }
}
