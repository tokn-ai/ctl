//! The live history journal holds acknowledged pane updates and the workspace
//! checkpoint in one transaction. JSONL streams publish those updates separately.

mod segments;
#[cfg(test)]
mod tests;

use crate::workspace_store::MAX_WORKSPACE_BYTES;
use ctl_core::private_fs;
use ctmux_proto::{TerminalHistoryRow, validate_history_row};
use rusqlite::{Connection, OpenFlags, Row, Transaction, TransactionBehavior};
use segments::{Segment, StableSegments};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use uuid::Uuid;

const STORE_VERSION: u32 = 1;
const MAX_ROWS_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = MAX_ROWS_BYTES + 1024;
const MAX_PENDING_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SEGMENT_BYTES: u64 = 8 * 1024 * 1024;

type Rows = Vec<TerminalHistoryRow>;

pub(crate) struct PaneUpdate<'a> {
  pub session_id: &'a str,
  pub pane_id: &'a str,
  pub generation: u64,
  /// The position of the first replaceable row.
  pub next_row: u64,
  /// Finalized rows ending exactly at `next_row`. Successive updates may overlap.
  pub committed_rows: &'a [TerminalHistoryRow],
  pub retained_rows: &'a [TerminalHistoryRow],
  /// The bounded retained view omits one or more rows after the stable prefix.
  pub retained_prefix_omitted: bool,
  pub truncated: bool,
}

#[derive(Debug)]
pub(crate) struct HistoryWindow {
  pub generation: u64,
  pub next_row: u64,
  pub rows: Rows,
  pub truncated: bool,
}

pub(crate) struct HistoryStore {
  directory: PathBuf,
  connection: Mutex<Connection>,
  max_pending_bytes: u64,
  max_segment_bytes: u64,
}

impl HistoryStore {
  pub(crate) fn for_workspace(snapshot_path: &Path) -> io::Result<Self> {
    let directory = snapshot_path.with_extension("history");
    if directory == snapshot_path {
      return Err(invalid(
        "history directory conflicts with the workspace file",
      ));
    }
    ensure_directory(&directory)?;
    #[cfg(unix)]
    let directory = {
      // SQLite rejects symlinks anywhere in the path when opened with
      // NOFOLLOW. Resolve ancestors such as macOS's /var before validating
      // the store directory and opening its database.
      let parent = directory
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
      let name = directory
        .file_name()
        .ok_or_else(|| invalid("history directory has no name"))?;
      ensure_directory(parent)?;
      parent.canonicalize()?.join(name)
    };
    check_directory(&fs::symlink_metadata(&directory)?)?;
    let database = directory.join("journal.sqlite3");
    ensure_database(&database)?;
    for sidecar in ["journal.sqlite3-wal", "journal.sqlite3-shm"] {
      match fs::symlink_metadata(directory.join(sidecar)) {
        Ok(metadata) => check_file(&metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
      }
    }
    let mut connection = Connection::open_with_flags(
      database,
      OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(io::Error::other)?;
    connection
      .busy_timeout(Duration::from_secs(5))
      .map_err(io::Error::other)?;
    connection
      .execute_batch(
        "PRAGMA foreign_keys=ON;
       PRAGMA trusted_schema=OFF;
       PRAGMA auto_vacuum=INCREMENTAL;
       PRAGMA journal_mode=WAL;
       PRAGMA journal_size_limit=8388608;
       PRAGMA synchronous=FULL;",
      )
      .map_err(io::Error::other)?;
    initialize_schema(&mut connection).map_err(io::Error::other)?;
    private_fs::sync_directory(&directory)?;
    Ok(Self {
      directory,
      connection: Mutex::new(connection),
      max_pending_bytes: MAX_PENDING_BYTES,
      max_segment_bytes: MAX_SEGMENT_BYTES,
    })
  }

  pub(crate) fn workspace(&self) -> io::Result<Option<Vec<u8>>> {
    let connection = self.connection()?;
    let mut statement = connection
      .prepare("SELECT workspace FROM checkpoint WHERE id = 1")
      .map_err(io::Error::other)?;
    let mut result = statement.query([]).map_err(io::Error::other)?;
    let row = result
      .next()
      .map_err(io::Error::other)?
      .ok_or_else(|| invalid("missing history checkpoint"))?;
    let workspace = row.get_ref(0).map_err(io::Error::other)?;
    if workspace == rusqlite::types::ValueRef::Null {
      return Ok(None);
    }
    let bytes = workspace.as_blob().map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_WORKSPACE_BYTES {
      return Err(invalid("history checkpoint exceeds its size limit"));
    }
    Ok(Some(bytes.to_vec()))
  }

  /// Save a complete list of current panes and the corresponding metadata.
  #[cfg(test)]
  pub(crate) fn record(&self, workspace: &[u8], panes: &[PaneUpdate<'_>]) -> io::Result<()> {
    self.record_retaining(workspace, panes, &HashSet::new())
  }

  pub(crate) fn record_retaining(
    &self,
    workspace: &[u8],
    panes: &[PaneUpdate<'_>],
    held: &HashSet<String>,
  ) -> io::Result<()> {
    if workspace.len() as u64 > MAX_WORKSPACE_BYTES {
      return Err(invalid("history checkpoint exceeds its size limit"));
    }
    let mut pane_ids = HashSet::with_capacity(panes.len());
    let mut connection = self.connection()?;
    let transaction = connection
      .transaction_with_behavior(TransactionBehavior::Immediate)
      .map_err(io::Error::other)?;
    for pane in panes {
      if !pane_ids.insert(pane.pane_id) {
        return Err(invalid("duplicate pane in history checkpoint"));
      }
      record_pane(&transaction, pane, self.max_pending_bytes)?;
    }
    for (id, key, rows, tail) in known_panes(&transaction)? {
      if !pane_ids.contains(id.as_str()) && !held.contains(&id) {
        retire_pane(&transaction, &id, key, rows, tail)?;
      }
    }
    transaction
      .execute(
        "UPDATE checkpoint SET workspace = ?1 WHERE workspace IS NOT ?1",
        [workspace],
      )
      .map_err(io::Error::other)?;
    transaction.commit().map_err(io::Error::other)
  }

  pub(crate) fn load(&self, pane_id: &str) -> io::Result<Option<HistoryWindow>> {
    let connection = self.connection()?;
    let Some(pane) = load_pane(&connection, pane_id)? else {
      return Ok(None);
    };
    Ok(Some(HistoryWindow {
      generation: pane.generation,
      next_row: pane.next_row,
      rows: decode_rows(&pane.retained)?,
      truncated: pane.truncated || pane.retained_prefix_omitted,
    }))
  }

  fn connection(&self) -> io::Result<MutexGuard<'_, Connection>> {
    self
      .connection
      .lock()
      .map_err(|_| io::Error::other("history store lock was poisoned"))
  }
}

struct Pane {
  session_id: String,
  generation: u64,
  next_row: u64,
  retained: Vec<u8>,
  retained_prefix_omitted: bool,
  truncated: bool,
  key: Uuid,
  stable: StableSegments,
  pending_bytes: u64,
  revision: u64,
  published_revision: u64,
  tail_segment: u64,
  tail_end: u64,
}

fn load_pane(connection: &Connection, pane_id: &str) -> io::Result<Option<Pane>> {
  let mut statement = connection
    .prepare_cached(
      "SELECT session_id, generation, next_row, retained, truncated, log_key,
            stable_segment, stable_end, prior_stable_end, pending_bytes,
            revision, published_revision, tail_segment, tail_end, retained_prefix_omitted
       FROM panes WHERE pane_id = ?1",
    )
    .map_err(io::Error::other)?;
  let mut result = statement.query([pane_id]).map_err(io::Error::other)?;
  let Some(row) = result.next().map_err(io::Error::other)? else {
    return Ok(None);
  };
  let retained = row
    .get_ref(3)
    .map_err(io::Error::other)?
    .as_blob()
    .map_err(io::Error::other)?;
  if retained.len() > MAX_ROWS_BYTES {
    return Err(invalid("saved history window exceeds its size limit"));
  }
  let key: String = row.get(5).map_err(io::Error::other)?;
  let key = Uuid::parse_str(&key).map_err(|_| invalid("invalid history log key"))?;
  Ok(Some(Pane {
    session_id: row.get(0).map_err(io::Error::other)?,
    generation: read_counter(row, 1)?,
    next_row: read_counter(row, 2)?,
    retained: retained.to_vec(),
    truncated: row.get(4).map_err(io::Error::other)?,
    key,
    stable: StableSegments {
      active: read_counter(row, 6)?,
      active_end: read_counter(row, 7)?,
      prior_end: read_counter(row, 8)?,
    },
    pending_bytes: read_counter(row, 9)?,
    revision: read_counter(row, 10)?,
    published_revision: read_counter(row, 11)?,
    tail_segment: read_counter(row, 12)?,
    tail_end: read_counter(row, 13)?,
    retained_prefix_omitted: row.get(14).map_err(io::Error::other)?,
  }))
}

fn record_pane(
  transaction: &Transaction<'_>,
  update: &PaneUpdate<'_>,
  max_pending_bytes: u64,
) -> io::Result<()> {
  let incoming_start = update
    .next_row
    .checked_sub(update.committed_rows.len() as u64)
    .ok_or_else(|| invalid("history update precedes the first row"))?;
  let mut existing = load_pane(transaction, update.pane_id)?;
  if let Some(pane) = &existing {
    if update.generation < pane.generation
      || (update.generation == pane.generation && update.next_row < pane.next_row)
    {
      return Err(invalid("history update precedes the last checkpoint"));
    }
    if pane.generation != update.generation {
      retire_pane(
        transaction,
        update.pane_id,
        pane.key,
        pane.stable.active,
        pane.tail_segment,
      )?;
      existing = None;
    }
  }

  let frontier = existing.as_ref().map_or(0, |pane| pane.next_row);
  if incoming_start > frontier && !update.truncated {
    return Err(invalid(
      "history update skips rows without marking truncation",
    ));
  }
  let first = frontier.max(incoming_start);
  let (key, pending_bytes) = record_window(transaction, update, existing.as_ref())?;
  if first < update.next_row {
    let skipped = usize::try_from(first - incoming_start).map_err(io::Error::other)?;
    let rows = &update.committed_rows[skipped..];
    check_rows(rows)?;
    let frame = StableRows {
      version: STORE_VERSION,
      first_row: first,
      rows,
    };
    let bytes = encode(&frame, MAX_FRAME_BYTES)?;
    transaction
      .prepare_cached("INSERT INTO events (log_key, first_row, payload) VALUES (?1, ?2, ?3)")
      .map_err(io::Error::other)?
      .execute(rusqlite::params![
        key.to_string(),
        write_counter(first)?,
        &bytes
      ])
      .map_err(io::Error::other)?;
    let total = pending_bytes + bytes.len() as u64;
    let remaining = trim_pending(transaction, key, total, max_pending_bytes)?;
    transaction
      .prepare_cached(
        "UPDATE panes SET pending_bytes = ?1, truncated = truncated OR ?2 WHERE pane_id = ?3",
      )
      .map_err(io::Error::other)?
      .execute(rusqlite::params![
        write_counter(remaining)?,
        remaining != total,
        update.pane_id
      ])
      .map_err(io::Error::other)?;
  }
  Ok(())
}

fn record_window(
  transaction: &Transaction<'_>,
  update: &PaneUpdate<'_>,
  existing: Option<&Pane>,
) -> io::Result<(Uuid, u64)> {
  let truncated = update.truncated || existing.is_some_and(|pane| pane.truncated);
  check_rows(update.retained_rows)?;
  let retained = encode(&update.retained_rows, MAX_ROWS_BYTES)?;
  if let Some(pane) = existing {
    let changed = pane.next_row != update.next_row
      || pane.retained != retained
      || pane.truncated != truncated
      || pane.retained_prefix_omitted != update.retained_prefix_omitted;
    if changed || pane.session_id != update.session_id {
      transaction
        .prepare_cached(
          "UPDATE panes SET session_id = ?1, next_row = ?2, retained = ?3, truncated = ?4,
                            retained_prefix_omitted = ?5, revision = revision + ?6
           WHERE pane_id = ?7",
        )
        .map_err(io::Error::other)?
        .execute(rusqlite::params![
          update.session_id,
          write_counter(update.next_row)?,
          retained,
          truncated,
          update.retained_prefix_omitted,
          changed,
          update.pane_id,
        ])
        .map_err(io::Error::other)?;
    }
    Ok((pane.key, pane.pending_bytes))
  } else {
    let key = Uuid::new_v4();
    transaction
      .prepare_cached(
        "INSERT INTO panes (pane_id, session_id, generation, next_row, retained, truncated,
                          retained_prefix_omitted, log_key)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
      )
      .map_err(io::Error::other)?
      .execute(rusqlite::params![
        update.pane_id,
        update.session_id,
        write_counter(update.generation)?,
        write_counter(update.next_row)?,
        retained,
        truncated,
        update.retained_prefix_omitted,
        key.to_string(),
      ])
      .map_err(io::Error::other)?;
    Ok((key, 0))
  }
}

fn known_panes(transaction: &Transaction<'_>) -> io::Result<Vec<(String, Uuid, u64, u64)>> {
  let mut statement = transaction
    .prepare_cached("SELECT pane_id, log_key, stable_segment, tail_segment FROM panes")
    .map_err(io::Error::other)?;
  let mut rows = statement.query([]).map_err(io::Error::other)?;
  let mut panes = Vec::new();
  while let Some(row) = rows.next().map_err(io::Error::other)? {
    let key: String = row.get(1).map_err(io::Error::other)?;
    panes.push((
      row.get(0).map_err(io::Error::other)?,
      Uuid::parse_str(&key).map_err(|_| invalid("invalid history log key"))?,
      read_counter(row, 2)?,
      read_counter(row, 3)?,
    ));
  }
  Ok(panes)
}

fn retire_pane(
  transaction: &Transaction<'_>,
  id: &str,
  key: Uuid,
  rows: u64,
  tail: u64,
) -> io::Result<()> {
  if rows > 1 {
    segments::retire(transaction, key, Segment::Rows(rows - 1))?;
  }
  segments::retire(transaction, key, Segment::Rows(rows))?;
  segments::retire(transaction, key, Segment::Tail(tail))?;
  // A failed compaction may already have staged the next segments.
  segments::retire(transaction, key, Segment::Rows(rows + 1))?;
  segments::retire(transaction, key, Segment::Tail(tail + 1))?;
  transaction
    .execute("DELETE FROM panes WHERE pane_id = ?1", [id])
    .map_err(io::Error::other)?;
  Ok(())
}

fn trim_pending(
  transaction: &Transaction<'_>,
  key: Uuid,
  mut total: u64,
  limit: u64,
) -> io::Result<u64> {
  if total <= limit {
    return Ok(total);
  }
  let key = key.to_string();
  let mut statement = transaction
    .prepare_cached(
      "SELECT first_row, length(payload) FROM events WHERE log_key = ?1 ORDER BY first_row",
    )
    .map_err(io::Error::other)?;
  let mut rows = statement.query([&key]).map_err(io::Error::other)?;
  let mut cutoff = 0;
  while total > limit {
    let row = rows
      .next()
      .map_err(io::Error::other)?
      .ok_or_else(|| invalid("history event size does not match its rows"))?;
    cutoff = read_counter(row, 0)?;
    total = total
      .checked_sub(read_counter(row, 1)?)
      .ok_or_else(|| invalid("history event size does not match its rows"))?;
  }
  drop(rows);
  segments::delete_events(transaction, &key, cutoff)?;
  Ok(total)
}

fn initialize_schema(connection: &mut Connection) -> rusqlite::Result<()> {
  let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
  match transaction.pragma_query_value(None, "user_version", |row| row.get(0))? {
    STORE_VERSION => {}
    0 => {
      transaction.execute_batch(
        "CREATE TABLE checkpoint (id INTEGER PRIMARY KEY CHECK (id = 1), workspace BLOB) STRICT;
         INSERT INTO checkpoint (id) VALUES (1);
         CREATE TABLE panes (
           pane_id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
           generation INTEGER NOT NULL CHECK(generation >= 0),
           next_row INTEGER NOT NULL CHECK(next_row >= 0), retained BLOB NOT NULL,
           truncated INTEGER NOT NULL CHECK(truncated IN (0, 1)), log_key TEXT NOT NULL UNIQUE,
           retained_prefix_omitted INTEGER NOT NULL CHECK(retained_prefix_omitted IN (0, 1)),
           stable_segment INTEGER NOT NULL DEFAULT 1 CHECK(stable_segment > 0),
           stable_end INTEGER NOT NULL DEFAULT 0 CHECK(stable_end >= 0),
           prior_stable_end INTEGER NOT NULL DEFAULT 0 CHECK(prior_stable_end >= 0),
           pending_bytes INTEGER NOT NULL DEFAULT 0 CHECK(pending_bytes >= 0),
           revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
           published_revision INTEGER NOT NULL DEFAULT 0 CHECK(published_revision BETWEEN 0 AND revision),
           tail_segment INTEGER NOT NULL DEFAULT 1 CHECK(tail_segment > 0),
           tail_end INTEGER NOT NULL DEFAULT 0 CHECK(tail_end >= 0)
         ) STRICT;
         CREATE TABLE events (
           log_key TEXT NOT NULL REFERENCES panes(log_key) ON DELETE CASCADE,
           first_row INTEGER NOT NULL CHECK(first_row >= 0), payload BLOB NOT NULL,
           PRIMARY KEY(log_key, first_row)
         ) WITHOUT ROWID, STRICT;
         CREATE TABLE retired (
           log_key TEXT NOT NULL, segment INTEGER NOT NULL CHECK(segment > 0),
           tail INTEGER NOT NULL CHECK(tail IN (0, 1)),
           PRIMARY KEY(log_key, segment, tail)
         ) WITHOUT ROWID, STRICT;",
      )?;
      transaction.pragma_update(None, "user_version", STORE_VERSION)?;
    }
    _ => return Err(rusqlite::Error::InvalidQuery),
  }
  transaction.commit()
}

fn read_counter(row: &Row<'_>, index: usize) -> io::Result<u64> {
  let value: i64 = row.get(index).map_err(io::Error::other)?;
  u64::try_from(value).map_err(|_| invalid("invalid stored history counter"))
}

fn write_counter(value: u64) -> io::Result<i64> {
  i64::try_from(value).map_err(|_| invalid("history counter exceeds its storage limit"))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StableRows<T> {
  version: u32,
  first_row: u64,
  rows: T,
}

fn check_rows(rows: &[TerminalHistoryRow]) -> io::Result<()> {
  rows.iter().try_for_each(validate_history_row)
}

fn decode_rows(bytes: &[u8]) -> io::Result<Rows> {
  let rows: Rows = serde_json::from_slice(bytes)?;
  check_rows(&rows)?;
  Ok(rows)
}

fn encode(value: &impl Serialize, max: usize) -> io::Result<Vec<u8>> {
  struct BoundedBytes(Vec<u8>, usize);
  impl io::Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
      if bytes.len() > self.1 - self.0.len() {
        return Err(invalid("saved history rows exceed their size limit"));
      }
      self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
      Ok(())
    }
  }
  let mut buffer = BoundedBytes(Vec::new(), max);
  serde_json::to_writer(&mut buffer, value)?;
  Ok(buffer.0)
}

fn ensure_directory(path: &Path) -> io::Result<()> {
  let path = if path.as_os_str().is_empty() {
    Path::new(".")
  } else {
    path
  };
  match fs::symlink_metadata(path) {
    Ok(metadata) if metadata.is_dir() => return Ok(()),
    Ok(_) => {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "invalid history directory",
      ));
    }
    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
    Err(error) => return Err(error),
  }
  let parent = path
    .parent()
    .ok_or_else(|| invalid("invalid history directory"))?;
  ensure_directory(parent)?;
  match private_fs::create_directory(path) {
    Ok(()) => private_fs::sync_directory(if parent.as_os_str().is_empty() {
      Path::new(".")
    } else {
      parent
    }),
    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
    Err(error) => Err(error),
  }
}

fn check_directory(metadata: &Metadata) -> io::Result<()> {
  let private = private_fs::is_directory(metadata);
  #[cfg(unix)]
  let private = {
    use std::os::unix::fs::MetadataExt as _;
    // The six low bits are the group and other permissions.
    private && metadata.mode().trailing_zeros() >= 6
  };
  if private {
    return Ok(());
  }
  Err(io::Error::new(
    io::ErrorKind::PermissionDenied,
    "history directory must be private",
  ))
}

fn check_file(metadata: &Metadata) -> io::Result<()> {
  let private = private_fs::is_private_file(metadata);
  #[cfg(unix)]
  let private = {
    use std::os::unix::fs::MetadataExt as _;
    private && metadata.nlink() == 1
  };
  if private {
    return Ok(());
  }
  Err(io::Error::new(
    io::ErrorKind::PermissionDenied,
    "history file must be private",
  ))
}

fn ensure_database(path: &Path) -> io::Result<()> {
  // Avoid opening a second descriptor for an existing SQLite file. On Unix,
  // closing that descriptor can release process-wide SQLite locks.
  match fs::symlink_metadata(path) {
    Ok(metadata) => return check_file(&metadata),
    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
    Err(error) => return Err(error),
  }
  match private_fs::options()
    .write(true)
    .create_new(true)
    .open(path)
  {
    Ok(file) => check_file(&file.metadata()?),
    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
      check_file(&fs::symlink_metadata(path)?)
    }
    Err(error) => Err(error),
  }
}

fn open_segment(path: &Path, writable: bool) -> io::Result<File> {
  let file = private_fs::options()
    .read(true)
    .write(writable)
    .create(writable)
    .open(path)?;
  check_file(&file.metadata()?)?;
  Ok(file)
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}
