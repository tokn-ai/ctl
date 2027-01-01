//! Per-viewer demand and positional alignment for frozen copy buffers.
use crate::{
  copy::{CopyMode, HistoryAnchor},
  model::{HistoryCoverage, Model},
};
use ctmux_proto::{TerminalCheckpoint, TerminalHistoryManifest, TerminalHistoryRow};

#[derive(Default)]
pub(super) struct Window {
  base: String,
  generation: u64,
  scrolled: usize,
  pub(super) verified: bool,
  pub(super) deferred_rows: u64,
  limit: u64,
  pub(super) requested: Option<u64>,
}

impl Window {
  pub(super) fn replace(
    &mut self,
    model: &Model,
    sequence: u64,
    checkpoint: &TerminalCheckpoint,
    manifest: Option<&TerminalHistoryManifest>,
  ) -> Vec<TerminalHistoryRow> {
    let Some(manifest) = manifest else {
      *self = Self::default();
      return Vec::new();
    };
    let size = &checkpoint.terminal_size;
    let aligned = !self.base.is_empty()
      && self.generation == manifest.generation
      && sequence == checkpoint.sequence
      && model.vt.size() == (usize::from(size.columns), usize::from(size.rows));
    if !aligned {
      self.base.clone_from(&manifest.snapshot_id);
      self.scrolled = 0;
    }
    // A routine checkpoint may request fewer rows than the viewer accumulated
    // locally. Only the prefix before the verified suffix can be carried over.
    let prefix = if aligned
      && self.verified
      && model.coverage != HistoryCoverage::Incomplete
      && manifest.deferred_rows > 0
    {
      let suffix = usize::try_from(manifest.total_rows).unwrap_or(usize::MAX);
      let available = usize::try_from(manifest.deferred_rows).unwrap_or(0);
      let end = model.scrollback_stamp().0.saturating_sub(suffix);
      model.saved_rows(end.saturating_sub(available)..end)
    } else {
      Vec::new()
    };
    self.verified = false;
    self.generation = manifest.generation;
    self.limit = manifest.scrollback_limit;
    self.deferred_rows = manifest.deferred_rows - prefix.len() as u64;
    if self.deferred_rows == 0
      || self
        .requested
        .is_some_and(|rows| manifest.total_rows >= rows)
    {
      self.requested = None;
    }
    prefix
  }

  pub(super) fn advance(&mut self, before: (usize, bool, u64), after: (usize, bool, u64)) {
    if after.2 != before.2 || after.0 < before.0 {
      // A clear or eviction breaks the relationship with every older copy.
      self.base.clear();
      self.verified = false;
      self.deferred_rows = 0;
      self.requested = None;
    } else {
      self.scrolled = self.scrolled.saturating_add(after.0 - before.0);
    }
  }

  pub(super) fn freeze(&self, model: &Model, width: usize, pending: bool) -> CopyMode {
    let anchored = (self.verified || pending) && !self.base.is_empty() && model.primary_active();
    // A logical preview can omit styles, soft wraps and a line that continues
    // into the grid. Freeze the exact physical suffix while verification runs.
    // The verified prefix can then arrive without disturbing this selection.
    let (prefix, rows) = if anchored && pending {
      (Vec::new(), model.physical_copy_rows().collect())
    } else {
      model.copy_snapshot()
    };
    let mut copy = CopyMode::from_rows(prefix, rows, width);
    copy.coverage = if pending && anchored {
      HistoryCoverage::Syncing
    } else {
      model.coverage
    };
    copy.history_anchor = anchored.then(|| HistoryAnchor {
      base: self.base.clone(),
      scrolled: self.scrolled,
      depth: model.scrollback_stamp().0,
    });
    copy
  }

  pub(super) fn review(&self, model: &Model, copy: &mut CopyMode) -> Option<u64> {
    let anchor = copy.history_anchor.as_ref()?;
    if !self.verified || self.base != anchor.base {
      if copy.coverage == HistoryCoverage::Syncing {
        copy.coverage = HistoryCoverage::Incomplete;
      }
      return None;
    }
    copy.coverage = model.coverage;
    let newer = self.scrolled.checked_sub(anchor.scrolled)?;
    let loaded = model.scrollback_stamp().0;
    // Output that arrived during reading belongs below the frozen snapshot.
    // Install only the disjoint prefix, including styles and soft wraps.
    let older = loaded.saturating_sub(anchor.depth.saturating_add(newer));
    if older > 0 {
      copy.prepend_history(model.older_rows(older));
    }
    if self.deferred_rows == 0 || self.requested.is_some() || loaded as u64 >= self.limit {
      return None;
    }
    if copy.wants_full_history() {
      return Some(self.limit);
    }
    (copy.top <= copy.viewport_rows).then(|| self.limit.min((loaded as u64 * 4).max(64)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::copy::{Action, Position};
  use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
  use ctmux_proto::TerminalSize;

  fn model(start: usize, end: usize) -> Model {
    let mut model = Model::new(&TerminalSize {
      columns: 20,
      rows: 2,
      ..TerminalSize::default()
    });
    for index in start..end {
      model.feed(format!("row {index}\r\n").as_bytes());
    }
    model.feed(b"live\r\nprompt");
    model
  }

  #[test]
  fn ordinary_refresh_keeps_only_available_contiguous_primary_rows() {
    let source = model(0, 80);
    let checkpoint = source.capture_scrollback(500, 3, 100).checkpoint;
    let manifest = TerminalHistoryManifest {
      snapshot_id: "latest".into(),
      generation: 3,
      sequence: 500,
      revision: 2,
      total_rows: 64,
      deferred_rows: 12,
      total_bytes: 0,
      total_lines: 64,
      first_line: 0,
      truncated: true,
      content_hash: String::new(),
      scrollback_limit: 100,
      delta: None,
    };
    let mut window = Window::default();
    assert_eq!(
      window.replace(&source, 500, &checkpoint, Some(&manifest)),
      Vec::<TerminalHistoryRow>::new()
    );
    window.verified = true;
    let prefix = window.replace(&source, 500, &checkpoint, Some(&manifest));
    assert_eq!(prefix.len(), 12);
    assert_eq!(prefix.first().unwrap().text.trim_end(), "row 4");
    assert_eq!(prefix.last().unwrap().text.trim_end(), "row 15");
    assert_eq!(window.deferred_rows, 0);
    // A superseding checkpoint cannot reuse an unverified preview.
    assert_eq!(
      window.replace(&source, 500, &checkpoint, Some(&manifest)),
      Vec::<TerminalHistoryRow>::new()
    );
    window.verified = true;
    assert_eq!(
      window.replace(&source, 499, &checkpoint, Some(&manifest)),
      Vec::<TerminalHistoryRow>::new()
    );
    window.verified = true;
    let cleared = TerminalHistoryManifest {
      generation: 4,
      ..manifest
    };
    assert_eq!(
      window.replace(&source, 500, &checkpoint, Some(&cleared)),
      Vec::<TerminalHistoryRow>::new()
    );
    assert_eq!(window.deferred_rows, 12);
  }

  #[test]
  fn opening_copy_during_sync_joins_the_verified_prefix_without_repeating_the_preview() {
    let mut source = model(0, 0);
    source.set_history(vec!["logical preview".into()]);
    let mut window = Window {
      base: "pending".into(),
      deferred_rows: 32,
      limit: 500,
      ..Window::default()
    };
    let mut copy = window.freeze(&source, 20, true);
    copy.fit(20, 2);
    assert_eq!(copy.lines.len(), 2);
    assert_eq!(copy.coverage, HistoryCoverage::Syncing);
    copy.cursor = Position { row: 0, column: 0 };
    copy.key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE), 2);
    copy.cursor.column = 3;
    window.advance((0, false, 0), (3, false, 0));
    window.verified = true;
    let synced = model(0, 67);
    assert_eq!(window.review(&synced, &mut copy), None);
    assert_eq!(copy.lines.len(), 66);
    assert_eq!(copy.coverage, HistoryCoverage::Complete);
    assert_eq!(copy.lines[63].iter().collect::<String>(), "row 63");
    assert!(
      matches!(copy.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 2),
      Action::Copy(text) if text == "live")
    );
    copy.top = 0;
    assert_eq!(window.review(&synced, &mut copy), Some(268));
  }

  #[test]
  fn growing_a_frozen_selection_shifts_coordinates_without_copying_intervening_output() {
    let original = model(192, 256);
    let mut window = Window {
      base: "base".into(),
      verified: true,
      deferred_rows: 736,
      limit: 10_000,
      ..Window::default()
    };
    let mut copy = window.freeze(&original, 20, false);
    copy.fit(20, 2);
    assert_eq!(window.review(&original, &mut copy), None);
    copy.top = 2;
    copy.cursor = Position { row: 2, column: 0 };
    copy.key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE), 2);
    copy.cursor.column = 6;
    assert_eq!(window.review(&original, &mut copy), Some(256));
    window.requested = Some(256);
    assert_eq!(window.review(&original, &mut copy), None);
    window.advance((64, false, 0), (84, false, 0));
    let newer = model(20, 276);
    window.requested = None;
    assert_eq!(window.review(&newer, &mut copy), None);
    assert_eq!(copy.top, 174);
    assert_eq!(copy.lines.len(), 238);
    assert_eq!(copy.lines[0].iter().collect::<String>(), "row 20");
    assert_eq!(
      copy.lines.last().unwrap().iter().collect::<String>(),
      "prompt"
    );
    assert!(
      matches!(copy.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 2), Action::Copy(text) if text == "row 194")
    );
    copy.top = 0;
    assert_eq!(window.review(&newer, &mut copy), Some(1024));
    window.advance((256, false, 0), (0, false, 1));
    assert_eq!(window.review(&newer, &mut copy), None);
    assert_eq!(copy.lines.len(), 238);
  }

  #[test]
  fn search_asks_for_full_depth_and_alternate_buffers_stay_independent() {
    let mut model = model(0, 64);
    let window = Window {
      base: "base".into(),
      verified: true,
      deferred_rows: 736,
      limit: 800,
      ..Window::default()
    };
    let mut copy = window.freeze(&model, 20, false);
    copy.fit(20, 2);
    copy.key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE), 2);
    assert_eq!(window.review(&model, &mut copy), Some(800));
    model.feed(b"\x1b[?1049h");
    assert!(window.freeze(&model, 20, false).history_anchor.is_none());
  }
}
