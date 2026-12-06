//! Private, per-pane history for attachments and client restart previews.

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
  io::{self, BufRead as _, BufReader, BufWriter, Read as _, Write as _},
  path::{Component, Path, PathBuf},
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

impl HistoryCache {
  /// Selects a cache under the configured ctl data directory.
  /// # Errors
  /// Returns an error if the client namespace or data directory is invalid.
  pub fn for_client(client: &str, host_key: String) -> io::Result<Self> {
    let mut components = Path::new(client).components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
      return Err(invalid("invalid history cache client namespace"));
    }
    Ok(Self::new(
      paths::directory()?
        .join("ctmux")
        .join(client)
        .join("history"),
      host_key,
    ))
  }

  /// Selects a cache directory for the supplied verified host identity.
  #[must_use]
  pub fn new(directory: PathBuf, host_key: String) -> Self {
    Self {
      directory,
      host: Sha256::digest(host_key).into(),
    }
  }

  pub(crate) fn load(
    &self,
    session_id: &str,
    terminal_id: &str,
    expected_hash: &str,
    expected_bytes: u64,
  ) -> io::Result<Option<Vec<u8>>> {
    if expected_bytes > MAX_ENCODED_HISTORY_BYTES as u64 {
      return Ok(None);
    }
    let snapshot = self.path(session_id, terminal_id, "snapshot.jsonl");
    if let Some(file) = self.open(&snapshot)?
      && file.metadata()?.len() == expected_bytes
    {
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
    let path = self.path(session_id, terminal_id, "snapshot.jsonl");
    self.publish(&path, |file| file.write_all(bytes))
  }

  /// Loads the latest saved projection for this pane.
  /// # Errors
  /// Returns storage errors or a malformed or oversized saved projection.
  pub fn load_presentation(
    &self,
    session_id: &str,
    terminal_id: &str,
  ) -> io::Result<Option<CachedScrollback>> {
    let Some((header, bytes)) = self.read_presentation(session_id, terminal_id, None)? else {
      return Ok(None);
    };
    let mut rows = Vec::with_capacity(header.row_count);
    for record in bytes.split_inclusive(|byte| *byte == b'\n') {
      let json = record
        .strip_suffix(b"\n")
        .ok_or_else(|| invalid("incomplete cached row"))?;
      let row = serde_json::from_slice(json)?;
      validate_history_row(&row)?;
      rows.push(row);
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
    let path = self.path(session_id, terminal_id, "presentation.jsonl");
    self.publish(&path, |file| {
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
  ) -> io::Result<Option<(PresentationHeader<TerminalCheckpoint>, Vec<u8>)>> {
    let path = self.path(session_id, terminal_id, "presentation.jsonl");
    let Some(file) = self.open(&path)? else {
      return Ok(None);
    };
    let file_bytes = file.metadata()?.len();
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
    if expected_bytes.is_some_and(|expected| expected != rows_size) {
      return Ok(None);
    }
    if rows_size > MAX_ENCODED_HISTORY_BYTES as u64 {
      return Err(invalid("cached scrollback exceeds its size limit"));
    }
    let header: PresentationHeader<TerminalCheckpoint> = serde_json::from_slice(&header)?;
    validate_presentation(&header)?;
    let mut bytes = Vec::new();
    reader.take(rows_size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != rows_size {
      return Err(invalid("cached scrollback size changed during read"));
    }
    Ok(Some((header, bytes)))
  }

  fn path(&self, session_id: &str, terminal_id: &str, extension: &str) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(self.host);
    for id in [session_id, terminal_id] {
      hash.update((id.len() as u64).to_be_bytes());
      hash.update(id.as_bytes());
    }
    self
      .directory
      .join(hex::encode(hash.finalize()))
      .with_extension(extension)
  }

  fn open(&self, path: &Path) -> io::Result<Option<File>> {
    if !private_cache_directory(&self.directory)? {
      return Ok(None);
    }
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
    &self,
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
  ) -> io::Result<()> {
    if !private_cache_directory(&self.directory)? {
      create_directories(&self.directory)?;
      if !private_cache_directory(&self.directory)? {
        return Err(permission("history cache directory is unavailable"));
      }
    }
    let temporary = self
      .directory
      .join(format!(".next-{}", uuid::Uuid::new_v4()));
    let mut file = private_fs::options()
      .write(true)
      .create_new(true)
      .open(&temporary)?;
    let result = (|| {
      write(&mut file)?;
      file.sync_all()?;
      drop(file);
      fs::rename(&temporary, path)?;
      private_fs::sync_directory(&self.directory)
    })();
    if result.is_err() {
      let _ignored = fs::remove_file(temporary);
    }
    result
  }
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

  #[test]
  fn cache_reopens_styled_projection_and_matches_its_canonical_rows() -> io::Result<()> {
    let fixture = Fixture::new();
    let cache = fixture.cache("remote-one");
    let previous = canonical_row(&styled_row("older"));
    cache.save("session", "pane", &previous)?;
    let preview = CachedScrollback {
      checkpoint: TerminalCheckpoint {
        format: TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 4,
        terminal_size: TerminalSize::default(),
        payload: b"screen".to_vec(),
        input_prefix: Vec::new(),
      },
      rows: vec![styled_row("newer")],
      generation: 2,
      scrollback_limit: 100,
      history_gap: true,
    };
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
}
