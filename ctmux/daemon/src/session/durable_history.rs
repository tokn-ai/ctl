//! Tracks immutable row positions independently of the raw PTY byte stream.

use ctmux_proto::{TerminalHistoryRow, validate_history_row};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_PENDING_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DurableHistory {
  pub(super) generation: u64,
  pub(super) next_row: u64,
  pub(super) pending: VecDeque<TerminalHistoryRow>,
  pub(super) truncated: bool,
  #[serde(skip)]
  pending_bytes: usize,
}

impl DurableHistory {
  #[cfg(any(unix, test))]
  pub(super) fn is_empty(&self) -> bool {
    self.generation == 0 && self.next_row == 0 && !self.truncated
  }

  pub(super) fn resume(generation: u64, next_row: u64, truncated: bool) -> Self {
    Self {
      generation,
      next_row,
      truncated,
      ..Self::default()
    }
  }

  #[cfg(any(unix, test))]
  pub(super) fn validate(&mut self) -> bool {
    self.pending_bytes = self.pending.iter().map(row_bytes).sum();
    self.generation < i64::MAX as u64
      && self.next_row < i64::MAX as u64
      && self.pending.len() as u64 <= self.next_row
      && self.pending_bytes <= MAX_PENDING_BYTES
      && self
        .pending
        .iter()
        .all(|row| validate_history_row(row).is_ok())
  }

  pub(super) fn record_evictions(&mut self, lines: impl Iterator<Item = avt::Line>) {
    for line in lines {
      self.next_row = self
        .next_row
        .checked_add(1)
        .expect("history row frontier exhausted");
      let row = capture_row(&line);
      let bytes = row_bytes(&row);
      if bytes > MAX_PENDING_BYTES || validate_history_row(&row).is_err() {
        // A later update still covers a contiguous suffix of row positions.
        self.pending.clear();
        self.pending_bytes = 0;
        self.truncated = true;
        continue;
      }
      while self.pending_bytes + bytes > MAX_PENDING_BYTES {
        self.pop_front();
        self.truncated = true;
      }
      self.pending.push_back(row);
      self.pending_bytes += bytes;
    }
  }

  pub(super) fn acknowledge(&mut self, generation: u64, next_row: u64) {
    if self.generation != generation {
      return;
    }
    let pending_start = self.next_row - self.pending.len() as u64;
    let written = next_row.min(self.next_row).saturating_sub(pending_start);
    for _ in 0..written {
      self.pop_front();
    }
  }

  pub(super) fn clear(&mut self) {
    let generation = self
      .generation
      .checked_add(1)
      .expect("history generation exhausted");
    *self = Self::resume(generation, 0, false);
  }

  fn pop_front(&mut self) {
    if let Some(row) = self.pending.pop_front() {
      self.pending_bytes -= row_bytes(&row);
    }
  }
}

pub(super) fn capture_row(line: &avt::Line) -> TerminalHistoryRow {
  let mut row = ctmux_core::history::capture_row(line, line.is_wrapped());
  if !row.wrapped {
    let styled_end = row.styles.last().map_or(0, |span| span.start + span.length) as usize;
    let trimmed = row.text.trim_end_matches(' ').len();
    if styled_end <= row.text[..trimmed].chars().count() {
      row.text.truncate(trimmed);
    }
  }
  row
}

pub(super) fn row_bytes(row: &TerminalHistoryRow) -> usize {
  // Bound JSON quoting and the typed style representation before encoding.
  row.text.len().saturating_mul(2) + row.styles.len().saturating_mul(256) + 64
}
