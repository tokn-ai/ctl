use super::{
  CachedPresentation, Current, TerminalCheckpoint, history_suffix, invalid, physical_rows,
  read_physical_history, read_plain_history,
};
use std::{fs::File, io, path::Path};

/// How much of a saved terminal a client needs right now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CacheView {
  /// Normalized lines for clients which keep their own complete scrollback.
  Lines,
  /// Only a small tail while opening the pane.
  Preview,
  /// All locally available rows for offline review, preserving styles when possible.
  Scrollback,
}

const PREVIEW_READ_BYTES: u64 = 64 * 1024;
const PREVIEW_TEXT_BYTES: usize = 16 * 1024;
const PREVIEW_LINES: usize = 64;

impl Current {
  pub(super) fn presentation(
    self,
    directory: &Path,
    view: CacheView,
  ) -> io::Result<CachedPresentation> {
    let generation = self
      .projection_generation()
      .filter(|_| !self.replay_truncated);
    let mut history_deferred = false;
    let mut rows = None;
    let (mut history, history_generation) = match view {
      CacheView::Scrollback
        if let Some(physical) = &self.physical_history
          && generation.is_some() =>
      {
        rows = Some(physical_rows(directory, physical)?);
        (Vec::new(), generation)
      }
      CacheView::Preview if self.retained_history.is_none() => {
        let (tail, skipped) = self.recent_lines(directory)?;
        history_deferred = skipped;
        (tail, generation)
      }
      // A pending transfer can reference two files. Verify the retained
      // snapshot before joining it to any disjoint live output.
      _ => self.preview_lines(directory)?,
    };
    history.drain(..history.len().saturating_sub(10_000));
    if rows.is_none() && !self.wrapped_prefix.is_empty() {
      history.push(self.wrapped_prefix);
    }
    if view == CacheView::Preview {
      let mut remaining = PREVIEW_TEXT_BYTES;
      let mut first = history.len();
      for line in history.iter().rev().take(PREVIEW_LINES) {
        let Some(bytes) = remaining.checked_sub(line.len() + 2) else {
          break;
        };
        remaining = bytes;
        first -= 1;
      }
      history_deferred |= first > 0;
      history.drain(..first);
    }
    // Deliberately deferred local rows are independent of retention or gaps.
    let complete = self.history_synced
      && self.retained_history.is_none()
      && !self.replay_truncated
      && (self.history_manifest.is_none() || history_generation.is_some());
    Ok(CachedPresentation {
      history_generation,
      terminal_id: self.identity.terminal_id,
      checkpoint: TerminalCheckpoint {
        format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: self.sequence,
        terminal_size: self.identity.terminal_size,
        payload: self.payload.into_bytes(),
        input_prefix: self.pending_utf8,
      },
      history,
      rows,
      history_deferred,
      history_gap: !complete && (self.history_gap || self.history_manifest.is_some()),
      history_limited: complete && self.history_gap,
    })
  }

  fn recent_lines(&self, directory: &Path) -> io::Result<(Vec<String>, bool)> {
    let (name, start, end) = match &self.physical_history {
      Some(physical) => (physical.file.as_str(), physical.start, physical.end),
      None => (
        self.history_file.as_deref().unwrap_or("history.jsonl"),
        0,
        self.history_bytes,
      ),
    };
    let skip = (end - start).saturating_sub(PREVIEW_READ_BYTES);
    if skip == 0 {
      return self
        .preview_lines(directory)
        .map(|(lines, _)| (lines, false));
    }
    let file = File::open(directory.join(name))?;
    if file.metadata()?.len() < end {
      return Err(invalid("Local session history is incomplete"));
    }
    // Seek relative to the committed slice. Ignore a partial JSONL record
    // at the beginning and any uncommitted append at the end.
    let records = history_suffix(file, start, end, skip)?;
    let lines = if self.physical_history.is_some() {
      let rows = read_physical_history(records)?;
      // The first complete row may continue a logical line outside the read.
      let first = rows
        .iter()
        .position(|row| !row.wrapped)
        .map_or(rows.len(), |i| i + 1);
      ctmux_proto::normalize_history_rows(&rows[first..])
    } else {
      read_plain_history(records, Some(PREVIEW_LINES))?
    };
    Ok((lines, true))
  }
}
