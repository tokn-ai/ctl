use super::{
  ArchiveLineStyles, ArchivePage, CacheStore, Current, archive_screen, atomic_json, history,
  invalid, now_ms, physical_rows, private_directory, read_current, recover_archive,
};
use crate::archive::{ArchivedPane, SessionArchive};
use ctmux_core::{
  history::capture_row,
  history_archive::{
    Archive, ArchiveInfo, ArchivePane, finalize_rows, read_pane_page, save_archive,
  },
};
use ctmux_proto::{TerminalHistoryRow, ViewLayout};
use std::{
  fs::{self, File},
  io,
  path::Path,
};

const ARCHIVE_FILE: &str = "archive.jsonl.zst";
const LISTING_FILE: &str = "listing.json";
const PAGE_LINES: usize = 1_000;
const PAGE_BYTES: usize = 256 * 1024;

pub(super) fn is_compact(path: &Path) -> bool {
  path.join(ARCHIVE_FILE).is_file()
}

pub(super) fn open(path: &Path) -> io::Result<File> {
  File::open(path.join(ARCHIVE_FILE))
}

pub(super) fn listing(path: &Path) -> io::Result<Option<SessionArchive>> {
  if !is_compact(path) {
    return Ok(None);
  }
  serde_json::from_reader(File::open(path.join(LISTING_FILE))?)
    .map(Some)
    .map_err(io::Error::other)
}

fn archive_listing(archive: &Archive) -> SessionArchive {
  SessionArchive {
    host_key: archive.info.host_key.clone().unwrap_or_default(),
    session_id: archive.info.session_id.clone(),
    name: archive.info.name.clone(),
    archived_at_ms: archive.info.archived_at_ms,
    expires_at_ms: archive.info.expires_at_ms.unwrap_or_default(),
    terminals: archive
      .panes
      .iter()
      .map(|pane| ArchivedPane {
        terminal_id: pane.terminal_id.clone(),
        reason: pane
          .reason
          .clone()
          .or_else(|| archive.info.reason.clone())
          .unwrap_or_default(),
        lines: Vec::new(),
        history_gap: pane.history_gap,
      })
      .collect(),
  }
}

fn publish(path: &Path, archive: &Archive) -> io::Result<()> {
  let parent = path
    .parent()
    .ok_or_else(|| invalid("Missing archive parent"))?;
  private_directory(parent)?;
  let staging = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
  private_directory(&staging)?;
  let result = (|| {
    save_archive(&staging.join(ARCHIVE_FILE), archive)?;
    atomic_json(&staging.join(LISTING_FILE), &archive_listing(archive))?;
    let previous = path.with_extension("previous");
    if path.exists() {
      fs::rename(path, &previous)?;
    }
    if let Err(error) = fs::rename(&staging, path) {
      recover_archive(path)?;
      return Err(error);
    }
    #[cfg(unix)]
    super::sync_directory(parent)?;
    recover_archive(path)
  })();
  if result.is_err() {
    let _ignored = fs::remove_dir_all(staging);
  }
  result
}

pub(super) fn read_page(
  file: File,
  terminal_id: &str,
  offset: u64,
) -> io::Result<Option<ArchivePage>> {
  let Some(page) = read_pane_page(file, terminal_id, offset, PAGE_LINES, PAGE_BYTES)? else {
    return Ok(None);
  };
  let mut lines = Vec::with_capacity(page.rows.len());
  let mut styles = Vec::new();
  for row in page.rows {
    if !row.styles.is_empty() {
      styles.push(ArchiveLineStyles {
        line: lines.len(),
        spans: row.styles,
      });
    }
    lines.push(row.text);
  }
  Ok(Some(ArchivePage {
    lines,
    styles,
    next_offset: page.next_offset,
    history_gap: page.history_gap,
  }))
}

fn archived_rows(directory: &Path, current: &Current) -> io::Result<Vec<TerminalHistoryRow>> {
  let plain = |text| TerminalHistoryRow {
    text,
    wrapped: false,
    styles: Vec::new(),
  };
  let mut rows = if let Some(physical) = &current.physical_history {
    physical_rows(directory, physical)?
  } else {
    let mut rows = match current.retained_preview(directory)? {
      Some(rows) => rows,
      None => history(directory, current, None)?
        .into_iter()
        .map(plain)
        .collect(),
    };
    if !current.wrapped_prefix.is_empty() {
      rows.push(TerminalHistoryRow {
        wrapped: true,
        ..plain(current.wrapped_prefix.clone())
      });
    }
    rows
  };
  let terminal = archive_screen(current);
  let mut screen = terminal
    .view()
    .map(|line| capture_row(line, line.is_wrapped()))
    .collect::<Vec<_>>();
  let last_content = screen
    .iter()
    .rposition(|row| row.wrapped || !row.styles.is_empty() || !row.text.trim_end().is_empty());
  let cursor = terminal.cursor();
  let alternate = terminal.active_buffer_type() == avt::terminal::BufferType::Alternate;
  let continued = !alternate && rows.last().is_some_and(|row| row.wrapped);
  if last_content.is_none() && cursor == (0, 0) && !continued {
    screen.clear();
  } else {
    screen.truncate(cursor.row.max(last_content.unwrap_or(0)) + 1);
  }
  if alternate {
    // The primary scroll's unfinished line cannot continue in the alternate viewport.
    let mut complete = finalize_rows(rows);
    complete.extend(finalize_rows(screen));
    return Ok(complete);
  }
  rows.extend(screen);
  Ok(finalize_rows(rows))
}

fn remove_live(root: &Path, discard: bool) -> io::Result<()> {
  if discard && root.exists() {
    fs::remove_dir_all(root)?;
    #[cfg(unix)]
    super::sync_directory(
      root
        .parent()
        .ok_or_else(|| invalid("Missing live parent"))?,
    )?;
  }
  Ok(())
}

impl CacheStore {
  /// Discards the live projection only when a compact archive is already published.
  ///
  /// # Errors
  /// Returns a storage error if the archive or live projection cannot be checked or updated.
  pub fn retire_live_after_archive(&self, host_key: &str, session_id: &str) -> io::Result<bool> {
    let lock = self.lock()?;
    let archived = self.session_path(host_key, session_id, true);
    lock.recover_archive(&archived)?;
    if !is_compact(&archived) {
      return Ok(false);
    }
    let live = self.session_path(host_key, session_id, false);
    if live.exists() {
      lock.write_archive(|| remove_live(&live, true))?;
    }
    Ok(true)
  }

  /// Publishes an immutable archive of the local projection before removing a finished live cache.
  /// Returns false when there is neither a local projection nor an existing archive.
  ///
  /// # Errors
  /// Returns storage or corrupt-record errors, retaining the live cache on commit failure.
  pub fn archive_cached(
    &self,
    host_key: &str,
    session_id: &str,
    reason: &str,
    layout: Option<ViewLayout>,
    discard_live: bool,
  ) -> io::Result<bool> {
    let lock = self.lock()?;
    let archived = self.session_path(host_key, session_id, true);
    lock.recover_archive(&archived)?;
    let root = self.session_path(host_key, session_id, false);
    if !root.exists() {
      return Ok(archived.exists());
    }
    let mut cached = Vec::new();
    for entry in fs::read_dir(&root)? {
      let directory = entry?.path();
      if let Some(current) = read_current(&directory)? {
        cached.push((directory, current));
      }
    }
    if cached.is_empty() {
      return Ok(archived.exists());
    }
    if cached.iter().any(|(_, current)| current.version == 1) {
      // Old unbounded records keep their streaming reader and migration behavior.
      lock.write_archive(|| Self::archive_legacy(&root, &archived, reason))?;
      return Ok(true);
    }
    cached.sort_by(|(_, left), (_, right)| {
      (!left.identity.primary, &left.identity.terminal_id)
        .cmp(&(!right.identity.primary, &right.identity.terminal_id))
    });
    let name = cached[0].1.identity.name.clone();
    let panes = cached
      .into_iter()
      .map(|(directory, current)| -> io::Result<_> {
        Ok(ArchivePane {
          rows: archived_rows(&directory, &current)?,
          terminal_id: current.identity.terminal_id,
          name: current.identity.name,
          size: Some(current.identity.terminal_size),
          cwd: None,
          reason: current.reason,
          history_gap: current.history_gap
            || (current.history_manifest.is_some() && !current.history_synced),
        })
      })
      .collect::<io::Result<Vec<_>>>()?;
    let archive = Archive {
      info: ArchiveInfo {
        session_id: session_id.into(),
        name,
        archived_at_ms: now_ms(),
        layout,
        host_key: Some(host_key.into()),
        reason: Some(reason.into()),
        expires_at_ms: None,
      },
      panes,
    };
    lock.write_archive(|| {
      publish(&archived, &archive)?;
      remove_live(&root, discard_live)
    })?;
    Ok(true)
  }

  /// Publishes a daemon-provided read-only archive under the client's host key.
  ///
  /// # Errors
  /// Returns an error on storage failure or if the archive doesn't match the requested session.
  pub fn save_received_archive(
    &self,
    host_key: &str,
    session_id: &str,
    reason: &str,
    mut archive: Archive,
    discard_live: bool,
  ) -> io::Result<()> {
    if archive.info.session_id != session_id {
      return Err(invalid(
        "Archive session does not match the requested session",
      ));
    }
    let lock = self.lock()?;
    let archived = self.session_path(host_key, session_id, true);
    lock.recover_archive(&archived)?;
    archive.info.host_key = Some(host_key.into());
    archive.info.reason = Some(reason.into());
    lock.write_archive(|| {
      publish(&archived, &archive)?;
      remove_live(
        &self.session_path(host_key, session_id, false),
        discard_live,
      )
    })
  }
}
