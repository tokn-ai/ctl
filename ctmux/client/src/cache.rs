//! Bounded authoritative history, provisional recent output, and the latest screen.
//! New snapshots replace history instead of stitching equal text. Data commits
//! precede the atomic current manifest, so interrupted tails remain invisible.
mod compact_archive;
mod retained;

use retained::RetainedHistory;

use crate::{
  AttachmentEvent,
  archive::{ArchivedPane, SessionArchive},
  history_retention::{HistoryRetention, RetentionGuard},
};
use ctmux_proto::{
  TerminalCheckpoint, TerminalHistoryManifest, TerminalHistoryRow, TerminalHistoryStyleSpan,
  TerminalSize,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
  fs::{self, File, OpenOptions},
  io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
  path::{Path, PathBuf},
  time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheIdentity {
  pub host_key: String,
  pub session_id: String,
  pub terminal_id: String,
  pub name: String,
  pub terminal_size: TerminalSize,
  pub primary: bool,
}

/// Fences queued writes when a recovery checkpoint starts another output
/// timeline for the same pane IDs.
pub struct CacheWriteScope {
  epoch: Option<u64>,
  rewind_from: Option<u64>,
}

impl CacheWriteScope {
  #[must_use]
  pub fn new(rewind_from: Option<u64>) -> Self {
    Self {
      epoch: None,
      rewind_from,
    }
  }
}

const MAX_REPLAY_BYTES: usize = 1024 * 1024;
const MAX_PROJECTION_ROWS: u64 = 10_000;
const MAX_PHYSICAL_HISTORY_BYTES: u64 = ctmux_proto::MAX_ENCODED_HISTORY_BYTES as u64;
const ARCHIVE_ID_PREFIX: &str = "archive:";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ReplayOutput {
  sequence_start: u64,
  // Only compact screen updates have a raw span longer than the saved bytes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  delta_end: Option<u64>,
  data: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PhysicalHistory {
  file: String,
  start: u64,
  end: u64,
  rows: u64,
  scrollback_limit: u64,
  partial_rows: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Current {
  version: u16,
  identity: CacheIdentity,
  #[serde(default)]
  write_epoch: u64,
  sequence: u64,
  history_bytes: u64,
  wrapped_prefix: String,
  pending_utf8: Vec<u8>,
  payload: String,
  screen_lines: Vec<String>,
  history_gap: bool,
  reason: Option<String>,
  archived_at_ms: u64,
  #[serde(default)]
  history_file: Option<String>,
  #[serde(default)]
  history_lines: u64,
  #[serde(default)]
  history_manifest: Option<TerminalHistoryManifest>,
  #[serde(default)]
  history_synced: bool,
  #[serde(default)]
  history_checkpoint: Option<TerminalCheckpoint>,
  #[serde(default)]
  replay: Vec<ReplayOutput>,
  #[serde(default)]
  replay_truncated: bool,
  #[serde(default)]
  physical_history: Option<PhysicalHistory>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  retained_history: Option<RetainedHistory>,
  #[serde(default)]
  preserved_archive: Option<String>,
}

impl Current {
  fn empty(identity: &CacheIdentity) -> Self {
    Self {
      version: 2,
      identity: identity.clone(),
      write_epoch: 0,
      sequence: 0,
      history_bytes: 0,
      wrapped_prefix: String::new(),
      pending_utf8: Vec::new(),
      payload: String::new(),
      screen_lines: Vec::new(),
      history_gap: false,
      reason: None,
      archived_at_ms: 0,
      history_file: None,
      history_lines: 0,
      history_manifest: None,
      history_synced: false,
      history_checkpoint: None,
      replay: Vec::new(),
      replay_truncated: false,
      physical_history: None,
      retained_history: None,
      preserved_archive: None,
    }
  }

  fn pending_history(&self, snapshot_id: &str) -> Option<&TerminalHistoryManifest> {
    self
      .history_manifest
      .as_ref()
      .filter(|manifest| !self.history_synced && manifest.snapshot_id == snapshot_id)
  }

  fn archive_history_gap(&self) -> bool {
    self.history_gap
      || self
        .history_manifest
        .as_ref()
        .is_some_and(|manifest| !self.history_synced || manifest.deferred_rows != 0)
  }

  fn interrupt_history(&mut self) {
    // A resize or a dropped event invalidates catch-up, but never changes
    // which generation the already committed rows came from. A later
    // checkpoint can confirm that generation even if its hash has changed.
    if !self.history_synced || self.physical_history.is_none() {
      self.history_manifest = None;
      self.history_synced = false;
    }
    self.history_checkpoint = None;
    self.replay.clear();
    self.replay_truncated = true;
    self.history_gap = true;
  }

  fn projection_generation(&self) -> Option<u64> {
    let manifest = self.history_manifest.as_ref()?;
    let physical = self.physical_history.as_ref()?;
    // Contiguous output advances the screen and retention may trim older rows.
    // Neither changes the generation, but a pending seed is not a synced preview.
    (self.history_synced
      && self.history_checkpoint.is_none()
      && self.replay.is_empty()
      && manifest.sequence <= self.sequence
      && manifest.total_rows <= manifest.scrollback_limit
      && manifest.scrollback_limit == physical.scrollback_limit)
      .then_some(manifest.generation)
  }

  fn commit_event(
    &mut self,
    identity: &CacheIdentity,
    root: &Path,
    directory: &Path,
    was_primary: bool,
    vt: &avt::Vt,
    mut appended: HistoryDelta,
  ) -> io::Result<()> {
    self.identity.name.clone_from(&identity.name);
    if identity.primary && !was_primary {
      select_primary(root, directory)?;
    }
    self.identity.primary |= identity.primary;
    self.payload = vt.dump();
    self.screen_lines = vt
      .view()
      .map(|line| line.text().trim_end().to_owned())
      .collect();
    self.reason = None;
    self.archived_at_ms = 0;
    if self.physical_history.is_some() {
      append_rows(
        directory,
        self,
        appended.rows.make_contiguous(),
        appended.rebuild_prefix,
      )?;
    } else {
      append_lines(directory, self, appended.lines.make_contiguous())?;
      if let Some(retained) = &mut self.retained_history {
        retained.live_lines =
          (retained.live_lines + appended.lines.len() as u64).min(self.history_lines);
      }
    }
    atomic_json(&directory.join("current.json"), self)
  }
}

pub struct CachedPresentation {
  pub terminal_id: String,
  pub checkpoint: TerminalCheckpoint,
  pub history: Vec<String>,
  /// The last synchronized scrollback generation, when known.
  pub history_generation: Option<u64>,
  /// The preview is incomplete or its continuity cannot be verified.
  pub history_gap: bool,
  /// The synchronized window is complete, but older rows were evicted.
  pub history_limited: bool,
}

pub struct ArchivePage {
  pub lines: Vec<String>,
  pub styles: Vec<ArchiveLineStyles>,
  pub next_offset: Option<u64>,
  pub history_gap: bool,
}

/// Style spans for one line within an archive page.
#[derive(Serialize)]
pub struct ArchiveLineStyles {
  pub line: usize,
  pub spans: Vec<TerminalHistoryStyleSpan>,
}

pub struct CacheStore {
  directory: PathBuf,
  retention: Option<HistoryRetention>,
}

struct CacheStoreLock {
  _store: Option<File>,
  retention: Option<RetentionGuard>,
}

impl CacheStoreLock {
  fn maintain(&self, update: impl FnOnce(&RetentionGuard) -> io::Result<()>) {
    if let Some(retention) = &self.retention {
      // Rotation failure must not invalidate an already committed projection.
      let _ignored = update(retention);
    }
  }

  fn before_live_write(&self, root: &Path) -> Option<u64> {
    self.retention.as_ref()?.before_live_write(root).ok()
  }

  fn after_live_write(&self, root: &Path, before: Option<u64>, wrote_archive: bool) {
    self.maintain(|retention| match (before, wrote_archive) {
      (Some(before), false) => retention.after_live_write(root, before),
      _ => retention.after_archive_write(),
    });
  }

  fn write_archive<T>(&self, write: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    self.maintain(RetentionGuard::before_archive_write);
    let result = write()?;
    self.maintain(RetentionGuard::after_archive_write);
    Ok(result)
  }

  fn recover_archive(&self, archived: &Path) -> io::Result<()> {
    if archived.with_extension("previous").exists() {
      self.write_archive(|| recover_archive(archived))?;
    }
    Ok(())
  }
}

fn invalid(message: &str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}
fn key(value: &str) -> String {
  hex::encode(Sha256::digest(value))
}
fn now_ms() -> u64 {
  u64::try_from(
    SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default()
      .as_millis(),
  )
  .unwrap_or(u64::MAX)
}
fn private_directory(path: &Path) -> io::Result<()> {
  fs::create_dir_all(path)?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
  }
  Ok(())
}
fn private_file(path: &Path) -> io::Result<File> {
  let mut options = OpenOptions::new();
  // History updates truncate uncommitted tails before writing. Windows append
  // handles cannot truncate, even when OpenOptions::write(true) is also set.
  options.read(true).write(true).create(true).truncate(false);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
  }
  options.open(path)
}
#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
  File::open(path)?.sync_all()
}
fn atomic_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
  atomic_json_at(path, value, None)
}
fn atomic_json_at(
  path: &Path,
  value: &impl Serialize,
  modified: Option<SystemTime>,
) -> io::Result<()> {
  let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
  let result = (|| {
    let file = private_file(&temporary)?;
    let mut writer = BufWriter::new(&file);
    serde_json::to_writer(&mut writer, value).map_err(io::Error::other)?;
    writer.flush()?;
    if let Some(modified) = modified {
      file.set_modified(modified)?;
    }
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    #[cfg(unix)]
    sync_directory(
      path
        .parent()
        .ok_or_else(|| invalid("Missing snapshot parent"))?,
    )?;
    Ok(())
  })();
  if result.is_err() {
    let _ignored = fs::remove_file(temporary);
  }
  result
}
fn read_current(directory: &Path) -> io::Result<Option<Current>> {
  match File::open(directory.join("current.json")) {
    Ok(file) => {
      let current: Current =
        serde_json::from_reader(BufReader::new(file)).map_err(io::Error::other)?;
      if !matches!(current.version, 1 | 2) {
        return Err(invalid("Unsupported local session cache version"));
      }
      if current.identity.terminal_size.columns == 0 || current.identity.terminal_size.rows == 0 {
        return Err(invalid("Invalid cached terminal dimensions"));
      }
      if let Some(file) = &current.history_file {
        validate_data_file(file)?;
      }
      for physical in current
        .physical_history
        .iter()
        .chain(current.retained_rows())
      {
        validate_data_file(&physical.file)?;
        if physical.start > physical.end
          || physical.rows > physical.scrollback_limit
          || physical.scrollback_limit > MAX_PROJECTION_ROWS
          || physical.partial_rows > physical.rows
        {
          return Err(invalid("Invalid cached history projection"));
        }
      }
      if let Some(retained) = &current.retained_history {
        retained.validate(&current)?;
      }
      Ok(Some(current))
    }
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error),
  }
}
fn history(directory: &Path, current: &Current, limit: Option<usize>) -> io::Result<Vec<String>> {
  if let Some(physical) = &current.physical_history {
    let mut lines = ctmux_proto::normalize_history_rows(&physical_rows(directory, physical)?);
    if let Some(limit) = limit {
      lines.drain(..lines.len().saturating_sub(limit));
    }
    return Ok(lines);
  }
  let file =
    match File::open(directory.join(current.history_file.as_deref().unwrap_or("history.jsonl"))) {
      Ok(file) => file,
      Err(error) if error.kind() == io::ErrorKind::NotFound && current.history_bytes == 0 => {
        return Ok(Vec::new());
      }
      Err(error) => return Err(error),
    };
  if file.metadata()?.len() < current.history_bytes {
    return Err(invalid("Local session history is incomplete"));
  }
  read_plain_history(BufReader::new(file.take(current.history_bytes)), limit)
}
fn read_plain_history(reader: impl BufRead, limit: Option<usize>) -> io::Result<Vec<String>> {
  let mut result = std::collections::VecDeque::new();
  let mut retained_bytes = 0;
  for line in reader.lines() {
    let text: String = serde_json::from_str(&line?).map_err(io::Error::other)?;
    retained_bytes += text.len() + 1;
    result.push_back(text);
    while limit.is_some_and(|limit| {
      result.len() > limit || retained_bytes > ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES
    }) {
      if let Some(old) = result.pop_front() {
        retained_bytes -= old.len() + 1;
      }
    }
  }
  Ok(result.into())
}

fn validate_data_file(file: &str) -> io::Result<()> {
  if (!file.starts_with("history-") && !file.starts_with("rows-"))
    || Path::new(file)
      .extension()
      .is_none_or(|extension| extension != "jsonl")
    || Path::new(file).components().count() != 1
  {
    return Err(invalid("Invalid cache data filename"));
  }
  Ok(())
}

fn physical_rows(
  directory: &Path,
  physical: &PhysicalHistory,
) -> io::Result<Vec<TerminalHistoryRow>> {
  let mut file = File::open(directory.join(&physical.file))?;
  if file.metadata()?.len() < physical.end {
    return Err(invalid("Local history projection is incomplete"));
  }
  file.seek(SeekFrom::Start(physical.start))?;
  let rows = read_physical_history(BufReader::new(file.take(physical.end - physical.start)))?;
  if u64::try_from(rows.len()).map_err(io::Error::other)? != physical.rows {
    return Err(invalid("Local history projection row count differs"));
  }
  Ok(rows)
}
fn read_physical_history(reader: impl BufRead) -> io::Result<Vec<TerminalHistoryRow>> {
  reader
    .lines()
    .map(|line| {
      let row = serde_json::from_str(&line?).map_err(io::Error::other)?;
      ctmux_proto::validate_history_row(&row)?;
      Ok(row)
    })
    .collect()
}

fn write_lines<T: Serialize>(
  directory: &Path,
  prefix: &str,
  lines: &[T],
) -> io::Result<(String, u64)> {
  let filename = format!("{prefix}-{}.jsonl", uuid::Uuid::new_v4());
  let path = directory.join(&filename);
  let result = (|| {
    let file = private_file(&path)?;
    let mut writer = BufWriter::new(&file);
    let mut bytes = 0;
    for line in lines {
      let encoded = serde_json::to_vec(line).map_err(io::Error::other)?;
      writer.write_all(&encoded)?;
      writer.write_all(b"\n")?;
      bytes += u64::try_from(encoded.len() + 1).map_err(io::Error::other)?;
    }
    writer.flush()?;
    file.sync_all()?;
    Ok((filename, bytes))
  })();
  if result.is_err() {
    let _ignored = fs::remove_file(path);
  }
  result
}

fn replace_lines(directory: &Path, current: &mut Current, lines: &[String]) -> io::Result<()> {
  let mut bytes: usize = lines.iter().map(|line| line.len() + 1).sum();
  let mut start = 0;
  while (bytes > ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES
    || (lines.len() - start) as u64 > MAX_PROJECTION_ROWS)
    && start < lines.len()
  {
    bytes -= lines[start].len() + 1;
    start += 1;
  }
  let (file, history_bytes) = write_lines(directory, "history", &lines[start..])?;
  current.history_file = Some(file);
  current.history_bytes = history_bytes;
  current.history_lines = (lines.len() - start) as u64;
  current.physical_history = None;
  current.history_gap |= start > 0;
  Ok(())
}

fn replace_rows(
  directory: &Path,
  current: &mut Current,
  rows: &[TerminalHistoryRow],
  scrollback_limit: u64,
) -> io::Result<()> {
  if scrollback_limit > MAX_PROJECTION_ROWS || rows.len() as u64 > scrollback_limit {
    return Err(invalid("Unsupported history projection size"));
  }
  // A valid transfer can grow past its byte bound while replay catches up.
  // Keep a complete suffix instead of failing the same checkpoint repeatedly.
  let mut retained_bytes = 0;
  let mut first = rows.len();
  for row in rows.iter().rev() {
    let bytes = serde_json::to_vec(row).map_err(io::Error::other)?.len() as u64 + 1;
    if retained_bytes + bytes > MAX_PHYSICAL_HISTORY_BYTES {
      break;
    }
    retained_bytes += bytes;
    first -= 1;
  }
  current.history_gap |= first > 0;
  let rows = &rows[first..];
  let (file, end) = write_lines(directory, "rows", rows)?;
  current.wrapped_prefix = crate::history::wrapped_history_prefix(rows);
  current.physical_history = Some(PhysicalHistory {
    file,
    start: 0,
    end,
    rows: rows.len() as u64,
    scrollback_limit,
    partial_rows: rows.iter().rev().take_while(|row| row.wrapped).count() as u64,
  });
  current.history_file = None;
  current.history_bytes = 0;
  current.history_lines = 0;
  Ok(())
}

fn append_lines(directory: &Path, current: &mut Current, lines: &[String]) -> io::Result<()> {
  if lines.is_empty() {
    return Ok(());
  }
  let Some(filename) = &current.history_file else {
    return replace_lines(directory, current, lines);
  };
  let mut file = private_file(&directory.join(filename))?;
  if file.metadata()?.len() < current.history_bytes {
    return Err(invalid("Local session history is incomplete"));
  }
  file.set_len(current.history_bytes)?;
  // CacheStore::apply holds the store lock across this seek and all writes.
  file.seek(SeekFrom::Start(current.history_bytes))?;
  let mut writer = BufWriter::new(&file);
  for line in lines {
    let bytes = serde_json::to_vec(line).map_err(io::Error::other)?;
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    current.history_bytes += u64::try_from(bytes.len() + 1).map_err(io::Error::other)?;
    current.history_lines += 1;
  }
  writer.flush()?;
  file.sync_all()?;
  if current.history_bytes > ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES as u64
    || current.history_lines > MAX_PROJECTION_ROWS
  {
    let retained = history(
      directory,
      current,
      Some(MAX_PROJECTION_ROWS.try_into().map_err(io::Error::other)?),
    )?;
    current.history_gap |= (retained.len() as u64) < current.history_lines;
    replace_lines(directory, current, &retained)?;
  }
  Ok(())
}

fn cleanup_data_files(directory: &Path, current: Option<&Current>) -> io::Result<u64> {
  let mut removed_bytes = 0;
  let history_file = current.and_then(|current| {
    current
      .history_file
      .as_deref()
      .or_else(|| (current.version == 1 || current.history_bytes > 0).then_some("history.jsonl"))
  });
  let physical_file = current
    .and_then(|current| current.physical_history.as_ref())
    .map(|physical| physical.file.as_str());
  let retained_file = current
    .and_then(Current::retained_rows)
    .map(|rows| rows.file.as_str());
  for entry in fs::read_dir(directory)? {
    let entry = entry?;
    let filename = entry.file_name();
    let Some(filename) = filename.to_str() else {
      continue;
    };
    let temporary_current = filename
      .strip_prefix("current.")
      .and_then(|name| name.strip_suffix(".tmp"))
      .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
    if entry.file_type()?.is_file()
      && (validate_data_file(filename).is_ok() || filename == "history.jsonl" || temporary_current)
      && history_file != Some(filename)
      && physical_file != Some(filename)
      && retained_file != Some(filename)
    {
      removed_bytes += entry.metadata()?.len();
      fs::remove_file(entry.path())?;
    }
  }
  Ok(removed_bytes)
}

/// Shrinks disk history while preserving the latest screen and output sequence.
/// The profile lock serializes this rewrite with cache readers and writers.
pub(crate) fn trim_live_history(directory: &Path, excess: u64) -> io::Result<()> {
  let current = read_current(directory)?;
  let excess = excess.saturating_sub(cleanup_data_files(directory, current.as_ref())?);
  let Some(mut current) = current else {
    return Ok(());
  };
  if excess == 0 {
    return Ok(());
  }
  let manifest = directory.join("current.json");
  let retained_bytes = current.trim_retained(directory, excess)?;
  let remaining = excess.saturating_sub(retained_bytes.unwrap_or_default());
  let projection_bytes = if remaining > 0 {
    trim_projection(directory, &mut current, remaining)?
  } else {
    None
  };
  let remaining = remaining.saturating_sub(projection_bytes.unwrap_or_default());
  let discard_replay =
    remaining > 0 && (current.history_checkpoint.is_some() || !current.replay.is_empty());
  if discard_replay {
    if !current.history_synced && current.history_manifest.take().is_some() {
      // Ignore the now unusable history transfer. The current screen stays valid.
      current.history_gap = true;
      current.replay_truncated = true;
    }
    current.history_checkpoint = None;
    current.replay.clear();
  }
  let mut trimmed_prefix = false;
  if remaining > 0 && current.physical_history.is_none() && !current.wrapped_prefix.is_empty() {
    let reclaimed = if discard_replay {
      let bytes = serde_json::to_vec(&current)
        .map_err(io::Error::other)?
        .len() as u64;
      manifest.metadata()?.len().saturating_sub(bytes)
    } else {
      0
    };
    let remaining = remaining.saturating_sub(reclaimed);
    trimmed_prefix = trim_wrapped_prefix(&mut current.wrapped_prefix, remaining);
    current.history_gap |= trimmed_prefix;
  }
  if retained_bytes.is_some() || projection_bytes.is_some() || discard_replay || trimmed_prefix {
    atomic_json_at(&manifest, &current, Some(manifest.metadata()?.modified()?))?;
    cleanup_data_files(directory, Some(&current))?;
  }
  Ok(())
}

fn trim_projection(
  directory: &Path,
  current: &mut Current,
  excess: u64,
) -> io::Result<Option<u64>> {
  let (filename, start, end) = current.physical_history.as_ref().map_or_else(
    || {
      (
        current.history_file.as_deref().unwrap_or("history.jsonl"),
        0,
        current.history_bytes,
      )
    },
    |physical| (physical.file.as_str(), physical.start, physical.end),
  );
  let file = match File::open(directory.join(filename)) {
    Ok(file) => file,
    Err(error) if error.kind() == io::ErrorKind::NotFound && end == 0 => return Ok(None),
    Err(error) => return Err(error),
  };
  let metadata = file.metadata()?;
  let original_bytes = metadata.len();
  if original_bytes < end {
    return Err(invalid("Local history projection is incomplete"));
  }
  if original_bytes == 0 {
    return Ok(None);
  }
  let stale_bytes = original_bytes - (end - start);
  let discard = excess.saturating_sub(stale_bytes).min(end - start);
  if start == 0 && discard == 0 {
    // Truncating an uncommitted tail leaves every referenced byte in place.
    let history = OpenOptions::new()
      .write(true)
      .open(directory.join(filename))?;
    history.set_len(end)?;
    history.set_modified(metadata.modified()?)?;
    history.sync_all()?;
    return Ok(Some(stale_bytes));
  }
  let records = history_suffix(file, start, end, discard)?;
  let (replacement, replacement_bytes) = if let Some(physical) = &current.physical_history {
    let retained = read_physical_history(records)?;
    let limit = physical.scrollback_limit;
    replace_rows(directory, current, &retained, limit)?;
    let physical = current
      .physical_history
      .as_ref()
      .expect("replaced styled history");
    (physical.file.as_str(), physical.end)
  } else {
    let limit = usize::try_from(MAX_PROJECTION_ROWS).map_err(io::Error::other)?;
    let retained = read_plain_history(records, Some(limit))?;
    current.version = 2;
    replace_lines(directory, current, &retained)?;
    (
      current
        .history_file
        .as_deref()
        .expect("replaced plain history"),
      current.history_bytes,
    )
  };
  // Compaction must not make old content look newer to the next rotation.
  OpenOptions::new()
    .write(true)
    .open(directory.join(replacement))?
    .set_modified(metadata.modified()?)?;
  current.history_gap |= replacement_bytes < end - start;
  Ok(Some(original_bytes.saturating_sub(replacement_bytes)))
}

fn trim_wrapped_prefix(prefix: &mut String, excess: u64) -> bool {
  let mut start = usize::try_from(excess)
    .unwrap_or(usize::MAX)
    .min(prefix.len());
  while !prefix.is_char_boundary(start) {
    start += 1;
  }
  prefix.drain(..start);
  start > 0
}

fn history_suffix(
  mut file: File,
  start: u64,
  end: u64,
  discard: u64,
) -> io::Result<BufReader<io::Take<File>>> {
  let position = start + discard;
  let align = position > start && position < end;
  file.seek(SeekFrom::Start(position - u64::from(align)))?;
  let mut previous = *b"\n";
  if align {
    file.read_exact(&mut previous)?;
  }
  let mut records = BufReader::new(file.take(end - position));
  if previous[0] != b'\n' {
    records.skip_until(b'\n')?;
  }
  Ok(records)
}

fn append_rows(
  directory: &Path,
  current: &mut Current,
  rows: &[TerminalHistoryRow],
  rebuild_prefix: bool,
) -> io::Result<()> {
  let Some(physical) = current.physical_history.as_mut() else {
    return Ok(());
  };
  if rows.is_empty() && !rebuild_prefix {
    // A screen repaint has no history bytes to commit.
    if fs::metadata(directory.join(&physical.file))?.len() < physical.end {
      return Err(invalid("Local history projection is incomplete"));
    }
    return Ok(());
  }
  let mut file = private_file(&directory.join(&physical.file))?;
  if file.metadata()?.len() < physical.end {
    return Err(invalid("Local history projection is incomplete"));
  }
  file.set_len(physical.end)?;
  file.seek(SeekFrom::Start(physical.end))?;
  let mut writer = BufWriter::new(&file);
  for row in rows {
    let bytes = serde_json::to_vec(row).map_err(io::Error::other)?;
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    physical.end += u64::try_from(bytes.len() + 1).map_err(io::Error::other)?;
    physical.rows += 1;
    physical.partial_rows = if row.wrapped {
      physical.partial_rows + 1
    } else {
      0
    };
  }
  writer.flush()?;
  drop(writer);
  file.sync_all()?;
  if physical.rows > physical.scrollback_limit
    || physical.end - physical.start > MAX_PHYSICAL_HISTORY_BYTES
  {
    let partial_start = physical.rows - physical.partial_rows;
    file.seek(SeekFrom::Start(physical.start))?;
    let mut reader = BufReader::new(file.take(physical.end - physical.start));
    let mut dropped_prefix_bytes = 0;
    let mut dropped_rows = 0;
    while physical.rows > physical.scrollback_limit
      || physical.end - physical.start > MAX_PHYSICAL_HISTORY_BYTES
    {
      let mut line = String::new();
      let bytes = reader.read_line(&mut line)?;
      if bytes == 0 {
        return Err(invalid("Local history projection is incomplete"));
      }
      let row: TerminalHistoryRow = serde_json::from_str(&line).map_err(io::Error::other)?;
      if dropped_rows >= partial_start {
        dropped_prefix_bytes += row.text.len();
      }
      physical.start += u64::try_from(bytes).map_err(io::Error::other)?;
      physical.rows -= 1;
      dropped_rows += 1;
    }
    physical.partial_rows -= dropped_rows.saturating_sub(partial_start);
    if !rebuild_prefix {
      if dropped_prefix_bytes > current.wrapped_prefix.len() {
        return Err(invalid("Cached wrapped history prefix differs"));
      }
      current.wrapped_prefix.drain(..dropped_prefix_bytes);
    }
    current.history_gap = true;
  }
  if rebuild_prefix {
    current.wrapped_prefix =
      crate::history::wrapped_history_prefix(&physical_rows(directory, physical)?);
  }
  // Amortize compaction: at most one window of discarded records remains on
  // disk, rather than rewriting the whole retained window for every new row.
  if physical.start >= MAX_PHYSICAL_HISTORY_BYTES {
    let limit = physical.scrollback_limit;
    let retained = physical_rows(directory, physical)?;
    replace_rows(directory, current, &retained, limit)?;
  }
  Ok(())
}
fn archive_screen(current: &Current) -> avt::terminal::Terminal {
  let size = &current.identity.terminal_size;
  let mut terminal =
    avt::terminal::Terminal::new((usize::from(size.columns), usize::from(size.rows)), Some(0));
  let mut parser = avt::parser::Parser::default();
  for character in current.payload.chars() {
    if let Some(function) = parser.feed(character) {
      terminal.execute(function);
    }
  }
  terminal
}

fn archive_screen_lines(current: &Current) -> Vec<String> {
  let terminal = archive_screen(current);
  let mut screen = Vec::new();
  let mut prefix = current.wrapped_prefix.clone();
  if terminal.active_buffer_type() == avt::terminal::BufferType::Alternate && !prefix.is_empty() {
    // A partially scrolled primary line cannot continue in the alternate screen.
    screen.push(std::mem::take(&mut prefix));
  }
  let mut unwrapper = avt::util::TextUnwrapper::new();
  let last_content_row = terminal
    .view()
    .enumerate()
    .filter_map(|(row, line)| {
      let wrapped = unwrapper.push(line).is_none();
      (wrapped || !line.text().trim_end().is_empty()).then_some(row)
    })
    .last();
  let cursor = terminal.cursor();
  if last_content_row.is_none() && cursor == (0, 0) && prefix.is_empty() {
    return screen;
  }
  // Keep cursor-reached blank lines while excluding unused rows below the screen's content.
  let last_row = cursor.row.max(last_content_row.unwrap_or(0));
  let mut unwrapper = avt::util::TextUnwrapper::new();
  for line in terminal.view().take(last_row + 1) {
    if let Some(text) = unwrapper.push(line) {
      prefix.push_str(&text);
      screen.push(std::mem::take(&mut prefix));
    }
  }
  if let Some(text) = unwrapper.flush() {
    prefix.push_str(&text);
  }
  if !prefix.is_empty() {
    screen.push(prefix);
  }
  screen
}

fn emulator(size: &TerminalSize) -> avt::Vt {
  avt::Vt::builder()
    .reflow_cursor_line(false)
    .size(usize::from(size.columns), usize::from(size.rows))
    .scrollback_limit(0)
    .build()
}
fn collect(lines: impl Iterator<Item = avt::Line>, prefix: &mut String) -> Vec<String> {
  let mut result = Vec::new();
  let mut unwrapper = avt::util::TextUnwrapper::new();
  for line in lines {
    if let Some(text) = unwrapper.push(&line) {
      prefix.push_str(&text);
      result.push(std::mem::take(prefix));
    }
  }
  if let Some(text) = unwrapper.flush() {
    prefix.push_str(&text);
  }
  result
}

#[derive(Default)]
struct HistoryDelta {
  lines: std::collections::VecDeque<String>,
  rows: std::collections::VecDeque<TerminalHistoryRow>,
  line_bytes: usize,
  rebuild_prefix: bool,
}

fn bound_delta(current: &mut Current, delta: &mut HistoryDelta, row_limit: u64) {
  let discarded_rows = delta.rows.len() as u64 > row_limit;
  while delta.rows.len() as u64 > row_limit {
    delta.rows.pop_front();
  }
  if discarded_rows {
    delta.rebuild_prefix = true;
    current.wrapped_prefix = crate::history::wrapped_history_prefix(delta.rows.make_contiguous());
    current.history_gap = true;
  }
  while delta.lines.len() as u64 > MAX_PROJECTION_ROWS
    || delta.line_bytes > ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES
  {
    if let Some(line) = delta.lines.pop_front() {
      delta.line_bytes -= line.len() + 1;
    }
    current.history_gap = true;
  }
  if current.wrapped_prefix.len() > ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES {
    let mut start = current.wrapped_prefix.len() - ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES;
    while !current.wrapped_prefix.is_char_boundary(start) {
      start += 1;
    }
    current.wrapped_prefix.drain(..start);
    current.history_gap = true;
  }
}

// A gap invalidates the output cursor, but the physical rows can still be
// authoritative. Hash the committed slice, since appends and rotation can
// change it independently of the last checkpoint's manifest.
fn matches_projection(
  directory: &Path,
  physical: &PhysicalHistory,
  manifest: &TerminalHistoryManifest,
) -> io::Result<bool> {
  if physical.rows != manifest.total_rows
    || physical.scrollback_limit != manifest.scrollback_limit
    || manifest.total_bytes > MAX_PHYSICAL_HISTORY_BYTES
    || physical.end.checked_sub(physical.start) != Some(manifest.total_bytes)
  {
    return Ok(false);
  }
  matches_digest(directory, physical, &manifest.content_hash)
}

fn matches_digest(directory: &Path, physical: &PhysicalHistory, digest: &str) -> io::Result<bool> {
  let mut file = File::open(directory.join(&physical.file))?;
  if file.metadata()?.len() < physical.end {
    return Ok(false);
  }
  file.seek(SeekFrom::Start(physical.start))?;
  let mut reader = BufReader::new(file.take(physical.end - physical.start));
  let mut hash = Sha256::new();
  loop {
    let bytes = reader.fill_buf()?;
    if bytes.is_empty() {
      break;
    }
    hash.update(bytes);
    let len = bytes.len();
    reader.consume(len);
  }
  Ok(reader.get_ref().limit() == 0 && hex::encode(hash.finalize()) == digest)
}

fn sync_history(
  current: &mut Current,
  directory: &Path,
  event: &AttachmentEvent,
) -> io::Result<bool> {
  let AttachmentEvent::HistoryReady { snapshot_id, rows } = event else {
    return Err(invalid("Unexpected history synchronization event"));
  };
  let Some(manifest) = current.pending_history(snapshot_id) else {
    return Ok(false);
  };
  let checkpoint = current
    .history_checkpoint
    .as_ref()
    .ok_or_else(|| invalid("Missing history checkpoint"))?;
  let scrollback_limit = manifest.scrollback_limit;
  if manifest.sequence != checkpoint.sequence || manifest.total_rows != rows.len() as u64 {
    return Err(invalid("Completed history differs from its checkpoint"));
  }
  if current.replay_truncated {
    return Err(invalid(
      "History catch-up has a gap; request a new checkpoint",
    ));
  }
  let mut projected = crate::history::restore_projection(checkpoint, rows, scrollback_limit)?;
  let mut pending = checkpoint.input_prefix.clone();
  let mut sequence = checkpoint.sequence;
  let mut evicted = false;
  for output in &current.replay {
    if output.sequence_start != sequence {
      return Err(invalid(
        "History catch-up has a gap; request a new checkpoint",
      ));
    }
    sequence = match output.delta_end {
      Some(end) if can_apply_delta(&projected, &pending, sequence, end, &output.data) => end,
      Some(_) => return Err(invalid("Invalid local screen delta")),
      None => sequence
        .checked_add(output.data.len() as u64)
        .ok_or_else(|| invalid("Invalid history replay range"))?,
    };
    evicted |=
      crate::history::feed_projection_with_evictions(&mut projected, &mut pending, &output.data)?;
  }
  if sequence != current.sequence
    || projected.dump() != current.payload
    || pending != current.pending_utf8
  {
    return Err(invalid("History catch-up differs from the current screen"));
  }
  let retained = crate::history::projection_rows(projected);
  // The verified snapshot and contiguous catch-up supersede the raw replay
  // gap and the short seed. Archives still record any older rows evicted.
  current.history_gap = manifest.truncated || evicted;
  replace_rows(directory, current, &retained, scrollback_limit)?;
  current.retained_history = None;
  current.history_synced = true;
  current.history_checkpoint = None;
  current.replay.clear();
  Ok(true)
}

fn bound_legacy_history(directory: &Path, current: &mut Current) -> io::Result<()> {
  if current.version == 1 {
    let retained = history(
      directory,
      current,
      Some(MAX_PROJECTION_ROWS.try_into().map_err(io::Error::other)?),
    )?;
    current.version = 2;
    current.history_gap = true;
    replace_lines(directory, current, &retained)?;
  }
  Ok(())
}

fn update_current(
  current: &mut Current,
  vt: &mut avt::Vt,
  directory: &Path,
  events: &[AttachmentEvent],
  has_previous: bool,
) -> io::Result<Option<HistoryDelta>> {
  let mut appended = HistoryDelta::default();
  let event = &events[0];
  match event {
    AttachmentEvent::Replace {
      checkpoint,
      history: snapshot,
      history_manifest,
      history_gap,
    } => {
      if !checkpoint.is_supported()
        || !snapshot.is_supported()
        || checkpoint.sequence != snapshot.sequence
      {
        return Err(invalid("Unsupported local checkpoint"));
      }
      if has_previous && checkpoint.sequence < current.sequence {
        return Ok(None);
      }
      if let Some(manifest) = history_manifest
        && (manifest.sequence != checkpoint.sequence
          || manifest.generation != snapshot.generation
          || manifest.revision != snapshot.revision
          || manifest.scrollback_limit > MAX_PROJECTION_ROWS
          || manifest.total_rows > manifest.scrollback_limit
          || manifest.deferred_rows > manifest.scrollback_limit - manifest.total_rows)
      {
        return Err(invalid("Checkpoint history manifest differs"));
      }
      current.version = 2;
      let incoming = history_manifest.as_ref().filter(|_| has_previous);
      let deeper =
        incoming.and_then(|manifest| current.deeper_window(directory, checkpoint, manifest));
      let reusable =
        deeper.is_some() || current.prepare_history(directory, &checkpoint.terminal_size, incoming);
      if reusable {
        // A matching digest verifies the full window even if replay or the
        // checkpoint's recent seed could not cover it.
        current.history_gap = history_manifest.as_ref().is_some_and(|m| m.truncated);
      } else {
        // Inline history is already complete. Only paged checkpoints still
        // need the replay gap while their full window is pending.
        current.history_gap = snapshot.truncated || (history_manifest.is_some() && *history_gap);
        replace_lines(directory, current, &snapshot.lines)?;
        current.wrapped_prefix.clear();
      }
      current.identity.terminal_size = checkpoint.terminal_size.clone();
      current.pending_utf8.clone_from(&checkpoint.input_prefix);
      current.history_manifest = deeper.or_else(|| history_manifest.clone());
      current.history_synced = reusable || history_manifest.is_none();
      current.history_checkpoint = (!current.history_synced).then(|| checkpoint.clone());
      current.replay.clear();
      current.replay_truncated = false;
      current.sequence = checkpoint.sequence;
      *vt = emulator(&checkpoint.terminal_size);
      drop(vt.feed_str(std::str::from_utf8(&checkpoint.payload).map_err(io::Error::other)?));
    }
    AttachmentEvent::HistoryReady { .. } => {
      if !sync_history(current, directory, event)? {
        return Ok(None);
      }
    }
    AttachmentEvent::Advance { .. } => {
      return update_outputs(current, vt, directory, events, has_previous);
    }
    AttachmentEvent::PtyGeometryChanged {
      terminal_size,
      observed_sequence,
    } => {
      if *observed_sequence < current.sequence {
        return Ok(None);
      }
      if terminal_size.columns == 0 || terminal_size.rows == 0 {
        return Err(invalid("Invalid terminal dimensions"));
      }
      bound_legacy_history(directory, current)?;
      let rows: Vec<_> = vt
        .resize(
          usize::from(terminal_size.columns),
          usize::from(terminal_size.rows),
        )
        .scrollback
        .collect();
      let mut unwrapper = avt::util::TextUnwrapper::new();
      appended.rows = rows
        .iter()
        .map(|line| ctmux_core::history::capture_row(line, unwrapper.push(line).is_none()))
        .collect();
      appended.lines = collect(rows.into_iter(), &mut current.wrapped_prefix).into();
      appended.line_bytes = appended.lines.iter().map(|line| line.len() + 1).sum();
      bound_delta(current, &mut appended, MAX_PROJECTION_ROWS);
      current.interrupt_history();
      current.identity.terminal_size = terminal_size.clone();
    }
    _ => unreachable!(),
  }
  Ok(Some(appended))
}

fn can_apply_delta(vt: &avt::Vt, pending: &[u8], start: u64, end: u64, data: &[u8]) -> bool {
  let (columns, rows) = vt.size();
  pending.is_empty()
    && vt.allows_row_overwrites()
    && ctmux_proto::valid_screen_delta_for_grid(
      start,
      end,
      data,
      u16::try_from(columns).unwrap_or(u16::MAX),
      u16::try_from(rows).unwrap_or(u16::MAX),
    )
}

fn update_outputs(
  current: &mut Current,
  vt: &mut avt::Vt,
  directory: &Path,
  events: &[AttachmentEvent],
  has_previous: bool,
) -> io::Result<Option<HistoryDelta>> {
  let mut appended = HistoryDelta::default();
  let mut control_parser = avt::parser::Parser::default();
  let mut started = false;
  for event in events {
    let AttachmentEvent::Advance {
      sequence_start: start,
      sequence_end: end,
      data,
      ..
    } = event
    else {
      return Err(invalid("Only output events may share a cache commit"));
    };
    if end < start {
      return Err(invalid("Invalid local output range"));
    }
    if (has_previous || started) && *end <= current.sequence {
      continue;
    }
    if *start > current.sequence {
      return Err(invalid(
        "Local session output has a gap; reconnect to restore a checkpoint",
      ));
    }
    let offset = usize::try_from(current.sequence - start).map_err(io::Error::other)?;
    let delta = matches!(
      event,
      AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Repaint,
        ..
      }
    );
    if delta {
      if offset != 0
        || !(has_previous || started)
        || !can_apply_delta(vt, &current.pending_utf8, *start, *end, data)
      {
        return Err(invalid("Invalid local screen delta baseline"));
      }
    } else if end - start != data.len() as u64 || offset > data.len() {
      return Err(invalid("Invalid local output range"));
    }
    if !started {
      bound_legacy_history(directory, current)?;
      for character in current.payload.chars() {
        let _function = control_parser.feed(character);
      }
      started = true;
    }
    let bytes = &data[offset..];
    retain_replay(current, bytes, delta.then_some(*end));
    current.pending_utf8.extend_from_slice(bytes);
    feed_output(current, vt, directory, &mut control_parser, &mut appended)?;
    current.sequence = *end;
  }
  Ok(started.then_some(appended))
}

fn feed_output(
  current: &mut Current,
  vt: &mut avt::Vt,
  directory: &Path,
  control_parser: &mut avt::parser::Parser,
  appended: &mut HistoryDelta,
) -> io::Result<()> {
  let row_limit = current.physical_history.as_ref().map_or_else(
    || {
      current
        .history_manifest
        .as_ref()
        .map_or(MAX_PROJECTION_ROWS, |manifest| manifest.scrollback_limit)
    },
    |physical| physical.scrollback_limit,
  );
  loop {
    let (text, consumed) = match std::str::from_utf8(&current.pending_utf8) {
      Ok(valid) => (valid.to_owned(), valid.len()),
      Err(error) if error.valid_up_to() > 0 => {
        let length = error.valid_up_to();
        (
          String::from_utf8(current.pending_utf8[..length].to_vec()).map_err(io::Error::other)?,
          length,
        )
      }
      Err(error) => match error.error_len() {
        Some(length) => ("\u{fffd}".into(), length),
        None => break,
      },
    };
    if consumed == 0 {
      break;
    }
    let mut clear = false;
    for character in text.chars() {
      clear |= matches!(
        control_parser.feed(character),
        Some(
          avt::parser::Function::Ed(avt::parser::EdScope::SavedLines) | avt::parser::Function::Ris
        )
      );
    }
    for chunk in crate::history::projection_chunks(&text, vt.size().0) {
      let rows: Vec<_> = vt.feed_str(chunk).scrollback.collect();
      let mut unwrapper = avt::util::TextUnwrapper::new();
      appended.rows.extend(
        rows
          .iter()
          .map(|line| ctmux_core::history::capture_row(line, unwrapper.push(line).is_none())),
      );
      let lines = collect(rows.into_iter(), &mut current.wrapped_prefix);
      appended.line_bytes += lines.iter().map(|line| line.len() + 1).sum::<usize>();
      appended.lines.extend(lines);
      bound_delta(current, appended, row_limit);
    }
    if clear {
      current.retained_history = None;
      current.history_manifest = None;
      current.history_checkpoint = None;
      current.history_synced = false;
      current.replay.clear();
      current.replay_truncated = true;
      // A following checkpoint supplies the new generation, including any
      // history produced after the clear within this same output batch.
      current.history_gap = true;
      current.wrapped_prefix.clear();
      replace_lines(directory, current, &[])?;
      *appended = HistoryDelta::default();
    }
    current.pending_utf8.drain(..consumed);
  }
  Ok(())
}

fn retain_replay(current: &mut Current, bytes: &[u8], delta_end: Option<u64>) {
  if current.history_manifest.is_none() || current.history_synced || current.replay_truncated {
    return;
  }
  let retained_bytes: usize = current.replay.iter().map(|output| output.data.len()).sum();
  if retained_bytes.saturating_add(bytes.len()) > MAX_REPLAY_BYTES {
    current.replay.clear();
    current.replay_truncated = true;
    current.history_gap = true;
  } else if delta_end.is_none()
    && let Some(previous) = current.replay.last_mut()
    && previous.delta_end.is_none()
    && previous.sequence_start + previous.data.len() as u64 == current.sequence
  {
    // Fragmented PTY reads must not create an unbounded number of entries.
    previous.data.extend_from_slice(bytes);
  } else {
    current.replay.push(ReplayOutput {
      sequence_start: current.sequence,
      delta_end,
      data: bytes.to_vec(),
    });
  }
}

fn copy_record(source: &Path, destination: &Path) -> io::Result<()> {
  private_directory(destination)?;
  let current = read_current(source)?;
  for entry in fs::read_dir(source)? {
    let entry = entry?;
    let target = destination.join(entry.file_name());
    if entry.file_type()?.is_dir() {
      copy_record(&entry.path(), &target)?;
    } else if entry.file_name() == "current.json"
      || current.as_ref().is_some_and(|current| {
        let name = entry.file_name();
        current
          .history_file
          .as_ref()
          .is_some_and(|filename| name == filename.as_str())
          || (current.version == 1 && name == "history.jsonl")
          || current
            .retained_rows()
            .is_some_and(|rows| name == rows.file.as_str())
          || current
            .physical_history
            .as_ref()
            .is_some_and(|physical| name == physical.file.as_str())
      })
    {
      fs::copy(entry.path(), &target)?;
      // Windows FlushFileBuffers requires a handle opened for writing.
      OpenOptions::new().write(true).open(target)?.sync_all()?;
    }
  }
  #[cfg(unix)]
  sync_directory(destination)?;
  Ok(())
}
fn resume_archive(archived: &Path, live: &Path) -> io::Result<()> {
  let parent = live
    .parent()
    .ok_or_else(|| invalid("Missing live cache parent"))?;
  private_directory(parent)?;
  let temporary = live.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
  let result = copy_record(archived, &temporary).and_then(|()| {
    fs::rename(&temporary, live)?;
    #[cfg(unix)]
    sync_directory(parent)?;
    Ok(())
  });
  if result.is_err() {
    let _ignored = fs::remove_dir_all(temporary);
  }
  result
}
fn recover_archive(committed: &Path) -> io::Result<()> {
  let previous = committed.with_extension("previous");
  if previous.exists() {
    if committed.exists() {
      fs::remove_dir_all(previous)?;
    } else {
      fs::rename(previous, committed)?;
    }
  }
  Ok(())
}
fn recover_archives(directory: &Path, lock: &CacheStoreLock) -> io::Result<()> {
  if !directory.exists() {
    return Ok(());
  }
  let mut changed = false;
  for entry in fs::read_dir(directory)? {
    let path = entry?.path();
    let extension = path.extension().and_then(std::ffi::OsStr::to_str);
    if !matches!(extension, Some("tmp" | "previous")) {
      continue;
    }
    if !changed {
      lock.maintain(RetentionGuard::before_archive_write);
      changed = true;
    }
    if extension == Some("tmp") {
      fs::remove_dir_all(path)?;
    } else {
      recover_archive(&path.with_extension(""))?;
    }
  }
  if changed {
    lock.maintain(RetentionGuard::after_archive_write);
  }
  Ok(())
}

fn select_primary(root: &Path, selected: &Path) -> io::Result<()> {
  for entry in fs::read_dir(root)? {
    let directory = entry?.path();
    if directory == selected {
      continue;
    }
    if let Some(mut current) = read_current(&directory)?
      && current.identity.primary
    {
      current.identity.primary = false;
      atomic_json(&directory.join("current.json"), &current)?;
    }
  }
  Ok(())
}

// A batch is either a single state transition or a run of raw output.
fn cache_event(events: &[AttachmentEvent]) -> io::Result<Option<&AttachmentEvent>> {
  let Some(event) = events.first() else {
    return Ok(None);
  };
  if events.len() > 1
    && events.iter().any(|e| {
      !matches!(
        e,
        AttachmentEvent::Advance {
          kind: crate::AdvanceKind::Raw,
          ..
        }
      )
    })
  {
    return Err(invalid("Only output events may share a cache commit"));
  }
  if !matches!(
    event,
    AttachmentEvent::Replace { .. }
      | AttachmentEvent::HistoryReady { .. }
      | AttachmentEvent::Advance { .. }
      | AttachmentEvent::PtyGeometryChanged { .. }
  ) {
    return Ok(None);
  }
  Ok(Some(event))
}

impl CacheStore {
  /// # Errors
  /// Returns an error when the current user's home directory is unavailable.
  pub fn for_client(client: &str) -> io::Result<Self> {
    let profile = ctl_core::paths::directory()?;
    Ok(Self {
      directory: profile.join("ctmux").join(client).join("sessions"),
      retention: (client == "desktop").then(|| HistoryRetention::for_profile(&profile)),
    })
  }
  #[must_use]
  pub fn new(directory: PathBuf) -> Self {
    Self {
      directory,
      retention: None,
    }
  }
  fn lock(&self) -> io::Result<CacheStoreLock> {
    if let Some(retention) = &self.retention {
      let retention = retention.lock()?;
      if !retention.locks_desktop_store() {
        return Err(io::Error::new(
          io::ErrorKind::PermissionDenied,
          "Invalid desktop session cache directory",
        ));
      }
      return Ok(CacheStoreLock {
        _store: None,
        retention: Some(retention),
      });
    }
    private_directory(&self.directory)?;
    let store = private_file(&self.directory.join("store.lock"))?;
    store.lock()?;
    Ok(CacheStoreLock {
      _store: Some(store),
      retention: None,
    })
  }
  fn session_path(&self, host_key: &str, session_id: &str, archived: bool) -> PathBuf {
    self
      .directory
      .join(if archived { "archives" } else { "live" })
      .join(key(&format!("{host_key}\0{session_id}")))
  }
  // Preserve the complete old session before the first bounded cache commit. The
  // separate ID is read-only: neither loading nor applying can turn it into a
  // reconnect target. Original pane names, reasons, and timestamps stay intact.
  fn preserve_legacy(&self, root: &Path, identity: &CacheIdentity) -> io::Result<bool> {
    let mut panes = Vec::new();
    for entry in fs::read_dir(root)? {
      let path = entry?.path();
      if let Some(current) = read_current(&path)? {
        panes.push((path, current));
      }
    }
    if !panes.iter().any(|(_, current)| current.version == 1) {
      return Ok(false);
    }
    // A previously published archive may have been rotated or deleted.
    if panes
      .iter()
      .filter_map(|(_, current)| current.preserved_archive.as_deref())
      .any(|id| id.starts_with(ARCHIVE_ID_PREFIX))
    {
      return Ok(false);
    }
    panes.sort_by(|left, right| left.0.cmp(&right.0));
    let mut digest = Sha256::new();
    for (path, _) in &panes {
      digest.update(fs::read(path.join("current.json"))?);
    }
    let archive_id = format!(
      "{ARCHIVE_ID_PREFIX}{}:{}",
      identity.session_id,
      hex::encode(digest.finalize())
    );
    let archived = self.session_path(&identity.host_key, &archive_id, true);
    let parent = archived
      .parent()
      .ok_or_else(|| invalid("Missing archive parent"))?;
    private_directory(parent)?;
    let temporary = archived.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let publish = !archived.exists();
    let result = (|| {
      if publish {
        copy_record(root, &temporary)?;
        for entry in fs::read_dir(&temporary)? {
          let directory = entry?.path();
          if let Some(mut current) = read_current(&directory)? {
            current.identity.session_id.clone_from(&archive_id);
            atomic_json(&directory.join("current.json"), &current)?;
          }
        }
        fs::rename(&temporary, &archived)?;
        #[cfg(unix)]
        sync_directory(parent)?;
      }
      for (directory, mut current) in panes {
        current.preserved_archive = Some(archive_id.clone());
        atomic_json(&directory.join("current.json"), &current)?;
      }
      Ok(publish)
    })();
    if result.is_err() {
      let _ignored = fs::remove_dir_all(temporary);
    }
    result
  }
  /// Saves the bounded history projection and latest screen before acknowledgement.
  /// # Errors
  /// Returns storage errors or an invalid/gapped output sequence.
  pub fn apply(&self, identity: &CacheIdentity, event: &AttachmentEvent) -> io::Result<()> {
    self.apply_events(identity, std::slice::from_ref(event), None)
  }

  /// Saves events from one attachment. A confirmed reconnect checkpoint can
  /// replace an older timeline, and earlier writers stop contributing events.
  ///
  /// # Errors
  /// Returns storage errors or an invalid/gapped output sequence.
  pub fn apply_from_attachment(
    &self,
    identity: &CacheIdentity,
    event: &AttachmentEvent,
    scope: &mut CacheWriteScope,
  ) -> io::Result<()> {
    self.apply_from_attachment_batch(identity, std::slice::from_ref(event), scope)
  }

  /// Commit one attachment event or a run of output from the same attachment.
  /// Frame boundaries remain meaningful for history clears and replay.
  ///
  /// # Errors
  /// Returns storage errors, mixed batches or invalid output ranges.
  pub fn apply_from_attachment_batch(
    &self,
    identity: &CacheIdentity,
    events: &[AttachmentEvent],
    scope: &mut CacheWriteScope,
  ) -> io::Result<()> {
    self.apply_events(identity, events, Some(scope))
  }

  fn apply_events(
    &self,
    identity: &CacheIdentity,
    events: &[AttachmentEvent],
    mut scope: Option<&mut CacheWriteScope>,
  ) -> io::Result<()> {
    let Some(event) = cache_event(events)? else {
      return Ok(());
    };
    if identity.session_id.starts_with(ARCHIVE_ID_PREFIX) {
      return Err(invalid("Read-only archive cannot be resumed"));
    }
    let lock = self.lock()?;
    let root = self.session_path(&identity.host_key, &identity.session_id, false);
    let archived = self.session_path(&identity.host_key, &identity.session_id, true);
    lock.recover_archive(&archived)?;
    let pane = key(&identity.terminal_id);
    let directory = root.join(&pane);
    let checkpoint = matches!(event, AttachmentEvent::Replace { .. });
    let resume = !root.exists() && archived.exists() && !compact_archive::is_compact(&archived);
    let previous = if resume {
      read_current(&archived.join(pane))?
    } else {
      read_current(&directory)?
    };
    let write_epoch = previous.as_ref().map_or(0, |current| current.write_epoch);
    if let Some(scope) = scope.as_mut()
      && *scope.epoch.get_or_insert(write_epoch) != write_epoch
    {
      return Ok(());
    }
    // A checkpoint can already have verified and retained the full window.
    // A late history event must not restore the screen or touch its files.
    if let AttachmentEvent::HistoryReady { snapshot_id, .. } = event
      && previous
        .as_ref()
        .and_then(|current| current.pending_history(snapshot_id))
        .is_none()
    {
      return Ok(());
    }

    let before = lock.before_live_write(&root);
    if resume {
      resume_archive(&archived, &root)?;
    }
    private_directory(&directory)?;
    let published_archive = previous
      .as_ref()
      .is_some_and(|current| current.version == 1)
      && self.preserve_legacy(&root, identity)?;
    let has_previous = previous.is_some();
    let was_primary = previous
      .as_ref()
      .is_some_and(|current| current.identity.primary);
    let mut current = previous.unwrap_or_else(|| Current::empty(identity));
    let mut vt = emulator(&current.identity.terminal_size);
    if !checkpoint {
      drop(vt.feed_str(&current.payload));
    }
    let rewound = matches!(event, AttachmentEvent::Replace { checkpoint, .. }
      if scope.as_ref().and_then(|scope| scope.rewind_from)
        .is_some_and(|previous| checkpoint.sequence < previous));
    if rewound {
      current.write_epoch = write_epoch
        .checked_add(1)
        .ok_or_else(|| invalid("Cache write epoch exhausted"))?;
    }
    let Some(appended) = update_current(
      &mut current,
      &mut vt,
      &directory,
      events,
      has_previous && !rewound,
    )?
    else {
      lock.after_live_write(&root, before, published_archive);
      return Ok(());
    };
    // After a rewind only a full transfer can verify the new timeline.
    current.history_gap |= rewound;
    current.history_synced &= !rewound;
    current.commit_event(identity, &root, &directory, was_primary, &vt, appended)?;
    if let Some(scope) = scope {
      scope.epoch = Some(current.write_epoch);
      if checkpoint {
        scope.rewind_from = None;
      }
    }
    cleanup_data_files(&directory, Some(&current))?;
    lock.after_live_write(&root, before, published_archive);
    Ok(())
  }
  /// # Errors
  /// Returns storage or corrupt-record errors.
  pub fn load(
    &self,
    host_key: &str,
    session_id: &str,
    terminal_id: Option<&str>,
  ) -> io::Result<Option<CachedPresentation>> {
    if session_id.starts_with(ARCHIVE_ID_PREFIX) {
      return Ok(None);
    }
    let lock = self.lock()?;
    lock.maintain(RetentionGuard::maintain);
    lock.recover_archive(&self.session_path(host_key, session_id, true))?;
    for archived in [false, true] {
      let root = self.session_path(host_key, session_id, archived);
      if archived && compact_archive::is_compact(&root) {
        continue;
      }
      let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
        Err(error) => return Err(error),
      };
      let mut candidates = Vec::new();
      for entry in entries {
        let directory = entry?.path();
        if let Some(current) = read_current(&directory)?
          && terminal_id.is_none_or(|id| current.identity.terminal_id == id)
        {
          candidates.push((directory, current));
        }
      }
      candidates.sort_by_key(|(_, current)| {
        (
          !current.identity.primary,
          current.identity.terminal_id.clone(),
        )
      });
      if let Some((directory, current)) = candidates.into_iter().next() {
        let (mut lines, history_generation) = current.preview_lines(&directory)?;
        // Older archives may retain more; the renderer still receives a bounded tail.
        if lines.len() > 10_000 {
          lines.drain(..lines.len() - 10_000);
        }
        if !current.wrapped_prefix.is_empty() {
          lines.push(current.wrapped_prefix.clone());
        }
        // The disk and archive flag includes ordinary retention. A previous
        // generation covering a pending transfer is still an incomplete view.
        let complete = current.history_synced
          && current.retained_history.is_none()
          && !current.replay_truncated
          && (current.history_manifest.is_none() || history_generation.is_some());
        let history_gap = !complete && (current.history_gap || current.history_manifest.is_some());
        return Ok(Some(CachedPresentation {
          history_generation,
          terminal_id: current.identity.terminal_id,
          checkpoint: TerminalCheckpoint {
            format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
            format_version: 1,
            sequence: current.sequence,
            terminal_size: current.identity.terminal_size,
            payload: current.payload.into_bytes(),
            input_prefix: current.pending_utf8,
          },
          history: lines,
          history_gap,
          history_limited: complete && current.history_gap,
        }));
      }
    }
    Ok(None)
  }
  /// Mark dropped local output as incomplete without changing the saved screen.
  /// A fresh authoritative checkpoint is required before history can resume.
  ///
  /// # Errors
  /// Returns storage errors or an error when no live snapshot has been saved.
  pub fn mark_history_gap(&self, identity: &CacheIdentity) -> io::Result<()> {
    self.mark_gap(identity, None)
  }

  /// Marks missing history for an attachment which still owns its cache writes.
  /// # Errors
  /// Returns a storage or corrupt-record error when the cache could not be updated.
  pub fn mark_attachment_history_gap(
    &self,
    identity: &CacheIdentity,
    scope: &mut CacheWriteScope,
  ) -> io::Result<()> {
    self.mark_gap(identity, Some(scope))
  }

  fn mark_gap(
    &self,
    identity: &CacheIdentity,
    scope: Option<&mut CacheWriteScope>,
  ) -> io::Result<()> {
    if identity.session_id.starts_with(ARCHIVE_ID_PREFIX) {
      return Err(invalid("Read-only archive cannot be resumed"));
    }
    let lock = self.lock()?;
    let root = self.session_path(&identity.host_key, &identity.session_id, false);
    let directory = root.join(key(&identity.terminal_id));
    let Some(mut current) = read_current(&directory)? else {
      return Err(io::Error::new(
        io::ErrorKind::NotFound,
        "No live snapshot is available to mark incomplete",
      ));
    };
    if let Some(scope) = scope
      && *scope.epoch.get_or_insert(current.write_epoch) != current.write_epoch
    {
      return Ok(());
    }
    current.interrupt_history();
    let before = lock.before_live_write(&root);
    atomic_json(&directory.join("current.json"), &current)?;
    lock.after_live_write(&root, before, false);
    Ok(())
  }
  /// Seals all panes when the client's tab closes, retaining the live preview.
  /// # Errors
  /// Returns storage or corrupt-record errors, retaining the live cache on failure.
  pub fn archive(&self, host_key: &str, session_id: &str, reason: &str) -> io::Result<()> {
    self
      .archive_cached(host_key, session_id, reason, None, false)
      .map(|_| ())
  }

  fn archive_legacy(root: &Path, archived: &Path, reason: &str) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
      let directory = entry?.path();
      if let Some(mut current) = read_current(&directory)? {
        current.reason = Some(reason.into());
        current.archived_at_ms = now_ms();
        atomic_json(&directory.join("current.json"), &current)?;
      }
    }
    private_directory(
      archived
        .parent()
        .ok_or_else(|| invalid("Missing archive parent"))?,
    )?;
    let previous = archived.with_extension("previous");
    if archived.exists() {
      fs::rename(archived, &previous)?;
    }
    if let Err(error) = fs::rename(root, archived) {
      if previous.exists() {
        fs::rename(&previous, archived)?;
      }
      return Err(error);
    }
    #[cfg(unix)]
    sync_directory(
      archived
        .parent()
        .ok_or_else(|| invalid("Missing archive parent"))?,
    )?;
    #[cfg(unix)]
    sync_directory(
      root
        .parent()
        .ok_or_else(|| invalid("Missing live parent"))?,
    )?;
    if previous.exists() {
      fs::remove_dir_all(previous)?;
    }
    Ok(())
  }
  /// # Errors
  /// Returns storage or corrupt-record errors.
  pub fn archives(&self) -> io::Result<Vec<SessionArchive>> {
    let lock = self.lock()?;
    lock.maintain(RetentionGuard::maintain);
    let root = self.directory.join("archives");
    recover_archives(&root, &lock)?;
    if !root.exists() {
      return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(root)? {
      let path = entry?.path();
      if let Some(archive) = compact_archive::listing(&path)? {
        result.push(archive);
        continue;
      }
      let mut archive: Option<SessionArchive> = None;
      for pane in fs::read_dir(path)? {
        let directory = pane?.path();
        let Some(current) = read_current(&directory)? else {
          continue;
        };
        let record = archive.get_or_insert_with(|| SessionArchive {
          session_id: current.identity.session_id.clone(),
          host_key: current.identity.host_key.clone(),
          name: current.identity.name.clone(),
          archived_at_ms: current.archived_at_ms,
          expires_at_ms: 0,
          terminals: Vec::new(),
        });
        let history_gap = current.archive_history_gap();
        record.terminals.push(ArchivedPane {
          terminal_id: current.identity.terminal_id,
          reason: current.reason.unwrap_or_else(|| "Tab closed".into()),
          lines: Vec::new(),
          history_gap,
        });
      }
      if let Some(archive) = archive {
        result.push(archive);
      }
    }
    result.sort_by_key(|archive| std::cmp::Reverse(archive.archived_at_ms));
    Ok(result)
  }
  /// Reads a bounded page. Legacy transcripts stream directly from their file;
  /// new records normalize only their bounded physical history window.
  /// # Errors
  /// Returns storage, corrupt-record, or invalid-offset errors.
  pub fn read_archive(
    &self,
    host_key: &str,
    session_id: &str,
    terminal_id: &str,
    offset: u64,
  ) -> io::Result<Option<ArchivePage>> {
    let lock = self.lock()?;
    lock.maintain(RetentionGuard::maintain);
    let archive = self.session_path(host_key, session_id, true);
    lock.recover_archive(&archive)?;
    if compact_archive::is_compact(&archive) {
      let file = compact_archive::open(&archive)?;
      drop(lock);
      return compact_archive::read_page(file, terminal_id, offset);
    }
    let directory = archive.join(key(terminal_id));
    let Some(current) = read_current(&directory)? else {
      return Ok(None);
    };
    let materialized = if current.version == 2 {
      let mut bytes = Vec::new();
      for line in current.preview_lines(&directory)?.0 {
        serde_json::to_writer(&mut bytes, &line).map_err(io::Error::other)?;
        bytes.push(b'\n');
      }
      Some(bytes)
    } else {
      None
    };
    let history_bytes = materialized
      .as_ref()
      .map_or(current.history_bytes, |bytes| bytes.len() as u64);
    if offset > history_bytes {
      return Err(invalid("Invalid archive offset"));
    }
    let mut position = offset;
    let mut lines = Vec::new();
    if offset < history_bytes {
      let mut reader: Box<dyn BufRead> = if let Some(bytes) = materialized {
        let mut cursor = io::Cursor::new(bytes);
        cursor.seek(SeekFrom::Start(offset))?;
        Box::new(BufReader::new(cursor))
      } else {
        let mut file = File::open(directory.join("history.jsonl"))?;
        if file.metadata()?.len() < history_bytes {
          return Err(invalid("Local session history is incomplete"));
        }
        file.seek(SeekFrom::Start(offset))?;
        Box::new(BufReader::new(file.take(history_bytes - offset)))
      };
      while lines.len() < 1000 {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
          break;
        }
        position += u64::try_from(bytes).map_err(io::Error::other)?;
        lines.push(serde_json::from_str(&line).map_err(io::Error::other)?);
      }
    }
    let next_offset = (position < history_bytes).then_some(position);
    if next_offset.is_none() {
      lines.extend(archive_screen_lines(&current));
    }
    Ok(Some(ArchivePage {
      lines,
      styles: Vec::new(),
      next_offset,
      history_gap: current.archive_history_gap(),
    }))
  }

  /// # Errors
  /// Returns a filesystem error.
  pub fn delete_archive(&self, host_key: &str, session_id: &str) -> io::Result<()> {
    let lock = self.lock()?;
    let path = self.session_path(host_key, session_id, true);
    lock.recover_archive(&path)?;
    if path.exists() {
      lock.write_archive(|| fs::remove_dir_all(path))?;
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  mod retained;

  use super::*;
  struct Fixture {
    store: CacheStore,
    identity: CacheIdentity,
  }
  impl Fixture {
    fn new() -> Self {
      let directory =
        std::env::temp_dir().join(format!("ctmux-cache-test-{}", uuid::Uuid::new_v4()));
      Self::at(directory)
    }

    fn at(directory: PathBuf) -> Self {
      Self {
        store: CacheStore::new(directory),
        identity: CacheIdentity {
          host_key: "local".into(),
          session_id: "session".into(),
          terminal_id: "pane".into(),
          name: "shell".into(),
          terminal_size: TerminalSize {
            columns: 20,
            rows: 2,
            ..TerminalSize::default()
          },
          primary: true,
        },
      }
    }

    fn for_rotation() -> Self {
      Self::at(
        Path::new(env!("CARGO_MANIFEST_DIR"))
          .join("../../target/desktop-history-rotation-tests")
          .join(uuid::Uuid::new_v4().to_string()),
      )
    }
    fn output(&self, start: u64, text: &str) -> io::Result<u64> {
      let end = start + u64::try_from(text.len()).map_err(io::Error::other)?;
      self.store.apply(
        &self.identity,
        &AttachmentEvent::Advance {
          kind: crate::AdvanceKind::Raw,
          sequence_start: start,
          sequence_end: end,
          data: text.as_bytes().to_vec(),
        },
      )?;
      Ok(end)
    }
    fn checkpoint(&self, sequence: u64, text: &str, lines: &[&str]) -> io::Result<()> {
      self.store.apply(
        &self.identity,
        &self.checkpoint_event(sequence, text, lines),
      )
    }

    fn checkpoint_event(&self, sequence: u64, text: &str, lines: &[&str]) -> AttachmentEvent {
      AttachmentEvent::Replace {
        history_manifest: None,
        checkpoint: TerminalCheckpoint {
          format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
          format_version: 1,
          sequence,
          terminal_size: self.identity.terminal_size.clone(),
          payload: text.as_bytes().to_vec(),
          input_prefix: Vec::new(),
        },
        history: ctmux_proto::TerminalHistorySnapshot {
          format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
          format_version: 1,
          sequence,
          generation: 0,
          revision: 0,
          retained_bytes: 0,
          truncated: false,
          lines: lines.iter().map(|line| (*line).into()).collect(),
        },
        history_gap: false,
      }
    }
    fn presentation(&self) -> io::Result<CachedPresentation> {
      self
        .store
        .load("local", "session", Some("pane"))?
        .ok_or_else(|| invalid("Missing test presentation"))
    }
    fn directory(&self, archived: bool) -> PathBuf {
      self
        .store
        .session_path("local", "session", archived)
        .join(key("pane"))
    }
    fn current(&self) -> io::Result<Current> {
      read_current(&self.directory(false))?.ok_or_else(|| invalid("Missing current"))
    }
    fn archive_lines(&self, session_id: &str, terminal_id: &str) -> io::Result<Vec<String>> {
      let mut offset = 0;
      let mut lines = Vec::new();
      loop {
        let page = self
          .store
          .read_archive("local", session_id, terminal_id, offset)?
          .ok_or_else(|| invalid("Missing archive page"))?;
        lines.extend(page.lines);
        if let Some(next) = page.next_offset {
          assert!(next > offset);
          offset = next;
        } else {
          return Ok(lines);
        }
      }
    }
    fn archive(&self) -> io::Result<ArchivePage> {
      self.store.archive("local", "session", "Closed")?;
      self
        .store
        .read_archive("local", "session", "pane", 0)?
        .ok_or_else(|| invalid("Missing archive page"))
    }
  }
  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ignored = fs::remove_dir_all(&self.store.directory);
    }
  }

  fn snapshot_events(
    source: &avt::Vt,
    sequence: u64,
    snapshot_id: &str,
    generation: u64,
    revision: u64,
    scrollback_limit: u64,
    input_prefix: Vec<u8>,
  ) -> io::Result<(AttachmentEvent, AttachmentEvent)> {
    let mut unwrapper = avt::util::TextUnwrapper::new();
    let rows: Vec<_> = source
      .lines()
      .take(source.lines().count() - source.size().1)
      .map(|line| ctmux_core::history::capture_row(line, unwrapper.push(line).is_none()))
      .collect();
    let lines = ctmux_proto::normalize_history_rows(&rows);
    let history = ctmux_proto::TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: 1,
      sequence,
      generation,
      revision,
      retained_bytes: lines.iter().map(|line| line.len() as u64 + 1).sum(),
      truncated: false,
      lines,
    };
    let checkpoint = TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: 1,
      sequence,
      terminal_size: TerminalSize {
        columns: u16::try_from(source.size().0).map_err(io::Error::other)?,
        rows: u16::try_from(source.size().1).map_err(io::Error::other)?,
        ..TerminalSize::default()
      },
      payload: source.dump().into_bytes(),
      input_prefix,
    };
    let mut encoded = Vec::new();
    for row in &rows {
      serde_json::to_writer(&mut encoded, row).map_err(io::Error::other)?;
      encoded.push(b'\n');
    }
    let manifest = TerminalHistoryManifest {
      deferred_rows: 0,
      snapshot_id: snapshot_id.into(),
      sequence,
      generation,
      revision,
      total_rows: rows.len() as u64,
      total_bytes: encoded.len() as u64,
      total_lines: history.lines.len() as u64,
      first_line: 0,
      truncated: false,
      content_hash: key(std::str::from_utf8(&encoded).map_err(io::Error::other)?),
      scrollback_limit,
      delta: None,
    };
    let mut seed = history.clone();
    seed.lines.drain(..seed.lines.len().saturating_sub(1));
    Ok((
      AttachmentEvent::Replace {
        checkpoint: checkpoint.clone(),
        history: seed,
        history_manifest: Some(manifest),
        history_gap: false,
      },
      AttachmentEvent::HistoryReady {
        snapshot_id: snapshot_id.into(),
        rows: rows.into(),
      },
    ))
  }

  #[test]
  fn output_batch_preserves_stream_boundaries_and_replay() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("old\r\na\r\nb"));
    let (checkpoint, synced) = snapshot_events(&source, 10, "first", 0, 1, 10, vec![])?;
    let mut scope = CacheWriteScope::new(None);
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &checkpoint, &mut scope)?;
    let data = "\r\n\x1b[31m界\x1b[0m\r\nnext";
    let frames: Vec<_> = (10..)
      .zip(data.bytes())
      .map(|(start, byte)| AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: start,
        sequence_end: start + 1,
        data: vec![byte],
      })
      .collect();
    fixture
      .store
      .apply_from_attachment_batch(&fixture.identity, &frames, &mut scope)?;
    assert_eq!(fixture.current()?.replay[0].data, data.as_bytes());
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &synced, &mut scope)?;
    drop(source.feed_str(data));
    let current = fixture.current()?;
    assert_eq!(current.payload, source.dump());
    assert_eq!(current.pending_utf8, b"");
    assert_eq!(current.sequence, 10 + data.len() as u64);
    assert_eq!(
      physical_rows(
        &fixture.directory(false),
        &current.physical_history.unwrap()
      )?,
      crate::history::projection_rows(source)
    );
    Ok(())
  }

  fn raw_output(start: u64, text: &str) -> AttachmentEvent {
    AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_start: start,
      sequence_end: start + text.len() as u64,
      data: text.as_bytes().to_vec(),
    }
  }

  #[test]
  fn late_history_replays_a_whole_delta_at_its_raw_boundaries() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("old\r\na\r\nb"));
    let (checkpoint, synced) = snapshot_events(&source, 10, "first", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    let raw = "\r\x1b[2Kprogress 1\r\x1b[2Kprogress 2";
    let end = 10 + raw.len() as u64;
    let delta = AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Repaint,
      sequence_start: 10,
      sequence_end: end,
      data: b"\r\x1b[2Kprogress 2".to_vec(),
    };
    fixture.store.apply(&fixture.identity, &delta)?;
    fixture.store.apply(&fixture.identity, &delta)?;
    fixture
      .store
      .apply(&fixture.identity, &raw_output(end, "\r\nnext"))?;
    let before = fixture.current()?;
    assert_eq!(before.replay.len(), 2);
    assert_eq!(before.replay[0].delta_end, Some(end));
    assert_eq!(before.replay[1].sequence_start, end);
    fixture.store.apply(&fixture.identity, &synced)?;
    drop(source.feed_str(raw));
    drop(source.feed_str("\r\nnext"));
    let current = fixture.current()?;
    assert_eq!(current.payload, source.dump());
    assert_eq!(current.sequence, end + 6);
    assert!(current.history_synced && current.replay.is_empty());
    assert_eq!(
      physical_rows(
        &fixture.directory(false),
        &current.physical_history.unwrap()
      )?,
      crate::history::projection_rows(source)
    );
    Ok(())
  }

  #[test]
  fn screen_delta_requires_an_exact_and_compatible_baseline() -> io::Result<()> {
    let fixture = Fixture::new();
    let source = avt::Vt::new(20, 2);
    let delta = |sequence_start, data: &[u8]| AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Repaint,
      sequence_start,
      sequence_end: 64,
      data: data.to_vec(),
    };
    let apply = |event| fixture.store.apply(&fixture.identity, &event);
    assert!(apply(delta(0, b"\rabc")).is_err());
    let (checkpoint, _) = snapshot_events(&source, 10, "first", 0, 1, 10, vec![])?;
    apply(checkpoint)?;
    assert!(apply(delta(9, b"\rabc")).is_err());
    assert!(apply(delta(11, b"\rabc")).is_err());
    assert!(apply(delta(10, b"\x1b[3;1Habc")).is_err());
    assert!(apply(delta(10, b"\rabc\n")).is_err());
    assert_eq!(fixture.current()?.sequence, 10);
    apply(raw_output(10, "\x1b[4h"))?;
    assert!(apply(delta(14, b"\rabc")).is_err());
    assert_eq!(fixture.current()?.sequence, 14);
    Ok(())
  }

  #[test]
  fn batch_handles_duplicates_and_clears_without_losing_later_history() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(4, "abcd", &["older"])?;
    let clear = "\x1b[3J";
    let frames = [
      raw_output(0, "abcd"),
      raw_output(2, "cdef"),
      raw_output(6, "\r\nx\r\ny"),
      raw_output(12, &clear[..2]),
      raw_output(14, &clear[2..]),
      raw_output(16, "\r\nz\r\nlast"),
    ];
    let mut scope = CacheWriteScope::new(None);
    fixture
      .store
      .apply_from_attachment_batch(&fixture.identity, &frames, &mut scope)?;
    let saved = fixture.presentation()?;
    assert_eq!(saved.history, ["x", "y"]);
    assert!(saved.history_gap);
    assert_eq!(saved.checkpoint.sequence, 25);
    Ok(())
  }

  #[test]
  fn invalid_batch_does_not_publish_a_partial_screen() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &["older"])?;
    let mut scope = CacheWriteScope::new(None);
    let path = fixture.directory(false).join("current.json");
    let saved = fs::read(&path)?;
    for other in [raw_output(9, "gap"), fixture.checkpoint_event(1, "", &[])] {
      let frames = [raw_output(0, "a"), other];
      assert!(
        fixture
          .store
          .apply_from_attachment_batch(&fixture.identity, &frames, &mut scope)
          .is_err()
      );
      assert_eq!(fs::read(&path)?, saved);
    }
    Ok(())
  }

  #[test]
  fn history_survives_restart_and_duplicate_replay() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &["older"])?;
    let end = fixture.output(0, "one\r\ntwo\r\nthree")?;
    fixture.output(0, "one\r\ntwo\r\nthree")?;
    let reopened = CacheStore::new(fixture.store.directory.clone());
    let saved = reopened
      .load("local", "session", Some("pane"))?
      .ok_or_else(|| invalid("Missing cache"))?;
    assert_eq!(saved.history, ["older", "one"]);
    assert_eq!(saved.checkpoint.sequence, end);
    let mut vt = emulator(&saved.checkpoint.terminal_size);
    drop(vt.feed_str(std::str::from_utf8(&saved.checkpoint.payload).map_err(io::Error::other)?));
    assert_eq!(
      vt.view()
        .map(|line| line.text().trim_end().to_owned())
        .collect::<Vec<_>>(),
      ["two", "three"]
    );
    Ok(())
  }

  #[test]
  fn tui_repaints_replace_current_without_entering_history() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "shell", &["before"])?;
    let mut sequence = fixture.output(0, "\x1b[?1049h\x1b[2J\x1b[Hframe zero")?;
    for index in 1..100 {
      sequence = fixture.output(sequence, &format!("\x1b[H\x1b[2Jframe {index}"))?;
    }
    let saved = fixture.presentation()?;
    assert_eq!(saved.history, ["before"]);
    let path = fixture
      .store
      .session_path("local", "session", false)
      .join(key("pane"));
    let current = read_current(&path)?.ok_or_else(|| invalid("Missing current"))?;
    assert_eq!(current.screen_lines[0], "frame 99");
    assert!(!current.payload.contains("frame 98"));
    assert_eq!(fs::read_dir(path)?.count(), 2);
    fixture.output(sequence, "\x1b[?1049l")?;
    assert_eq!(fixture.presentation()?.history, ["before"]);
    Ok(())
  }

  #[test]
  fn archival_seals_all_panes_and_reopening_resumes_the_same_history() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "first", &["past"])?;
    let second = CacheIdentity {
      terminal_id: "second".into(),
      primary: false,
      ..fixture.identity.clone()
    };
    fixture.store.apply(
      &second,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 0,
        sequence_end: 3,
        data: b"two".to_vec(),
      },
    )?;
    fixture.store.archive("local", "session", "Closed")?;
    let records = fixture.store.archives()?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].terminals.len(), 2);
    assert_eq!(records[0].expires_at_ms, 0);
    assert_eq!(fixture.presentation()?.history, ["past"]);
    fixture.output(0, " next")?;
    assert_eq!(fixture.store.archives()?.len(), 1);
    let frozen = fixture
      .store
      .read_archive("local", "session", "pane", 0)?
      .ok_or_else(|| invalid("Missing frozen archive"))?;
    assert_eq!(frozen.lines[1], "first");
    assert_eq!(fixture.presentation()?.history, ["past"]);
    fixture.store.archive("local", "session", "Closed again")?;
    fixture.store.delete_archive("local", "session")?;
    assert_eq!(
      fixture
        .store
        .archives()?
        .into_iter()
        .map(|archive| (archive.host_key, archive.session_id))
        .collect::<Vec<_>>(),
      Vec::<(String, String)>::new()
    );
    Ok(())
  }

  #[test]
  fn interrupted_history_tail_is_rolled_back_before_the_next_commit() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &["committed"])?;
    let path = fixture
      .directory(false)
      .join(fixture.current()?.history_file.unwrap());
    OpenOptions::new()
      .append(true)
      .open(&path)?
      .write_all(b"\"uncommitted\"\n")?;
    assert_eq!(fixture.presentation()?.history, ["committed"]);
    fixture.output(0, "one\r\ntwo\r\nthree")?;
    assert_eq!(fixture.presentation()?.history, ["committed", "one"]);
    Ok(())
  }

  #[test]
  fn split_utf8_wrapped_lines_and_output_gaps_are_handled() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    fixture.checkpoint(0, "", &[])?;
    fixture.store.apply(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 0,
        sequence_end: 1,
        data: vec![0xc3],
      },
    )?;
    let reopened = CacheStore::new(fixture.store.directory.clone());
    reopened.apply(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 1,
        sequence_end: 2,
        data: vec![0xa9],
      },
    )?;
    fixture.output(2, "abcdef\r\nnext\r\nlast")?;
    assert_eq!(fixture.presentation()?.history[0], "éabcdef");
    let gap = fixture.store.apply(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 1000,
        sequence_end: 1001,
        data: vec![b'x'],
      },
    );
    assert!(gap.is_err());
    Ok(())
  }

  #[test]
  fn hosts_are_isolated_and_corrupt_current_is_not_overwritten() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &["private"])?;
    assert!(fixture.store.load("other", "session", None)?.is_none());
    let path = fixture
      .store
      .session_path("local", "session", false)
      .join(key("pane"))
      .join("current.json");
    fs::write(&path, b"invalid")?;
    assert!(fixture.output(0, "hello").is_err());
    assert_eq!(fs::read(path)?, b"invalid");
    Ok(())
  }

  #[test]
  fn archive_empty_screen_retains_the_record_without_grid_padding() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &[])?;
    let payload = fixture.presentation()?.checkpoint.payload;
    let page = fixture.archive()?;
    assert_eq!(page.lines, Vec::<String>::new());
    assert!(page.next_offset.is_none());
    let archives = fixture.store.archives()?;
    assert_eq!(archives.len(), 1);
    assert_eq!(archives[0].terminals[0].terminal_id, "pane");
    assert_eq!(archives[0].terminals[0].reason, "Closed");
    assert_eq!(fixture.presentation()?.checkpoint.payload, payload);
    Ok(())
  }

  #[test]
  fn archive_short_tail_preserves_history_blanks_and_live_presentation() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.rows = 6;
    fixture.checkpoint(0, "tail", &["before", "", "after", ""])?;
    let saved = fixture.presentation()?;
    assert_eq!(
      fixture.archive()?.lines,
      ["before", "", "after", "", "tail"]
    );
    let restored = fixture.presentation()?;
    assert_eq!(restored.history, saved.history);
    assert_eq!(restored.checkpoint.payload, saved.checkpoint.payload);
    assert_eq!(
      restored.checkpoint.terminal_size,
      saved.checkpoint.terminal_size
    );
    Ok(())
  }

  #[test]
  fn compact_archive_keeps_styled_final_lines_after_live_cache_removal() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "", &["saved history"])?;
    fixture.output(0, "\x1b[31m界abc\x1b[0m")?;
    let layout = ctmux_proto::ViewLayout::Terminal {
      terminal_id: "pane".into(),
    };
    assert!(fixture.store.archive_cached(
      "local",
      "session",
      "Exited",
      Some(layout.clone()),
      true
    )?);
    assert!(
      fixture
        .store
        .load("local", "session", Some("pane"))?
        .is_none()
    );
    let directory = fixture.store.session_path("local", "session", true);
    let archive =
      ctmux_core::history_archive::read_archive(File::open(directory.join("archive.jsonl.zst"))?)?;
    assert_eq!(archive.info.layout, Some(layout));
    assert_eq!(
      archive.panes[0].size,
      Some(fixture.identity.terminal_size.clone())
    );
    let page = fixture
      .store
      .read_archive("local", "session", "pane", 0)?
      .unwrap();
    assert_eq!(page.lines, ["saved history", "界abc"]);
    assert_eq!(page.styles.len(), 1);
    assert_eq!(page.styles[0].line, 1);
    assert_eq!(page.styles[0].spans[0].length, 4);
    assert_eq!(
      page.styles[0].spans[0].style.foreground,
      Some(ctmux_proto::TerminalColor::Indexed { index: 1 })
    );
    Ok(())
  }

  #[test]
  fn archive_tail_preserves_blank_lines_reached_by_output() -> io::Result<()> {
    for (output, expected) in [
      ("\r\n", vec!["", ""]),
      ("tail\r\n\r\n", vec!["tail", "", ""]),
      ("head\r\n\r\ntail\r\n", vec!["head", "", "tail", ""]),
    ] {
      let mut fixture = Fixture::new();
      fixture.identity.terminal_size.rows = 6;
      fixture.checkpoint(0, "", &[])?;
      fixture.output(0, output)?;
      assert_eq!(fixture.archive()?.lines, expected);
    }
    Ok(())
  }

  #[test]
  fn archive_tail_retains_content_below_a_repositioned_cursor() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.rows = 6;
    fixture.checkpoint(0, "head\r\n\r\ntail\x1b[H", &[])?;
    assert_eq!(fixture.archive()?.lines, ["head", "", "tail"]);
    Ok(())
  }

  #[test]
  fn archive_tail_joins_soft_wrapping_and_retains_interior_blank_lines() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    fixture.identity.terminal_size.rows = 6;
    fixture.checkpoint(0, "abcdef\r\n\r\nhi", &[])?;
    assert_eq!(fixture.archive()?.lines, ["abcdef", "", "hi"]);
    Ok(())
  }

  #[test]
  fn archive_tail_joins_a_partially_scrolled_logical_line() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    fixture.checkpoint(0, "", &[])?;
    fixture.output(0, "abcdefghi")?;
    assert_eq!(fixture.archive()?.lines, ["abcdefghi"]);
    Ok(())
  }

  #[test]
  fn archive_tail_keeps_primary_prefix_separate_from_alternate_screen() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    fixture.checkpoint(0, "", &[])?;
    let sequence = fixture.output(0, "abcdefghi")?;
    fixture.output(sequence, "\x1b[?1049h\x1b[HUI")?;
    assert_eq!(fixture.archive()?.lines, ["abc", "UI"]);
    Ok(())
  }

  #[test]
  fn archive_pages_retain_all_history_and_append_current_only_at_the_end() -> io::Result<()> {
    let fixture = Fixture::new();
    let lines: Vec<String> = (0..2500).map(|index| format!("line {index}")).collect();
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    fixture.checkpoint(0, "last screen", &borrowed)?;
    fixture.store.archive("local", "session", "Closed")?;
    assert_eq!(
      fixture.store.archives()?[0].terminals[0].lines,
      Vec::<String>::new()
    );
    let mut offset = 0;
    let mut all = Vec::new();
    loop {
      let page = fixture
        .store
        .read_archive("local", "session", "pane", offset)?
        .ok_or_else(|| invalid("Missing archive page"))?;
      all.extend(page.lines);
      if let Some(next) = page.next_offset {
        assert!(next > offset);
        offset = next;
      } else {
        break;
      }
    }
    assert_eq!(&all[..2500], lines);
    assert_eq!(all[2500], "last screen");
    assert_eq!(all.len(), 2501);
    Ok(())
  }

  #[test]
  fn checkpoint_at_the_saved_sequence_preserves_a_partially_wrapped_history_line() -> io::Result<()>
  {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    fixture.checkpoint(0, "", &[])?;
    let sequence = fixture.output(0, "abcdefghi")?;
    let mut source = avt::Vt::builder().size(3, 2).scrollback_limit(10).build();
    drop(source.feed_str("abcdefghi"));
    let (checkpoint, synced) = snapshot_events(&source, sequence, "wrapped", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    fixture.output(sequence, "\r\nnext\r\nlast")?;
    assert_eq!(fixture.presentation()?.history[0], "abcdefghi");
    Ok(())
  }

  #[test]
  fn authoritative_recovery_replaces_a_cached_cursor_from_the_old_session() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut original_writer = CacheWriteScope::new(None);
    let original = fixture.checkpoint_event(120, "old screen", &["newer unsaved history"]);
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &original, &mut original_writer)?;
    let replacement = fixture.checkpoint_event(60, "recovered", &["saved history"]);
    fixture.store.apply(&fixture.identity, &replacement)?;
    assert_eq!(fixture.presentation()?.checkpoint.sequence, 120);

    let mut recovery_writer = CacheWriteScope::new(Some(120));
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &replacement, &mut recovery_writer)?;
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &original, &mut original_writer)?;
    fixture
      .store
      .mark_attachment_history_gap(&fixture.identity, &mut original_writer)?;
    let recovered = fixture.presentation()?;
    assert!(recovered.history_gap);
    assert!(!recovered.history_limited);
    assert!(!fixture.current()?.replay_truncated);
    assert_eq!(recovered.checkpoint.sequence, 60);
    assert_eq!(recovered.history, ["saved history"]);
    fixture.store.apply_from_attachment(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 60,
        sequence_end: 65,
        data: b" live".to_vec(),
      },
      &mut recovery_writer,
    )?;
    assert_eq!(fixture.presentation()?.checkpoint.sequence, 65);
    Ok(())
  }

  #[test]
  fn rotation_keeps_the_latest_checkpoint_and_active_writer() -> io::Result<()> {
    let fixture = Fixture::for_rotation();
    let mut writer = CacheWriteScope::new(None);
    let checkpoint = fixture.checkpoint_event(120, "screen", &["unicode 界", "newest"]);
    fixture
      .store
      .apply_from_attachment(&fixture.identity, &checkpoint, &mut writer)?;
    let directory = fixture.directory(false);
    let history_file = directory.join(fixture.current()?.history_file.unwrap());
    let uncommitted = b"\"uncommitted\"\n";
    OpenOptions::new()
      .append(true)
      .open(&history_file)?
      .write_all(uncommitted)?;
    let saved = fixture.presentation()?;
    trim_live_history(&directory, uncommitted.len() as u64 + 1)?;
    let trimmed = fixture.presentation()?;
    assert!(!trimmed.history_gap && trimmed.history_limited);
    assert_eq!(trimmed.history, ["newest"]);
    assert_eq!(trimmed.checkpoint, saved.checkpoint);
    assert!(!history_file.exists());

    fixture.store.apply_from_attachment(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 120,
        sequence_end: 121,
        data: vec![b'x'],
      },
      &mut writer,
    )?;
    assert_eq!(fixture.presentation()?.checkpoint.sequence, 121);
    assert_eq!(fixture.presentation()?.history, ["newest"]);
    let cleared = fixture.output(121, "\x1b[3J")?;
    trim_live_history(&directory, u64::MAX)?;
    assert_eq!(fixture.presentation()?.history, Vec::<String>::new());
    assert_eq!(fixture.presentation()?.checkpoint.sequence, cleared);

    fixture.checkpoint(cleared, "", &[])?;
    fixture.output(cleared, &"界".repeat(31))?;
    let wrapped = fixture.presentation()?;
    assert_eq!(wrapped.history, [fixture.current()?.wrapped_prefix]);
    let suffix = wrapped.history[0].strip_prefix('界').unwrap();
    trim_live_history(&directory, 1)?;
    let trimmed = fixture.presentation()?;
    assert_eq!(trimmed.history, [suffix]);
    assert_eq!(trimmed.checkpoint, wrapped.checkpoint);
    Ok(())
  }

  #[test]
  fn rotation_keeps_styles_and_age_of_recent_history() -> io::Result<()> {
    let fixture = Fixture::for_rotation();
    let text = "old\r\n\x1b[31mred\x1b[0m\r\nscreen\r\ncursor";
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str(text));
    let (checkpoint, synced) =
      snapshot_events(&source, text.len() as u64, "styled", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let saved = fixture.presentation()?;
    let directory = fixture.directory(false);
    let age = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let manifest = directory.join("current.json");
    let old = fixture.current()?.physical_history.unwrap();
    for file in [&manifest, &directory.join(old.file)] {
      OpenOptions::new()
        .write(true)
        .open(file)?
        .set_modified(age)?;
    }
    trim_live_history(&directory, 1)?;

    let trimmed = fixture.presentation()?;
    assert_eq!(trimmed.checkpoint, saved.checkpoint);
    assert_eq!(trimmed.history, ["red"]);
    assert!(!trimmed.history_gap && trimmed.history_limited);
    let physical = fixture.current()?.physical_history.unwrap();
    let rows = physical_rows(&directory, &physical)?;
    assert_eq!(
      rows[0].styles[0].style.foreground,
      Some(ctmux_proto::TerminalColor::Indexed { index: 1 })
    );
    assert_eq!(manifest.metadata()?.modified()?, age);
    assert_eq!(directory.join(physical.file).metadata()?.modified()?, age);
    Ok(())
  }

  #[test]
  fn repeated_lines_are_not_duplicated_or_lost_on_reconnect() -> io::Result<()> {
    let fixture = Fixture::new();
    let text = "same\r\nsame\r\nsame\r\nsame\r\nsame";
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(2).build();
    drop(source.feed_str(text));
    for id in ["first", "reconnected"] {
      let (checkpoint, synced) = snapshot_events(&source, text.len() as u64, id, 0, 1, 2, vec![])?;
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      let count = if id == "first" { 1 } else { 2 };
      assert_eq!(fixture.presentation()?.history, vec!["same"; count]);
      fixture.store.apply(&fixture.identity, &synced)?;
      assert_eq!(fixture.presentation()?.history, ["same", "same"]);
    }
    Ok(())
  }

  #[test]
  fn preview_generation_tracks_synced_history_until_clear() -> io::Result<()> {
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("first\r\nsecond\r\nthird\r\nprompt"));
    let (checkpoint, synced) = snapshot_events(&source, 40, "first", 7, 1, 10, vec![])?;
    for clear in ["\x1b[3J", "\x1bc"] {
      let fixture = Fixture::new();
      fixture.checkpoint(1, "legacy", &["older"])?;
      assert_eq!(fixture.presentation()?.history_generation, None);
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      assert_eq!(fixture.presentation()?.history_generation, None);
      fixture.store.apply(&fixture.identity, &synced)?;
      let end = fixture.output(40, "\r\nmore")?;
      let preview = fixture.presentation()?;
      assert_eq!(preview.history_generation, Some(7));
      assert_eq!(preview.checkpoint.sequence, end);
      assert_eq!(preview.history, ["first", "second", "third"]);
      fixture.output(end, clear)?;
      let cleared = fixture.presentation()?;
      assert_eq!(cleared.history_generation, None);
      assert_eq!(cleared.history, Vec::<String>::new());
    }
    Ok(())
  }

  #[test]
  fn inconsistent_manifest_does_not_identify_a_preview() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("first\r\nsecond\r\nprompt"));
    let (checkpoint, synced) = snapshot_events(&source, 40, "first", 7, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let mut current = fixture.current()?;
    current.history_manifest.as_mut().unwrap().sequence = 41;
    atomic_json(&fixture.directory(false).join("current.json"), &current)?;
    let preview = fixture.presentation()?;
    assert_eq!(preview.history, ["first"]);
    assert_eq!(preview.history_generation, None);
    assert!(preview.history_gap && !preview.history_limited);
    Ok(())
  }

  #[test]
  fn inline_history_is_complete_until_interrupted() -> io::Result<()> {
    for limited in [false, true] {
      let fixture = Fixture::new();
      let mut inline = fixture.checkpoint_event(20, "prompt", &["retained"]);
      if let AttachmentEvent::Replace {
        history,
        history_gap,
        ..
      } = &mut inline
      {
        history.truncated = limited;
        *history_gap = true;
      }
      fixture.store.apply(&fixture.identity, &inline)?;
      let preview = fixture.presentation()?;
      assert!(!preview.history_gap);
      assert_eq!(preview.history_limited, limited);
      fixture.store.mark_history_gap(&fixture.identity)?;
      let interrupted = fixture.presentation()?;
      assert!(interrupted.history_gap && !interrupted.history_limited);
    }
    Ok(())
  }

  #[test]
  fn verified_history_supersedes_replay_gaps_but_preserves_retention() -> io::Result<()> {
    for limited in [false, true] {
      let fixture = Fixture::new();
      let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
      drop(source.feed_str("first\r\nsecond\r\nscreen\r\nprompt"));
      let (mut checkpoint, synced) = snapshot_events(&source, 40, "first", 7, 1, 10, vec![])?;
      if let AttachmentEvent::Replace {
        history_manifest: Some(manifest),
        history_gap,
        ..
      } = &mut checkpoint
      {
        manifest.truncated = limited;
        *history_gap = true;
      }
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      let pending = fixture.presentation()?;
      assert!(pending.history_gap && !pending.history_limited);
      fixture.store.apply(&fixture.identity, &synced)?;
      let complete = fixture.presentation()?;
      assert!(!complete.history_gap);
      assert_eq!(complete.history_limited, limited);
      assert_eq!(fixture.current()?.history_gap, limited);

      fixture.store.mark_history_gap(&fixture.identity)?;
      let interrupted = fixture.presentation()?;
      assert!(interrupted.history_gap && !interrupted.history_limited);
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      let reused = fixture.presentation()?;
      assert_eq!(reused.history, complete.history);
      assert!(!reused.history_gap);
      assert_eq!(reused.history_limited, limited);
      assert_eq!(fixture.archive()?.history_gap, limited);
    }
    Ok(())
  }

  #[test]
  fn retained_generation_is_unverified_until_replacement_finishes() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("first\r\nsecond\r\nscreen\r\nprompt"));
    let (first, synced) = snapshot_events(&source, 40, "first", 7, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &first)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    drop(source.feed_str("\r\nnext"));
    let (next, synced) = snapshot_events(&source, 46, "next", 7, 2, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &next)?;
    let pending = fixture.presentation()?;
    assert_eq!(pending.history_generation, Some(7));
    assert_eq!(pending.history, ["first", "second"]);
    assert!(pending.history_gap && !pending.history_limited);
    fixture.store.apply(&fixture.identity, &synced)?;
    let complete = fixture.presentation()?;
    assert!(!complete.history_gap && !complete.history_limited);
    Ok(())
  }

  #[test]
  fn matching_history_survives_a_gap_without_rewriting_its_rows() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str("\x1b[31mred\x1b[0m\r\nsecond\r\nscreen\r\nold"));
    let (first, synced) = snapshot_events(&source, 40, "first", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &first)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let file = fixture.current()?.physical_history.unwrap().file;
    let path = fixture.directory(false).join(&file);
    let age = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    OpenOptions::new()
      .write(true)
      .open(&path)?
      .set_modified(age)?;
    fixture.store.mark_history_gap(&fixture.identity)?;
    assert_eq!(fixture.presentation()?.history_generation, None);
    drop(source.feed_str("\rnew"));
    let (mut next, delayed) = snapshot_events(&source, 44, "fresh", 1, 3, 10, vec![])?;
    if let AttachmentEvent::Replace { history, .. } = &mut next {
      history.truncated = true;
    }
    fixture.store.apply(&fixture.identity, &next)?;
    let restored = fixture.presentation()?;
    assert_eq!(restored.history, ["red", "second"]);
    assert_eq!(restored.history_generation, Some(1));
    assert_eq!(restored.checkpoint.payload, source.dump().into_bytes());
    assert!(!restored.history_gap);
    let end = fixture.output(44, "!")?;
    fixture.store.apply(&fixture.identity, &delayed)?;
    let current = fixture.current()?;
    assert_eq!(current.sequence, end);
    assert_eq!(current.history_manifest.unwrap().snapshot_id, "fresh");
    assert!(current.history_synced && current.replay.is_empty());
    assert_eq!(current.physical_history.unwrap().file, file);
    assert_eq!(path.metadata()?.modified()?, age);
    Ok(())
  }

  #[test]
  fn matching_length_is_not_enough_to_reuse_changed_or_corrupt_rows() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut previous_file = None;
    for (sequence, color) in [(50, 1), (60, 2), (70, 2)] {
      let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
      drop(source.feed_str(&format!("\x1b[3{color}mitem\x1b[0m\r\nsecond\r\na\r\nb")));
      let (checkpoint, synced) =
        snapshot_events(&source, sequence, &sequence.to_string(), 0, 1, 10, vec![])?;
      if sequence == 70 {
        let path = fixture
          .directory(false)
          .join(previous_file.as_ref().unwrap());
        let bytes = fs::read_to_string(&path)?;
        fs::write(&path, bytes.replace("item", "oops"))?;
      }
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      assert!(!fixture.current()?.history_synced);
      let pending = fixture.presentation()?;
      if sequence == 60 {
        // A style change needs a fresh sync, but the previous rows remain readable.
        assert_eq!(pending.history, ["item", "second"]);
        assert_eq!(pending.history_generation, Some(0));
      } else {
        // No saved rows yet, or the old file failed its own digest check.
        assert_eq!(pending.history, ["second"]);
        assert_eq!(pending.history_generation, None);
      }
      fixture.store.apply(&fixture.identity, &synced)?;
      let physical = fixture.current()?.physical_history.unwrap();
      let rows = physical_rows(&fixture.directory(false), &physical)?;
      assert_eq!(rows[0].text, format!("{:<20}", "item"));
      assert_eq!(
        rows[0].styles[0].style.foreground,
        Some(ctmux_proto::TerminalColor::Indexed { index: color })
      );
      previous_file = Some(physical.file);
    }
    Ok(())
  }

  #[test]
  fn reuse_checks_only_the_committed_suffix_and_preserves_wrapping() -> io::Result<()> {
    let fixture = Fixture::new();
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(2).build();
    drop(source.feed_str("a\r\nb\r\nc\r\nd"));
    let (checkpoint, synced) = snapshot_events(&source, 10, "first", 0, 1, 2, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let text = "\r\nabcdefghijklmnopqrstuvwxyz\r\nnext";
    drop(source.feed_str(text));
    let end = fixture.output(10, text)?;
    let before = fixture.current()?;
    let physical = before.physical_history.unwrap();
    assert!(physical.start > 0);
    assert_ne!(before.wrapped_prefix, "");
    OpenOptions::new()
      .append(true)
      .open(fixture.directory(false).join(&physical.file))?
      .write_all(b"tail")?;
    let (checkpoint, _) = snapshot_events(&source, end, "new", 0, 2, 2, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    let current = fixture.current()?;
    assert!(current.history_synced);
    assert_eq!(current.physical_history.unwrap().file, physical.file);
    assert_eq!(current.wrapped_prefix, before.wrapped_prefix);
    Ok(())
  }

  #[test]
  fn equal_sequence_resize_and_new_generation_discard_stale_background_history() -> io::Result<()> {
    let fixture = Fixture::new();
    let text = "a\r\nb\r\nc\r\nd";
    let sequence = text.len() as u64;
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str(text));
    let (old_checkpoint, old_synced) = snapshot_events(&source, sequence, "old", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &old_checkpoint)?;
    fixture.store.apply(&fixture.identity, &old_synced)?;
    assert_eq!(fixture.presentation()?.history, ["a", "b"]);
    drop(source.resize(20, 4));
    let (resized_checkpoint, resized_synced) =
      snapshot_events(&source, sequence, "resized", 0, 2, 10, vec![])?;
    fixture
      .store
      .apply(&fixture.identity, &resized_checkpoint)?;
    fixture.store.apply(&fixture.identity, &old_synced)?;
    fixture.store.apply(&fixture.identity, &resized_synced)?;
    assert_eq!(fixture.presentation()?.history, Vec::<String>::new());
    assert_eq!(
      fixture.presentation()?.checkpoint.payload,
      source.dump().into_bytes()
    );
    assert_eq!(fixture.presentation()?.checkpoint.terminal_size.rows, 4);
    drop(source.feed_str("\x1b[3J"));
    let (cleared_checkpoint, cleared_synced) =
      snapshot_events(&source, sequence + 4, "cleared", 1, 3, 10, vec![])?;
    fixture
      .store
      .apply(&fixture.identity, &cleared_checkpoint)?;
    fixture.store.apply(&fixture.identity, &resized_synced)?;
    fixture.store.apply(&fixture.identity, &cleared_synced)?;
    assert_eq!(fixture.presentation()?.history, Vec::<String>::new());
    assert_eq!(fixture.current()?.history_manifest.unwrap().generation, 1);
    Ok(())
  }

  #[test]
  fn background_history_replays_newer_output_without_regressing_the_screen() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    let mut source = avt::Vt::builder().size(3, 2).scrollback_limit(20).build();
    drop(source.feed_str("abcdefghi"));
    let (checkpoint, synced) = snapshot_events(&source, 10, "partial", 0, 1, 20, vec![0xc3])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    let newer = "ér\r\nnext\r\nlast";
    let continuation = &newer.as_bytes()[1..];
    fixture.store.apply(
      &fixture.identity,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 10,
        sequence_end: 10 + continuation.len() as u64,
        data: continuation.to_vec(),
      },
    )?;
    drop(source.feed_str(newer));
    let before = fixture.presentation()?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let after = fixture.presentation()?;
    assert_eq!(after.checkpoint.sequence, before.checkpoint.sequence);
    assert_eq!(after.checkpoint.payload, before.checkpoint.payload);
    assert_eq!(after.checkpoint.payload, source.dump().into_bytes());
    assert_eq!(after.checkpoint.input_prefix, Vec::<u8>::new());
    let rows = crate::history::projection_rows(source);
    let mut expected = ctmux_proto::normalize_history_rows(&rows);
    let prefix = crate::history::wrapped_history_prefix(&rows);
    if !prefix.is_empty() {
      expected.push(prefix);
    }
    assert_eq!(after.history, expected);
    assert!(
      after
        .history
        .iter()
        .any(|line| line.starts_with("abcdefghi"))
    );
    assert!(fixture.current()?.replay.is_empty());
    assert!(fixture.current()?.history_synced);
    Ok(())
  }

  #[test]
  fn a_synced_cache_mirrors_the_bounded_physical_window_and_rolls_back_uncommitted_rows()
  -> io::Result<()> {
    let fixture = Fixture::new();
    let initial = "old\r\na\r\nb\r\nc";
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(2).build();
    drop(source.feed_str(initial));
    let (checkpoint, synced) =
      snapshot_events(&source, initial.len() as u64, "bounded", 0, 1, 2, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    let current = fixture.current()?;
    let physical = current.physical_history.as_ref().unwrap();
    let path = fixture.directory(false).join(&physical.file);
    OpenOptions::new()
      .append(true)
      .open(&path)?
      .write_all(b"{\"text\":\"uncommitted\",\"wrapped\":false}\n")?;
    assert_eq!(fixture.presentation()?.history, ["old", "a"]);
    let sequence = fixture.output(initial.len() as u64, "\r\nd\r\ne\r\nf\r\ng")?;
    drop(source.feed_str("\r\nd\r\ne\r\nf\r\ng"));
    assert_eq!(fixture.presentation()?.checkpoint.sequence, sequence);
    assert_eq!(fixture.presentation()?.history, ["d", "e"]);
    let preview = fixture.presentation()?;
    assert!(!preview.history_gap && preview.history_limited);
    assert_eq!(fixture.presentation()?.history_generation, Some(0));
    assert_eq!(fixture.current()?.physical_history.unwrap().rows, 2);
    assert_eq!(
      fixture.presentation()?.history,
      ctmux_proto::normalize_history_rows(&crate::history::projection_rows(source))
    );
    assert!(!fs::read_to_string(path)?.contains("uncommitted"));
    assert_eq!(fs::read_dir(fixture.directory(false))?.count(), 2);
    assert!(fixture.archive()?.history_gap);
    Ok(())
  }

  #[test]
  fn an_overrun_background_transfer_does_not_publish_guessed_history() -> io::Result<()> {
    let fixture = Fixture::new();
    let source = avt::Vt::builder().size(20, 2).scrollback_limit(2).build();
    let (checkpoint, synced) = snapshot_events(&source, 0, "slow", 0, 1, 2, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.output(0, &"x".repeat(MAX_REPLAY_BYTES + 1))?;
    let before = fixture.presentation()?;
    assert!(before.history_gap);
    assert!(!before.history_limited);
    assert!(fixture.store.apply(&fixture.identity, &synced).is_err());
    let after = fixture.presentation()?;
    assert_eq!(after.checkpoint, before.checkpoint);
    assert_eq!(after.history, before.history);
    Ok(())
  }

  #[test]
  fn synchronized_history_keeps_styles_on_disk_across_later_output() -> io::Result<()> {
    let fixture = Fixture::new();
    let initial = "\x1b[31mred界\x1b[44m\x1b[K\r\n\x1b[0mlive\r\nlast";
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(8).build();
    drop(source.feed_str(initial));
    let (checkpoint, synced) =
      snapshot_events(&source, initial.len() as u64, "colors", 0, 1, 8, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    // CacheStore::apply reopens its manifest and physical JSONL on every call.
    let next = "\r\n\x1b[38;2;12;34;56mnew\x1b[0m\r\nend";
    fixture.output(initial.len() as u64, next)?;
    drop(source.feed_str(next));
    let rows = physical_rows(
      &fixture.directory(false),
      fixture.current()?.physical_history.as_ref().unwrap(),
    )?;
    assert_eq!(rows[0].styles.len(), 2);
    assert_eq!(rows, crate::history::projection_rows(source));
    Ok(())
  }

  #[test]
  fn dense_styled_history_keeps_a_bounded_suffix_during_sync_and_later_output() -> io::Result<()> {
    use std::fmt::Write as _;

    const COLUMNS: u16 = 1024;
    const ROW_LIMIT: u64 = 512;
    let dense_rows = |first: usize, count: usize| {
      let mut output = String::new();
      for index in first..first + count {
        let label = format!("{index:04}");
        for column in 0..usize::from(COLUMNS) {
          let character = label.as_bytes().get(column).copied().unwrap_or(b'x');
          write!(output, "\x1b[{}m{}", 31 + column % 2, char::from(character)).unwrap();
        }
      }
      output
    };
    let mut sample = avt::Vt::builder().size(usize::from(COLUMNS), 2).build();
    drop(sample.feed_str(&dense_rows(0, 1)));
    let row = ctmux_core::history::capture_row(sample.view().next().unwrap(), true);
    let row_bytes = serde_json::to_vec(&row).map_err(io::Error::other)?.len() + 1;
    let initial_count = 9 * 1024 * 1024 / row_bytes + 3;
    let growth_count = 8 * 1024 * 1024 / row_bytes + 3;
    for sync_before_output in [true, false] {
      let mut fixture = Fixture::new();
      fixture.identity.terminal_size.columns = COLUMNS;
      let mut source = avt::Vt::builder()
        .size(usize::from(COLUMNS), 2)
        .scrollback_limit(usize::try_from(ROW_LIMIT).map_err(io::Error::other)?)
        .build();
      let initial = dense_rows(0, initial_count);
      drop(source.feed_str(&initial));
      let (checkpoint, synced) = snapshot_events(
        &source,
        initial.len() as u64,
        "dense",
        0,
        1,
        ROW_LIMIT,
        vec![],
      )?;
      fixture.store.apply(&fixture.identity, &checkpoint)?;
      let manifest = fixture.current()?.history_manifest.unwrap();
      assert!(manifest.total_bytes > 8 * 1024 * 1024);
      assert!(manifest.total_bytes <= MAX_PHYSICAL_HISTORY_BYTES);
      if sync_before_output {
        fixture.store.apply(&fixture.identity, &synced)?;
        let current = fixture.current()?;
        let physical = current.physical_history.as_ref().unwrap();
        assert_eq!(physical.end - physical.start, manifest.total_bytes);
        assert!(!current.history_gap);
      }
      let growth = dense_rows(initial_count, growth_count);
      assert!(growth.len() <= MAX_REPLAY_BYTES);
      let sequence = fixture.output(initial.len() as u64, &growth)?;
      drop(source.feed_str(&growth));
      if !sync_before_output {
        fixture.store.apply(&fixture.identity, &synced)?;
      }
      // Continued output must still commit after crossing the bound; otherwise
      // the cache writer repeatedly asks the daemon for the same checkpoint.
      let tail = "\x1b[0mTAIL";
      let sequence = fixture.output(sequence, tail)?;
      drop(source.feed_str(tail));
      let current = fixture.current()?;
      let physical = current.physical_history.as_ref().unwrap();
      let actual = physical_rows(&fixture.directory(false), physical)?;
      assert!(physical.end - physical.start <= MAX_PHYSICAL_HISTORY_BYTES);
      assert!(physical.end <= 2 * MAX_PHYSICAL_HISTORY_BYTES);
      assert!(physical.rows < ROW_LIMIT);
      assert_eq!(physical.partial_rows, physical.rows);
      assert_eq!(current.sequence, sequence);
      assert_eq!(current.payload, source.dump());
      assert_eq!(current.history_manifest.as_ref(), Some(&manifest));
      assert!(current.history_synced);
      assert!(current.history_gap);
      assert_eq!(
        current.wrapped_prefix,
        crate::history::wrapped_history_prefix(&actual)
      );
      let expected = crate::history::projection_rows(source);
      assert!(actual.len() < expected.len());
      assert_eq!(actual, expected[expected.len() - actual.len()..]);
    }
    Ok(())
  }

  #[test]
  fn a_wrapped_burst_rebuilds_only_the_retained_physical_prefix() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.identity.terminal_size.columns = 3;
    let mut source = avt::Vt::builder().size(3, 2).scrollback_limit(4).build();
    drop(source.feed_str("abcdefghi"));
    let (checkpoint, synced) = snapshot_events(&source, 9, "burst", 0, 1, 4, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    fixture.store.apply(&fixture.identity, &synced)?;
    fixture.output(9, &"x".repeat(512))?;
    drop(source.feed_str(&"x".repeat(512)));
    let rows = crate::history::projection_rows(source);
    assert_eq!(
      fixture.current()?.wrapped_prefix,
      crate::history::wrapped_history_prefix(&rows)
    );
    assert_eq!(
      physical_rows(
        &fixture.directory(false),
        fixture.current()?.physical_history.as_ref().unwrap()
      )?,
      rows
    );
    let preview = fixture.presentation()?;
    assert!(!preview.history_gap && preview.history_limited);
    Ok(())
  }

  #[test]
  fn dropped_output_is_marked_incomplete_until_a_fresh_checkpoint() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "screen", &["older"])?;
    let before = fixture.presentation()?;
    fixture.store.mark_history_gap(&fixture.identity)?;
    let marked = fixture.presentation()?;
    assert!(marked.history_gap);
    assert_eq!(marked.checkpoint, before.checkpoint);
    assert_eq!(marked.history, before.history);
    assert!(fixture.archive()?.history_gap);
    fixture.checkpoint(0, "fresh screen", &["authoritative"])?;
    assert!(!fixture.presentation()?.history_gap);
    assert_eq!(fixture.presentation()?.history, ["authoritative"]);
    Ok(())
  }

  #[test]
  fn a_fresh_checkpoint_recovers_corrupt_projection_storage_without_overwriting_on_failure()
  -> io::Result<()> {
    let fixture = Fixture::new();
    let initial = "older\r\na\r\nb";
    let mut source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    drop(source.feed_str(initial));
    let (checkpoint, synced) =
      snapshot_events(&source, initial.len() as u64, "initial", 0, 1, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &checkpoint)?;
    assert!(fixture.presentation()?.history_gap);
    fixture.store.apply(&fixture.identity, &synced)?;
    assert!(!fixture.presentation()?.history_gap);
    let before = fs::read(fixture.directory(false).join("current.json"))?;
    let physical = fixture.current()?.physical_history.unwrap();
    private_file(&fixture.directory(false).join(physical.file))?.set_len(physical.end - 1)?;
    assert!(fixture.presentation().is_err());
    assert!(fixture.output(initial.len() as u64, "\r\nnew").is_err());
    assert_eq!(
      fs::read(fixture.directory(false).join("current.json"))?,
      before
    );
    let (fresh_checkpoint, fresh_synced) =
      snapshot_events(&source, initial.len() as u64, "recovered", 0, 2, 10, vec![])?;
    fixture.store.apply(&fixture.identity, &fresh_checkpoint)?;
    fixture.store.apply(&fixture.identity, &fresh_synced)?;
    assert_eq!(fixture.presentation()?.history, ["older"]);
    assert_eq!(
      fixture.presentation()?.checkpoint.payload,
      source.dump().into_bytes()
    );
    Ok(())
  }

  #[test]
  fn migrating_a_legacy_archive_preserves_its_full_read_only_copy() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "old screen", &[])?;
    let directory = fixture.directory(false);
    let lines: Vec<_> = (0..12_000).map(|index| format!("old {index}")).collect();
    let (file, history_bytes) = write_lines(&directory, "history", &lines)?;
    fs::rename(directory.join(file), directory.join("history.jsonl"))?;
    let mut current = fixture.current()?;
    current.version = 1;
    current.history_file = None;
    current.history_bytes = history_bytes;
    current.history_lines = 0;
    atomic_json(&directory.join("current.json"), &current)?;
    let second_identity = CacheIdentity {
      terminal_id: "second".into(),
      primary: false,
      ..fixture.identity.clone()
    };
    let second_directory = fixture
      .store
      .session_path("local", "session", false)
      .join(key("second"));
    copy_record(&directory, &second_directory)?;
    let mut second_current = read_current(&second_directory)?.unwrap();
    second_current.identity = second_identity.clone();
    atomic_json(&second_directory.join("current.json"), &second_current)?;
    fixture
      .store
      .archive("local", "session", "Original reason")?;
    let mut current = read_current(&fixture.directory(true))?.unwrap();
    current.archived_at_ms = 123;
    atomic_json(&fixture.directory(true).join("current.json"), &current)?;
    let second_archived = fixture
      .store
      .session_path("local", "session", true)
      .join(key("second"));
    second_current.archived_at_ms = 123;
    second_current.reason = Some("Original reason".into());
    atomic_json(&second_archived.join("current.json"), &second_current)?;
    fixture.checkpoint(0, "new screen", &["recent"])?;
    let preserved_id = read_current(&second_directory)?
      .unwrap()
      .preserved_archive
      .unwrap();
    let preserved_path = fixture.store.session_path("local", &preserved_id, true);
    let rotated = preserved_path.with_extension("fixture-rotated");
    fs::rename(&preserved_path, &rotated)?;
    let source = avt::Vt::builder().size(20, 2).scrollback_limit(10).build();
    let (second_checkpoint, _) = snapshot_events(&source, 0, "second", 0, 1, 10, vec![])?;
    fixture.store.apply(&second_identity, &second_checkpoint)?;
    fs::rename(rotated, preserved_path)?;
    fixture.store.archive("local", "session", "New close")?;
    let archives = fixture.store.archives()?;
    assert_eq!(archives.len(), 2);
    let preserved = archives
      .iter()
      .find(|archive| archive.session_id.starts_with(ARCHIVE_ID_PREFIX))
      .unwrap();
    assert_eq!(preserved.name, fixture.identity.name);
    assert_eq!(preserved.archived_at_ms, 123);
    assert_eq!(preserved.terminals.len(), 2);
    assert_eq!(preserved.terminals[0].reason, "Original reason");
    let saved = fixture.archive_lines(&preserved.session_id, "pane")?;
    assert_eq!(&saved[..lines.len()], lines);
    assert_eq!(saved.last().unwrap(), "old screen");
    assert_eq!(saved.len(), 12_001);
    assert!(
      fixture
        .store
        .load("local", &preserved.session_id, None)?
        .is_none()
    );
    let readonly_identity = CacheIdentity {
      session_id: preserved.session_id.clone(),
      ..fixture.identity.clone()
    };
    assert!(
      fixture
        .store
        .apply(
          &readonly_identity,
          &AttachmentEvent::Advance {
            kind: crate::AdvanceKind::Raw,
            sequence_start: 0,
            sequence_end: 1,
            data: vec![b'x'],
          }
        )
        .is_err()
    );
    assert_eq!(
      fixture
        .store
        .read_archive("local", "session", "pane", 0)?
        .unwrap()
        .lines,
      ["recent", "new screen"]
    );
    Ok(())
  }

  #[test]
  fn root_preview_tracks_the_current_primary_pane_across_reconnects() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "old root", &[])?;
    let replacement = CacheIdentity {
      terminal_id: "new-root".into(),
      ..fixture.identity.clone()
    };
    fixture.store.apply(
      &replacement,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 0,
        sequence_end: 3,
        data: b"new".to_vec(),
      },
    )?;
    let reconnected = CacheIdentity {
      primary: false,
      ..replacement.clone()
    };
    fixture.store.apply(
      &reconnected,
      &AttachmentEvent::Advance {
        kind: crate::AdvanceKind::Raw,
        sequence_start: 3,
        sequence_end: 4,
        data: b"!".to_vec(),
      },
    )?;
    let saved = fixture
      .store
      .load("local", "session", None)?
      .ok_or_else(|| invalid("Missing primary"))?;
    assert_eq!(saved.terminal_id, replacement.terminal_id);
    Ok(())
  }

  #[test]
  fn interrupted_archive_replacement_restores_the_previous_snapshot() -> io::Result<()> {
    let fixture = Fixture::new();
    fixture.checkpoint(0, "saved", &[])?;
    fixture.store.archive("local", "session", "Closed")?;
    let path = fixture.store.session_path("local", "session", true);
    fs::rename(&path, path.with_extension("previous"))?;
    assert_eq!(fixture.store.archives()?.len(), 1);
    assert!(path.exists());
    Ok(())
  }
}
