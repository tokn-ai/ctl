//! Private, per-pane history for attachments and client restart previews.

use crate::history_retention::{HistoryRetention, RetentionGuard};
use ctl_core::{paths, private_fs};
use ctmux_proto::{
  MAX_ENCODED_HISTORY_BYTES, MAX_FRAME_SIZE, TerminalCheckpoint, TerminalHistoryRow,
  validate_history_row,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
  borrow::Borrow,
  fs::{self, File},
  io::{self, BufRead as _, BufReader, BufWriter, Read, Seek, SeekFrom, Write as _},
  path::{Component, Path, PathBuf},
  time::SystemTime,
};

const PRESENTATION_VERSION: u8 = 1;
const MAX_PRESENTATION_HEADER_BYTES: usize = MAX_FRAME_SIZE;
const MAX_SCROLLBACK_ROWS: u64 = 10_000;

/// A styled primary scrollback projection and its matching live checkpoint.
#[derive(Debug, PartialEq, Eq)]
pub struct CachedScrollback {
  pub checkpoint: TerminalCheckpoint,
  pub rows: Vec<TerminalHistoryRow>,
  pub generation: u64,
  pub scrollback_limit: u64,
  pub history_gap: bool,
}

/// Opens a client-specific history cache scoped to a verified host identity.
#[derive(Clone, Debug)]
pub struct HistoryCache {
  directory: PathBuf,
  host: [u8; 32],
  retention: Option<HistoryRetention>,
}

#[derive(Clone, Copy)]
enum Record {
  Snapshot,
  Presentation,
}

impl Record {
  fn extension(self) -> &'static str {
    match self {
      Self::Snapshot => "snapshot.jsonl",
      Self::Presentation => "presentation.jsonl",
    }
  }

  fn companion(self) -> Self {
    match self {
      Self::Snapshot => Self::Presentation,
      Self::Presentation => Self::Snapshot,
    }
  }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PresentationHeader<C> {
  version: u8,
  checkpoint: C,
  generation: u64,
  scrollback_limit: u64,
  history_gap: bool,
  row_count: usize,
}

type StoredPresentation = (PresentationHeader<TerminalCheckpoint>, Vec<u8>);

impl HistoryCache {
  /// Selects a cache under the configured ctl data directory.
  /// # Errors
  /// Returns an error if the client namespace or data directory is invalid.
  pub fn for_client(client: &str, host_key: String) -> io::Result<Self> {
    let mut components = Path::new(client).components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
      return Err(invalid("invalid history cache client namespace"));
    }
    let profile = paths::directory()?;
    let directory = profile.join("ctmux").join(client).join("history");
    let mut cache = Self::new(directory, host_key);
    cache.retention = Some(HistoryRetention::for_profile(&profile));
    Ok(cache)
  }

  /// Selects a cache directory for the supplied verified host identity.
  #[must_use]
  pub fn new(directory: PathBuf, host_key: String) -> Self {
    Self {
      directory,
      host: Sha256::digest(host_key).into(),
      retention: None,
    }
  }

  pub(crate) fn load(
    &self,
    session_id: &str,
    terminal_id: &str,
    expected_hash: &str,
    expected_bytes: u64,
  ) -> io::Result<Option<Vec<u8>>> {
    if expected_bytes > MAX_ENCODED_HISTORY_BYTES as u64
      || !private_cache_directory(&self.directory)?
    {
      return Ok(None);
    }
    let _retention = self.lock_for_read()?;
    // A bounded attach can verify just the suffix of a deeper cache.
    // Leave the complete file intact for a later expansion.
    if let Some(mut file) = self.open_record(session_id, terminal_id, Record::Snapshot)?
      && let Some(start) = file.metadata()?.len().checked_sub(expected_bytes)
      && start <= MAX_ENCODED_HISTORY_BYTES as u64 - expected_bytes
    {
      file.seek(SeekFrom::Start(start))?;
      let mut bytes = Vec::new();
      file.take(expected_bytes + 1).read_to_end(&mut bytes)?;
      if matches_snapshot(&bytes, expected_hash, expected_bytes) {
        return Ok(Some(bytes));
      }
    }
    // A projection that advanced from the original snapshot may itself be the
    // next snapshot. The presentation file stores its rows in canonical JSONL.
    let Some((_, bytes)) = self.read_presentation(session_id, terminal_id, Some(expected_bytes))?
    else {
      return Ok(None);
    };
    Ok(matches_snapshot(&bytes, expected_hash, expected_bytes).then_some(bytes))
  }

  pub(crate) fn save(&self, session_id: &str, terminal_id: &str, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_ENCODED_HISTORY_BYTES {
      return Err(invalid("history snapshot exceeds the cache limit"));
    }
    self.save_record(session_id, terminal_id, Record::Snapshot, |file| {
      file.write_all(bytes)
    })
  }

  /// Loads the latest saved projection for this pane.
  /// # Errors
  /// Returns storage errors or a malformed or oversized saved projection.
  pub fn load_presentation(
    &self,
    session_id: &str,
    terminal_id: &str,
  ) -> io::Result<Option<CachedScrollback>> {
    if !private_cache_directory(&self.directory)? {
      return Ok(None);
    }
    let stored = {
      let _retention = self.lock_for_read()?;
      self.read_presentation(session_id, terminal_id, None)?
    };
    let Some((header, bytes)) = stored else {
      return Ok(None);
    };
    let mut rows = Vec::with_capacity(header.row_count);
    for record in bytes.split_inclusive(|byte| *byte == b'\n') {
      rows.push(decode_row(record)?);
      if rows.len() > header.row_count {
        return Err(invalid("cached scrollback row count differs from header"));
      }
    }
    if rows.len() != header.row_count {
      return Err(invalid("cached scrollback row count differs from header"));
    }
    Ok(Some(CachedScrollback {
      checkpoint: header.checkpoint,
      rows,
      generation: header.generation,
      scrollback_limit: header.scrollback_limit,
      history_gap: header.history_gap,
    }))
  }

  /// Keep a deeper presentation only at the same checkpoint, generation and
  /// geometry when its physical suffix agrees with every newly verified row.
  ///
  /// # Errors
  /// Returns storage errors or invalid presentation data.
  pub fn save_window(
    &self,
    session_id: &str,
    terminal_id: &str,
    presentation: &CachedScrollback,
    deferred_rows: u64,
  ) -> io::Result<()> {
    if deferred_rows > 0
      && !presentation.rows.is_empty()
      && let Ok(Some(previous)) = self.load_presentation(session_id, terminal_id)
      && previous.generation == presentation.generation
      && previous.checkpoint == presentation.checkpoint
      && previous.scrollback_limit == presentation.scrollback_limit
      && previous.rows.len() > presentation.rows.len()
      && (previous.rows.len() - presentation.rows.len()) as u64 <= deferred_rows
      && previous.rows.ends_with(&presentation.rows)
    {
      return Ok(());
    }
    self.save_presentation(session_id, terminal_id, presentation)
  }

  /// Atomically saves a bounded suffix of the scrollback and the current screen.
  /// # Errors
  /// Returns storage errors or an invalid checkpoint or physical row.
  pub fn save_presentation(
    &self,
    session_id: &str,
    terminal_id: &str,
    presentation: &CachedScrollback,
  ) -> io::Result<()> {
    let limit = usize::try_from(presentation.scrollback_limit.min(MAX_SCROLLBACK_ROWS))
      .map_err(io::Error::other)?;
    if presentation.checkpoint.payload.len() > MAX_PRESENTATION_HEADER_BYTES {
      return Err(invalid("cached checkpoint exceeds its size limit"));
    }
    let mut total = 0;
    let mut records = Vec::new();
    for row in presentation.rows.iter().rev().take(limit) {
      validate_history_row(row)?;
      let mut encoded = serde_json::to_vec(row)?;
      encoded.push(b'\n');
      if total + encoded.len() > MAX_ENCODED_HISTORY_BYTES {
        break;
      }
      total += encoded.len();
      records.push(encoded);
    }
    let header = PresentationHeader {
      version: PRESENTATION_VERSION,
      checkpoint: &presentation.checkpoint,
      generation: presentation.generation,
      scrollback_limit: presentation.scrollback_limit,
      history_gap: presentation.history_gap || records.len() < presentation.rows.len(),
      row_count: records.len(),
    };
    validate_presentation(&header)?;
    let mut header = serde_json::to_vec(&header)?;
    header.push(b'\n');
    if header.len() > MAX_PRESENTATION_HEADER_BYTES {
      return Err(invalid(
        "cached checkpoint exceeds its serialized size limit",
      ));
    }
    self.save_record(session_id, terminal_id, Record::Presentation, |file| {
      let mut writer = BufWriter::new(file);
      writer.write_all(&header)?;
      for record in records.iter().rev() {
        writer.write_all(record)?;
      }
      writer.flush()
    })
  }

  fn read_presentation(
    &self,
    session_id: &str,
    terminal_id: &str,
    expected_bytes: Option<u64>,
  ) -> io::Result<Option<StoredPresentation>> {
    let Some(file) = self.open_record(session_id, terminal_id, Record::Presentation)? else {
      return Ok(None);
    };
    let file_bytes = file.metadata()?.len();
    read_presentation_file(file, file_bytes, expected_bytes)
  }

  fn session_directory(&self, session_id: &str) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(self.host);
    hash.update(session_id.as_bytes());
    self.directory.join(hex::encode(hash.finalize()))
  }

  fn legacy_path(&self, session_id: &str, terminal_id: &str, record: Record) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(self.host);
    for id in [session_id, terminal_id] {
      hash.update((id.len() as u64).to_be_bytes());
      hash.update(id.as_bytes());
    }
    self
      .directory
      .join(hex::encode(hash.finalize()))
      .with_extension(record.extension())
  }

  fn open_record(
    &self,
    session_id: &str,
    terminal_id: &str,
    record: Record,
  ) -> io::Result<Option<File>> {
    let directory = self.session_directory(session_id);
    if private_cache_directory(&directory)?
      && let Some(file) = open_private_file(&record_path(&directory, terminal_id, record))?
    {
      return Ok(Some(file));
    }
    open_private_file(&self.legacy_path(session_id, terminal_id, record))
  }

  fn lock(&self) -> io::Result<Option<RetentionGuard>> {
    self
      .retention
      .as_ref()
      .map(HistoryRetention::lock)
      .transpose()
  }

  fn lock_for_read(&self) -> io::Result<Option<RetentionGuard>> {
    let guard = self.lock()?;
    if let Some(guard) = &guard {
      let _ = guard.maintain();
    }
    Ok(guard)
  }

  fn save_record(
    &self,
    session_id: &str,
    terminal_id: &str,
    record: Record,
    write: impl FnOnce(&mut File) -> io::Result<()>,
  ) -> io::Result<()> {
    let guard = self.lock()?;
    let directory = self.session_directory(session_id);
    let previous_bytes = guard
      .as_ref()
      .and_then(|guard| guard.before_live_write(&directory).ok());
    ensure_private_directory(&self.directory)?;
    ensure_private_directory(&directory)?;
    let path = record_path(&directory, terminal_id, record);
    publish(&path, &directory, write)?;
    if let Some(guard) = &guard {
      let migrated = self.migrate_legacy(session_id, terminal_id, record, &directory);
      // A rotation failure does not undo the atomically published record.
      let _ = match previous_bytes {
        Some(before) if !migrated => guard.after_live_write(&directory, before),
        // Old flat files are outside the session directory's accounting.
        _ => guard.after_archive_write(),
      };
    }
    Ok(())
  }

  fn migrate_legacy(
    &self,
    session_id: &str,
    terminal_id: &str,
    saved: Record,
    directory: &Path,
  ) -> bool {
    let replaced = self.legacy_path(session_id, terminal_id, saved);
    let mut changed = fs::remove_file(replaced).is_ok();
    let companion = saved.companion();
    let destination = record_path(directory, terminal_id, companion);
    if fs::symlink_metadata(&destination)
      .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
      let source = self.legacy_path(session_id, terminal_id, companion);
      if let Ok(Some(file)) = open_private_file(&source) {
        drop(file);
        changed |= fs::rename(source, destination).is_ok();
      }
    }
    if changed {
      let _ = private_fs::sync_directory(directory);
      let _ = private_fs::sync_directory(&self.directory);
    }
    changed
  }
}

/// Trims one pane's oldest cached rows while keeping its latest saved screen.
/// The caller holds the profile lock and supplies the files for this pane only.
pub(crate) fn trim_live_history(pane_files: &[PathBuf], extra_bytes: u64) -> io::Result<()> {
  if extra_bytes == 0 {
    return Ok(());
  }
  let snapshot = RotationFile::find(pane_files, Record::Snapshot)?;
  let presentation = RotationFile::find(pane_files, Record::Presentation)?
    .map(StoredRotationPresentation::read)
    .transpose()?
    .flatten();
  match (snapshot, presentation) {
    (Some(snapshot), Some(presentation)) if snapshot.modified <= presentation.record.modified => {
      let removed = snapshot.remove()?;
      presentation.trim(extra_bytes.saturating_sub(removed))?;
    }
    (Some(snapshot), Some(presentation)) => {
      let trimmed = presentation.trim(extra_bytes)?;
      snapshot.trim_snapshot(extra_bytes.saturating_sub(trimmed))?;
    }
    (Some(snapshot), None) => {
      snapshot.trim_snapshot(extra_bytes)?;
    }
    (None, Some(presentation)) => {
      presentation.trim(extra_bytes)?;
    }
    (None, None) => {}
  }
  Ok(())
}

struct RotationFile<'a> {
  path: &'a Path,
  directory: &'a Path,
  file: File,
  bytes: u64,
  modified: SystemTime,
}

impl<'a> RotationFile<'a> {
  fn find(pane_files: &'a [PathBuf], record: Record) -> io::Result<Option<Self>> {
    let Some(path) = pane_files.iter().find(|path| is_record_path(path, record)) else {
      return Ok(None);
    };
    let directory = path
      .parent()
      .ok_or_else(|| invalid("invalid history cache path"))?;
    if !private_cache_directory(directory)? {
      return Ok(None);
    }
    let Some(file) = open_private_file(path)? else {
      return Ok(None);
    };
    let metadata = file.metadata()?;
    Ok(Some(Self {
      path,
      directory,
      file,
      bytes: metadata.len(),
      modified: metadata.modified()?,
    }))
  }

  fn remove(self) -> io::Result<u64> {
    drop(self.file);
    fs::remove_file(self.path)?;
    private_fs::sync_directory(self.directory)?;
    Ok(self.bytes)
  }

  fn trim_snapshot(mut self, extra_bytes: u64) -> io::Result<()> {
    if extra_bytes == 0 || self.bytes == 0 {
      return Ok(());
    }
    if self.bytes > MAX_ENCODED_HISTORY_BYTES as u64 {
      return Err(invalid("history snapshot exceeds the cache limit"));
    }
    self.file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    self.file.read_exact(&mut last)?;
    if last[0] != b'\n' {
      return Err(invalid("incomplete cached snapshot row"));
    }
    self.file.rewind()?;
    let mut reader = BufReader::new(self.file);
    let mut removed = 0;
    while removed < extra_bytes.min(self.bytes) {
      let row_bytes = reader.skip_until(b'\n')? as u64;
      if row_bytes == 0 || row_bytes > self.bytes - removed {
        return Err(invalid("cached snapshot size changed during read"));
      }
      removed += row_bytes;
    }
    let remaining = self.bytes - removed;
    publish(self.path, self.directory, |file| {
      if io::copy(&mut reader.take(remaining + 1), file)? != remaining {
        return Err(invalid("cached snapshot size changed during read"));
      }
      file.set_modified(self.modified)
    })
  }
}

struct StoredRotationPresentation<'a> {
  record: RotationFile<'a>,
  header: PresentationHeader<TerminalCheckpoint>,
  rows: Vec<u8>,
}

impl<'a> StoredRotationPresentation<'a> {
  fn read(mut record: RotationFile<'a>) -> io::Result<Option<Self>> {
    let Some((header, rows)) = (match read_presentation_file(&mut record.file, record.bytes, None) {
      Err(error)
        if matches!(
          error.kind(),
          io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
        ) =>
      {
        None
      }
      result => result?,
    }) else {
      return Ok(None);
    };
    let mut count = 0;
    for row in rows.split_inclusive(|byte| *byte == b'\n') {
      if count == header.row_count || decode_row(row).is_err() {
        return Ok(None);
      }
      count += 1;
    }
    Ok((count == header.row_count).then_some(Self {
      record,
      header,
      rows,
    }))
  }

  fn trim(mut self, extra_bytes: u64) -> io::Result<u64> {
    if extra_bytes == 0 || self.rows.is_empty() {
      return Ok(0);
    }
    let mut removed_bytes = 0;
    for row in self.rows.split_inclusive(|byte| *byte == b'\n') {
      self.header.row_count -= 1;
      removed_bytes += row.len();
      if removed_bytes as u64 >= extra_bytes {
        break;
      }
    }
    self.header.history_gap = true;
    let mut header = serde_json::to_vec(&self.header)?;
    header.push(b'\n');
    let rows = &self.rows[removed_bytes..];
    let remaining = (header.len() + rows.len()) as u64;
    drop(self.record.file);
    publish(self.record.path, self.record.directory, |file| {
      let mut writer = BufWriter::new(&mut *file);
      writer.write_all(&header)?;
      writer.write_all(rows)?;
      writer.flush()?;
      drop(writer);
      file.set_modified(self.record.modified)
    })?;
    Ok(self.record.bytes.saturating_sub(remaining))
  }
}

fn is_record_path(path: &Path, record: Record) -> bool {
  path
    .file_name()
    .and_then(|name| name.to_str())
    .and_then(|name| name.split_once('.'))
    .is_some_and(|(hash, extension)| {
      extension == record.extension()
        && hash.len() == 64
        && hash
          .bytes()
          .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

fn read_presentation_file(
  file: impl Read + Seek,
  file_bytes: u64,
  expected_bytes: Option<u64>,
) -> io::Result<Option<StoredPresentation>> {
  let mut reader = BufReader::new(file);
  let mut header = Vec::new();
  (&mut reader)
    .take(MAX_PRESENTATION_HEADER_BYTES as u64)
    .read_until(b'\n', &mut header)?;
  if header.last() != Some(&b'\n') {
    return Err(invalid("invalid cached scrollback header"));
  }
  let rows_size = file_bytes
    .checked_sub(header.len() as u64)
    .ok_or_else(|| invalid("cached scrollback is truncated"))?;
  if expected_bytes.is_some_and(|expected| expected > rows_size) {
    return Ok(None);
  }
  if rows_size > MAX_ENCODED_HISTORY_BYTES as u64 {
    return Err(invalid("cached scrollback exceeds its size limit"));
  }
  let header: PresentationHeader<TerminalCheckpoint> = serde_json::from_slice(&header)?;
  validate_presentation(&header)?;
  let rows_size = expected_bytes.unwrap_or(rows_size);
  reader.seek(SeekFrom::Start(file_bytes - rows_size))?;
  let mut bytes = Vec::new();
  reader.take(rows_size + 1).read_to_end(&mut bytes)?;
  if bytes.len() as u64 != rows_size {
    return Err(invalid("cached scrollback size changed during read"));
  }
  Ok(Some((header, bytes)))
}

fn decode_row(record: &[u8]) -> io::Result<TerminalHistoryRow> {
  let json = record
    .strip_suffix(b"\n")
    .ok_or_else(|| invalid("incomplete cached row"))?;
  let row = serde_json::from_slice(json)?;
  validate_history_row(&row)?;
  Ok(row)
}

fn record_path(directory: &Path, terminal_id: &str, record: Record) -> PathBuf {
  directory
    .join(hex::encode(Sha256::digest(terminal_id)))
    .with_extension(record.extension())
}

fn open_private_file(path: &Path) -> io::Result<Option<File>> {
  let file = match private_fs::options().read(true).open(path) {
    Ok(file) => file,
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
    Err(error) => return Err(error),
  };
  if !private_fs::is_private_file(&file.metadata()?) {
    return Err(permission("history cache file must be private"));
  }
  Ok(Some(file))
}

fn publish(
  path: &Path,
  directory: &Path,
  write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
  let temporary = directory.join(format!(".next-{}", uuid::Uuid::new_v4()));
  let mut file = private_fs::options()
    .write(true)
    .create_new(true)
    .open(&temporary)?;
  let result = (|| {
    write(&mut file)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    private_fs::sync_directory(directory)
  })();
  if result.is_err() {
    let _ignored = fs::remove_file(temporary);
  }
  result
}

fn validate_presentation<C: Borrow<TerminalCheckpoint>>(
  header: &PresentationHeader<C>,
) -> io::Result<()> {
  let checkpoint = header.checkpoint.borrow();
  let columns = usize::from(checkpoint.terminal_size.columns);
  let rows = usize::from(checkpoint.terminal_size.rows);
  let limits = avt::StateLimits::default();
  if header.version != PRESENTATION_VERSION
    || !checkpoint.is_supported()
    || columns == 0
    || rows == 0
    || columns > limits.max_cols
    || rows > limits.max_rows
    || header.scrollback_limit > MAX_SCROLLBACK_ROWS
    || header.row_count as u64 > header.scrollback_limit
    || columns * (rows + header.row_count) > limits.max_cells
    || checkpoint.input_prefix.len() > 3
    || std::str::from_utf8(&checkpoint.payload).is_err()
  {
    return Err(invalid("invalid cached scrollback presentation"));
  }
  Ok(())
}

fn matches_snapshot(bytes: &[u8], hash: &str, size: u64) -> bool {
  bytes.len() as u64 == size && hex::encode(Sha256::digest(bytes)) == hash
}

fn private_cache_directory(path: &Path) -> io::Result<bool> {
  let metadata = match fs::symlink_metadata(path) {
    Ok(metadata) => metadata,
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
    Err(error) => return Err(error),
  };
  let private = private_fs::is_directory(&metadata);
  #[cfg(unix)]
  let private = {
    use std::os::unix::fs::PermissionsExt as _;
    // The six low bits are the group and other permissions.
    private && metadata.permissions().mode().trailing_zeros() >= 6
  };
  if !private {
    return Err(permission("history cache directory must be private"));
  }
  Ok(true)
}

fn ensure_private_directory(path: &Path) -> io::Result<()> {
  if !private_cache_directory(path)? {
    create_directories(path)?;
    if !private_cache_directory(path)? {
      return Err(permission("history cache directory is unavailable"));
    }
  }
  Ok(())
}

fn create_directories(path: &Path) -> io::Result<()> {
  if path.as_os_str().is_empty() || path.is_dir() {
    return Ok(());
  }
  let parent = path
    .parent()
    .ok_or_else(|| invalid("invalid history cache path"))?;
  create_directories(parent)?;
  match private_fs::create_directory(path) {
    Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
    result => result,
  }
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

fn permission(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{
    TERMINAL_CHECKPOINT_FORMAT, TERMINAL_CHECKPOINT_FORMAT_VERSION, TerminalColor,
    TerminalHistoryStyleSpan, TerminalSize, TerminalStyle,
  };
  use std::time::{Duration, UNIX_EPOCH};

  struct Fixture(PathBuf);

  impl Fixture {
    fn new() -> Self {
      Self(
        Path::new(env!("CARGO_MANIFEST_DIR"))
          .join("../../target/client-history-cache-tests")
          .join(uuid::Uuid::new_v4().to_string()),
      )
    }

    fn cache(&self, host: &str) -> HistoryCache {
      HistoryCache::new(self.0.clone(), host.to_owned())
    }
  }

  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ignored = fs::remove_dir_all(&self.0);
    }
  }

  fn styled_row(text: &str) -> TerminalHistoryRow {
    TerminalHistoryRow {
      text: text.into(),
      wrapped: false,
      styles: vec![TerminalHistoryStyleSpan {
        start: 0,
        length: 1,
        style: TerminalStyle {
          foreground: Some(TerminalColor::Rgb {
            red: 10,
            green: 20,
            blue: 30,
          }),
          background: Some(TerminalColor::Indexed { index: 4 }),
          ..TerminalStyle::default()
        },
      }],
    }
  }

  fn canonical_row(row: &TerminalHistoryRow) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(row).unwrap();
    bytes.push(b'\n');
    bytes
  }

  fn styled_preview(text: &str) -> CachedScrollback {
    CachedScrollback {
      checkpoint: TerminalCheckpoint {
        format: TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 4,
        terminal_size: TerminalSize::default(),
        payload: b"screen".to_vec(),
        input_prefix: Vec::new(),
      },
      rows: vec![styled_row(text)],
      generation: 2,
      scrollback_limit: 100,
      history_gap: true,
    }
  }

  #[test]
  fn shallow_cache_hits_read_only_a_verified_suffix_and_keep_the_deeper_file() -> io::Result<()> {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote");
    let mut deeper = styled_preview("current");
    deeper.rows.insert(0, styled_row("older"));
    let short = styled_preview("current");
    let full: Vec<u8> = deeper.rows.iter().flat_map(canonical_row).collect();
    let suffix = canonical_row(&short.rows[0]);
    let hash = hex::encode(Sha256::digest(&suffix));
    let size = suffix.len() as u64;
    cache.save("session", "data", &full)?;
    cache.save_presentation("session", "view", &deeper)?;
    for id in ["data", "view"] {
      assert_eq!(
        cache.load("session", id, &hash, size)?,
        Some(suffix.clone())
      );
      assert!(cache.load("session", id, &"0".repeat(64), size)?.is_none());
      assert_eq!(
        cache.load(
          "session",
          id,
          &hex::encode(Sha256::digest(&full)),
          full.len() as u64
        )?,
        Some(full.clone())
      );
    }
    cache.save_window("session", "view", &short, 1)?;
    assert_eq!(cache.load_presentation("session", "view")?, Some(deeper));
    let mut cleared = short;
    cleared.generation += 1;
    cache.save_window("session", "view", &cleared, 1)?;
    assert_eq!(cache.load_presentation("session", "view")?, Some(cleared));
    Ok(())
  }

  #[test]
  fn cache_reopens_styled_projection_and_matches_its_canonical_rows() -> io::Result<()> {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote-one");
    let previous = canonical_row(&styled_row("older"));
    cache.save("session", "pane", &previous)?;
    let preview = styled_preview("newer");
    cache.save_presentation("session", "pane", &preview)?;

    let cache = fixture.cache("remote-one");
    assert_eq!(cache.load_presentation("session", "pane")?, Some(preview));
    let newest = canonical_row(&styled_row("newer"));
    let hash = hex::encode(Sha256::digest(&newest));
    let size = newest.len() as u64;
    assert_eq!(cache.load("session", "pane", &hash, size)?, Some(newest));
    assert!(
      cache
        .load("session", "another-pane", &hash, size)?
        .is_none()
    );
    assert!(
      fixture
        .cache("remote-two")
        .load("session", "pane", &hash, size)?
        .is_none()
    );
    Ok(())
  }

  #[test]
  fn flat_history_is_readable_and_the_next_save_groups_both_records() -> io::Result<()> {
    let fixture = Fixture::new();
    let root = fixture.0.join("ctmux");
    let mut cache = HistoryCache::new(root.join("tui/history"), "remote-one".into());
    let session = "session";
    let pane = "pane";
    let directory = cache.session_directory(session);
    let snapshot = canonical_row(&styled_row("from the old cache"));
    let hash = hex::encode(Sha256::digest(&snapshot));
    let preview = styled_preview("styled legacy preview");
    cache.save(session, pane, &snapshot)?;
    cache.save_presentation(session, pane, &preview)?;
    for record in [Record::Snapshot, Record::Presentation] {
      fs::rename(
        record_path(&directory, pane, record),
        cache.legacy_path(session, pane, record),
      )?;
    }
    cache.retention = Some(HistoryRetention::with_limits(root, 0, 0));
    assert_eq!(
      cache.load(session, pane, &hash, snapshot.len() as u64)?,
      Some(snapshot)
    );
    assert_eq!(cache.load_presentation(session, pane)?, Some(preview));

    cache.save(session, pane, b"new snapshot\n")?;
    for record in [Record::Snapshot, Record::Presentation] {
      assert!(record_path(&directory, pane, record).is_file());
      assert!(!cache.legacy_path(session, pane, record).exists());
    }
    assert_eq!(
      cache.load_presentation(session, pane)?,
      Some(styled_preview("styled legacy preview"))
    );
    Ok(())
  }

  #[test]
  fn snapshot_requires_matching_bytes_and_hash() -> io::Result<()> {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote-one");
    let bytes = canonical_row(&styled_row("expected"));
    let hash = hex::encode(Sha256::digest(&bytes));
    let size = bytes.len() as u64;
    cache.save("session", "pane", &bytes)?;
    assert_eq!(cache.load("session", "pane", &hash, size)?, Some(bytes));
    assert!(cache.load("session", "pane", &hash, size - 1)?.is_none());

    let corrupt = canonical_row(&styled_row("corrupt!"));
    assert_eq!(corrupt.len() as u64, size);
    cache.save("session", "pane", &corrupt)?;
    assert!(cache.load("session", "pane", &hash, size)?.is_none());
    Ok(())
  }

  #[test]
  fn snapshot_without_a_presentation_keeps_a_suffix_of_complete_rows() -> io::Result<()> {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote-one");
    let old = canonical_row(&styled_row("old snapshot row"));
    let recent = canonical_row(&styled_row("new snapshot row"));
    let original = [&old[..], &recent[..]].concat();
    let hash = hex::encode(Sha256::digest(&original));
    cache.save("session", "pane", &original)?;
    let snapshot = record_path(
      &cache.session_directory("session"),
      "pane",
      Record::Snapshot,
    );
    let modified = UNIX_EPOCH + Duration::from_secs(10);
    private_fs::options()
      .write(true)
      .open(&snapshot)?
      .set_modified(modified)?;

    trim_live_history(std::slice::from_ref(&snapshot), 1)?;

    assert_eq!(fs::read(&snapshot)?, recent);
    assert_eq!(fs::metadata(&snapshot)?.modified()?, modified);
    assert!(
      cache
        .load("session", "pane", &hash, original.len() as u64)?
        .is_none()
    );
    let hash = hex::encode(Sha256::digest(&recent));
    assert_eq!(
      cache.load("session", "pane", &hash, recent.len() as u64)?,
      Some(recent)
    );
    Ok(())
  }

  #[test]
  fn trims_old_snapshot_and_projection_prefix_without_changing_the_saved_screen() -> io::Result<()>
  {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote-one");
    let old = styled_row("old row");
    let snapshot_rows = canonical_row(&old);
    let mut presentation = styled_preview("new styled row");
    presentation.history_gap = false;
    presentation.rows.insert(0, old);
    cache.save("session", "pane", &snapshot_rows)?;
    cache.save_presentation("session", "pane", &presentation)?;
    let directory = cache.session_directory("session");
    let snapshot = record_path(&directory, "pane", Record::Snapshot);
    let projection = record_path(&directory, "pane", Record::Presentation);
    private_fs::options()
      .write(true)
      .open(&snapshot)?
      .set_modified(UNIX_EPOCH + Duration::from_secs(10))?;
    let modified = UNIX_EPOCH + Duration::from_secs(20);
    private_fs::options()
      .write(true)
      .open(&projection)?
      .set_modified(modified)?;

    trim_live_history(
      &[snapshot.clone(), projection.clone()],
      snapshot_rows.len() as u64 + 1,
    )?;

    assert!(!snapshot.exists());
    assert_eq!(fs::metadata(&projection)?.modified()?, modified);
    presentation.history_gap = true;
    presentation.rows.remove(0);
    assert_eq!(
      cache.load_presentation("session", "pane")?,
      Some(presentation)
    );
    Ok(())
  }
}
