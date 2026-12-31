//! A checkpoint's recent lines can overlap the saved history. Keep the last
//! complete row file immutable and separate from the seed and replay log.
//! Only current.json selects the files visible after a restart.
use super::{
  Current, MAX_PROJECTION_ROWS, PhysicalHistory, TerminalHistoryManifest, TerminalHistoryRow,
  TerminalSize, history, invalid, matches_digest, matches_projection, physical_rows,
  trim_projection,
};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct RetainedHistory {
  rows: PhysicalHistory,
  generation: u64,
  terminal_size: TerminalSize,
  // Output after the checkpoint is disjoint from the old rows. Never append
  // the checkpoint's seed itself, even if several lines happen to be equal.
  pub(super) live_lines: u64,
  // The original digest only covers rows unchanged by replay or rotation.
  content_hash: Option<String>,
}

impl RetainedHistory {
  pub(super) fn validate(&self, current: &Current) -> io::Result<()> {
    if current.physical_history.is_some()
      || current.history_synced
      || current.history_file.as_ref() == Some(&self.rows.file)
      || self.live_lines > MAX_PROJECTION_ROWS
      || current
        .history_manifest
        .as_ref()
        .is_some_and(|manifest| manifest.generation != self.generation || manifest.total_rows == 0)
    {
      return Err(invalid("Invalid retained history"));
    }
    Ok(())
  }

  fn read(&self, directory: &Path) -> io::Result<Vec<TerminalHistoryRow>> {
    if let Some(hash) = &self.content_hash
      && !matches_digest(directory, &self.rows, hash)?
    {
      return Err(invalid("Retained history differs from its snapshot"));
    }
    physical_rows(directory, &self.rows)
  }
}

impl Current {
  pub(super) fn retained_rows(&self) -> Option<&PhysicalHistory> {
    self.retained_history.as_ref().map(|saved| &saved.rows)
  }

  /// A shallow refresh at the current cursor need not discard verified older
  /// rows. Check the incoming suffix and the original synchronized baseline.
  pub(super) fn deeper_window(
    &self,
    directory: &Path,
    checkpoint: &ctmux_proto::TerminalCheckpoint,
    incoming: &TerminalHistoryManifest,
  ) -> Option<TerminalHistoryManifest> {
    let previous = self.history_manifest.as_ref()?;
    let physical = self.physical_history.as_ref()?;
    if incoming.deferred_rows == 0
      || self.replay_truncated
      || self.projection_generation()? != incoming.generation
      || self.sequence != incoming.sequence
      || previous.scrollback_limit != incoming.scrollback_limit
      || physical.rows <= incoming.total_rows
      || physical
        .rows
        .checked_add(previous.deferred_rows)?
        .min(physical.scrollback_limit)
        != incoming.total_rows.checked_add(incoming.deferred_rows)?
      || self.identity.terminal_size != checkpoint.terminal_size
      || self.payload.as_bytes() != checkpoint.payload
      || self.pending_utf8 != checkpoint.input_prefix
    {
      return None;
    }
    let mut suffix = physical.clone();
    suffix.start = suffix.end.checked_sub(incoming.total_bytes)?;
    if suffix.start < physical.start
      || !matches_digest(directory, &suffix, &incoming.content_hash).ok()?
    {
      return None;
    }
    if previous.sequence == incoming.sequence {
      if previous.revision != incoming.revision
        || previous.truncated != incoming.truncated
        || !matches_projection(directory, physical, previous).ok()?
      {
        return None;
      }
    } else {
      // Contiguous advances append to the verified file. Its original
      // bytes remain at the beginning even as the visible start rotates.
      // Compaction or a changed baseline must fall back to a fresh install.
      if previous.revision > incoming.revision || previous.total_bytes > physical.end {
        return None;
      }
      let mut baseline = physical.clone();
      baseline.start = 0;
      baseline.end = previous.total_bytes;
      if !matches_digest(directory, &baseline, &previous.content_hash).ok()? {
        return None;
      }
    }
    Some(previous.clone())
  }

  /// A hash hit is already a complete replacement. Otherwise retain one
  /// compatible snapshot across any number of interrupted transfers.
  pub(super) fn prepare_history(
    &mut self,
    directory: &Path,
    size: &TerminalSize,
    incoming: Option<&TerminalHistoryManifest>,
  ) -> bool {
    let saved = self.retained_history.take();
    let Some(incoming) = incoming else {
      return false;
    };
    if let Some(physical) = &self.physical_history
      && self.identity.terminal_size == *size
      && matches_projection(directory, physical, incoming).unwrap_or(false)
    {
      return true;
    }
    if incoming.total_rows == 0 {
      return false;
    }
    if let Some(mut saved) = saved.filter(|saved| saved.generation == incoming.generation) {
      if saved.terminal_size == *size
        && matches_projection(directory, &saved.rows, incoming).unwrap_or(false)
      {
        self.wrapped_prefix = if saved.rows.partial_rows == 0 {
          String::new()
        } else if let Ok(rows) = physical_rows(directory, &saved.rows) {
          crate::history::wrapped_history_prefix(&rows)
        } else {
          return false;
        };
        self.physical_history = Some(saved.rows);
        self.history_file = None;
        self.history_lines = 0;
        self.history_bytes = 0;
        return true;
      }
      saved.live_lines = 0;
      self.retained_history = Some(saved);
    } else if self.projection_generation() == Some(incoming.generation)
      && let Some(rows) = self.physical_history.take()
      && rows.rows > 0
    {
      let content_hash = self
        .history_manifest
        .as_ref()
        .filter(|previous| {
          previous.sequence == self.sequence
            && previous.total_rows == rows.rows
            && previous.total_bytes == rows.end - rows.start
        })
        .map(|previous| previous.content_hash.clone());
      self.retained_history = Some(RetainedHistory {
        rows,
        generation: incoming.generation,
        terminal_size: self.identity.terminal_size.clone(),
        live_lines: 0,
        content_hash,
      });
    }
    false
  }

  /// The old grid and the incoming screen need not meet at a wrap boundary.
  /// Finalize the old prefix independently of any newer output.
  pub(super) fn retained_preview(
    &self,
    directory: &Path,
  ) -> io::Result<Option<Vec<TerminalHistoryRow>>> {
    let Some(saved) = &self.retained_history else {
      return Ok(None);
    };
    // A missing or corrupt optional file must not block a fresh connection.
    let Ok(mut rows) = saved.read(directory) else {
      return Ok(None);
    };
    if let Some(last) = rows.last_mut() {
      last.wrapped = false;
    }
    if saved.live_lines > 0 {
      let limit = usize::try_from(saved.live_lines).map_err(io::Error::other)?;
      rows.extend(
        history(directory, self, Some(limit))?
          .into_iter()
          .map(|text| TerminalHistoryRow {
            text,
            wrapped: false,
            styles: Vec::new(),
          }),
      );
    }
    Ok(Some(rows))
  }

  pub(super) fn preview_lines(&self, directory: &Path) -> io::Result<(Vec<String>, Option<u64>)> {
    if let Some(saved) = &self.retained_history
      && let Some(rows) = self.retained_preview(directory)?
    {
      return Ok((
        ctmux_proto::normalize_history_rows(&rows),
        Some(saved.generation),
      ));
    }
    Ok((
      history(directory, self, Some(10_000))?,
      self
        .projection_generation()
        .filter(|_| !self.replay_truncated),
    ))
  }

  /// Enforce the configured disk limits oldest first, without touching the
  /// active seed, its partial line or its replay cursor.
  pub(super) fn trim_retained(&mut self, directory: &Path, excess: u64) -> io::Result<Option<u64>> {
    let Some(mut saved) = self.retained_history.take() else {
      return Ok(None);
    };
    // Validate before dropping the old digest during a trim. Otherwise
    // rotation could turn a rejected file back into visible history.
    if saved.read(directory).is_err() {
      self.history_gap = true;
      let bytes = match std::fs::metadata(directory.join(&saved.rows.file)) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
      };
      return Ok(Some(bytes));
    }
    let mut prior = Self::empty(&self.identity);
    prior.physical_history = Some(saved.rows);
    let reclaimed = trim_projection(directory, &mut prior, excess)?;
    if let Some(rows) = prior.physical_history.filter(|rows| rows.rows > 0) {
      if prior.history_gap {
        saved.content_hash = None;
      }
      saved.rows = rows;
      self.retained_history = Some(saved);
    }
    self.history_gap |= prior.history_gap;
    Ok(reclaimed)
  }
}
