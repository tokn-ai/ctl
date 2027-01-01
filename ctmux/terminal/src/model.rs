use ctmux_client::history_cache::CachedScrollback;
use ctmux_core::mouse::{ModifyOtherKeys, TerminalInputModes};
use ctmux_proto::{
  TERMINAL_CHECKPOINT_FORMAT, TERMINAL_CHECKPOINT_FORMAT_VERSION, TerminalCheckpoint,
  TerminalHistoryRow, TerminalSize,
};

pub(crate) const DEFAULT_SCROLLBACK_LIMIT: u16 = 2_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringControl {
  None,
  Active,
  Escape,
}

/// Coverage of the requested window. Intentionally deferred rows are available
/// on demand and do not make a live projection incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryCoverage {
  Syncing,
  Complete,
  Limited,
  Incomplete,
}

impl HistoryCoverage {
  #[must_use]
  pub fn verified(limited: bool) -> Self {
    if limited {
      Self::Limited
    } else {
      Self::Complete
    }
  }
}

/// A PTY-sized emulator. Host viewport changes never resize this model.
pub struct Model {
  pub vt: avt::Vt,
  pub bracketed_paste: bool,
  pub coverage: HistoryCoverage,
  pub input_modes: TerminalInputModes,
  /// Negotiated daemon support, independent of the host terminal's keyboard.
  pub extended_keys: bool,
  buffer_parser: avt::parser::Parser,
  buffer_state: avt::terminal::Terminal,
  history: Vec<String>,
  legacy_history_rows: usize,
  scrollback_preview: Vec<TerminalHistoryRow>,
  scrollback_reset: u64,
  pending: Vec<u8>,
  escape: String,
  string_control: StringControl,
}

impl Model {
  #[must_use]
  pub fn new(size: &TerminalSize) -> Self {
    Self {
      vt: avt::Vt::builder()
        .reflow_cursor_line(false)
        .size(
          usize::from(size.columns.max(2)),
          usize::from(size.rows.max(1)),
        )
        .scrollback_limit(usize::from(DEFAULT_SCROLLBACK_LIMIT))
        .build(),
      bracketed_paste: false,
      coverage: HistoryCoverage::Complete,
      input_modes: TerminalInputModes::default(),
      extended_keys: false,
      buffer_parser: avt::parser::Parser::default(),
      buffer_state: avt::terminal::Terminal::new((2, 1), Some(0)),
      history: Vec::new(),
      legacy_history_rows: 0,
      scrollback_preview: Vec::new(),
      scrollback_reset: 0,
      pending: Vec::new(),
      escape: String::new(),
      string_control: StringControl::None,
    }
  }

  pub fn restore(&mut self, checkpoint: &TerminalCheckpoint) {
    let extended_keys = self.extended_keys;
    *self = Self::new(&checkpoint.terminal_size);
    self.extended_keys = extended_keys;
    // Restores must not answer historical terminal queries.
    self.feed(&checkpoint.payload);
    self.pending.extend_from_slice(&checkpoint.input_prefix);
    self.scrollback_reset = 0;
  }

  #[must_use]
  pub fn modify_other_keys(&self) -> ModifyOtherKeys {
    if self.extended_keys {
      self.input_modes.modify_other_keys()
    } else {
      ModifyOtherKeys::Off
    }
  }

  pub fn set_history(&mut self, history: Vec<String>) {
    self.history = history;
    self.count_legacy_history_rows();
  }

  pub(super) fn has_legacy_scrollback(&self) -> bool {
    !self.history.is_empty()
  }

  fn clear_history(&mut self) {
    self.coverage = HistoryCoverage::Complete;
    self.history.clear();
    self.legacy_history_rows = 0;
    self.scrollback_preview.clear();
    self.scrollback_reset = self.scrollback_reset.wrapping_add(1);
  }

  /// A cheap change indicator. Evictions can keep the row count fixed, and
  /// erasing the first screen row can change the last retained wrap boundary.
  pub(super) fn scrollback_stamp(&self) -> (usize, bool, u64) {
    let height = self.vt.size().1;
    (
      self.vt.primary_lines().count().saturating_sub(height),
      self
        .vt
        .primary_lines()
        .nth_back(height)
        .is_some_and(avt::Line::is_wrapped),
      self.scrollback_reset,
    )
  }

  /// Capture a range of saved physical rows, excluding the live grid.
  pub(super) fn saved_rows(&self, range: std::ops::Range<usize>) -> Vec<TerminalHistoryRow> {
    self
      .vt
      .primary_lines()
      .take(range.end.min(self.scrollback_stamp().0))
      .skip(range.start)
      .map(|line| ctmux_core::history::capture_row(line, line.is_wrapped()))
      .collect()
  }

  pub(super) fn capture_scrollback(
    &self,
    sequence: u64,
    generation: u64,
    scrollback_limit: u64,
  ) -> CachedScrollback {
    let (columns, height) = self.vt.size();
    let retained = self.vt.primary_lines().count().saturating_sub(height);
    let limit = usize::try_from(scrollback_limit).unwrap_or(usize::MAX);
    let first_row = retained.saturating_sub(limit);
    let rows = self.saved_rows(first_row..retained);
    CachedScrollback {
      checkpoint: TerminalCheckpoint {
        format: TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence,
        terminal_size: TerminalSize {
          columns: u16::try_from(columns).expect("terminal width fits the checkpoint"),
          rows: u16::try_from(height).expect("terminal height fits the checkpoint"),
          pixel_width: 0,
          pixel_height: 0,
        },
        payload: self.vt.dump().into_bytes(),
        input_prefix: self.pending.clone(),
      },
      generation,
      rows,
      scrollback_limit,
      history_gap: self.coverage != HistoryCoverage::Complete
        || first_row != 0
        || !self.history.is_empty(),
    }
  }

  /// A cached prefix is display-only and must join the live grid at the same
  /// boundary. Attaching always hydrates the live emulator from the daemon.
  pub(super) fn show_scrollback_preview(&mut self, saved: CachedScrollback) {
    if saved.checkpoint.payload == self.vt.dump().as_bytes()
      && saved.checkpoint.input_prefix == self.pending
      && self.scrollback_reset == 0
    {
      self.scrollback_preview = saved.rows;
    }
  }

  pub fn adopt_history_projection(
    &mut self,
    vt: avt::Vt,
    pending: Vec<u8>,
    coverage: HistoryCoverage,
  ) -> bool {
    if vt.dump() != self.vt.dump() || pending != self.pending {
      return false;
    }
    self.vt = vt;
    self.pending = pending;
    self.clear_history();
    self.coverage = coverage;
    true
  }

  #[must_use]
  pub fn copy_lines(&self) -> Vec<String> {
    let mut lines = self.history.clone();
    lines.extend(self.vt.text());
    lines
  }

  /// Retained physical scrollback rows; the live screen is counted only in copy mode.
  #[must_use]
  pub fn history_rows(&self) -> usize {
    if self.buffer_state.active_buffer_type() != avt::terminal::BufferType::Primary {
      return 0;
    }
    let prefix_rows = if self.scrollback_preview.is_empty() {
      self.legacy_history_rows
    } else {
      self.scrollback_preview.len()
    };
    prefix_rows + self.vt.lines().count().saturating_sub(self.vt.size().1)
  }

  // Legacy checkpoints contain logical text. Recount only when that text or
  // the wrapping width changes, never on every status-line redraw.
  fn count_legacy_history_rows(&mut self) {
    let width = self.vt.size().0.max(1);
    self.legacy_history_rows = self
      .history
      .iter()
      .map(|line| {
        let mut rows = 1;
        let mut cells = 0;
        for ch in line.chars() {
          let character_width = crate::copy::CopyMode::width(ch);
          if character_width > 0 && cells > 0 && cells + character_width > width {
            rows += 1;
            cells = 0;
          }
          cells += character_width;
        }
        rows
      })
      .sum();
  }

  #[must_use]
  pub fn primary_active(&self) -> bool {
    self.buffer_state.active_buffer_type() == avt::terminal::BufferType::Primary
  }

  /// Physical rows before a frozen copy view. Never include the live grid.
  #[must_use]
  pub fn older_rows(&self, count: usize) -> Vec<TerminalHistoryRow> {
    let mut unwrapper = avt::util::TextUnwrapper::new();
    self
      .vt
      .primary_lines()
      .take(count.min(self.scrollback_stamp().0))
      .map(|line| {
        trim_unpainted_padding(ctmux_core::history::capture_row(
          line,
          unwrapper.push(line).is_none(),
        ))
      })
      .collect()
  }

  /// Freeze the active buffer without reflowing its physical screen rows.
  ///
  /// Legacy history is logical text preceding the primary buffer. It must
  /// never appear behind the independent alternate screen of a full-screen app.
  pub fn copy_snapshot(&self) -> (Vec<String>, Vec<TerminalHistoryRow>) {
    let primary = self.primary_active();
    let prefix = if primary && self.scrollback_preview.is_empty() {
      self.history.clone()
    } else {
      Vec::new()
    };
    let cached = if primary {
      self.scrollback_preview.as_slice()
    } else {
      &[]
    };
    let rows = cached
      .iter()
      .cloned()
      .map(trim_unpainted_padding)
      .chain(self.physical_copy_rows())
      .collect();
    (prefix, rows)
  }

  /// Physical rows known at the live cursor, excluding any provisional prefix.
  pub fn physical_copy_rows(&self) -> impl Iterator<Item = TerminalHistoryRow> {
    let mut unwrapper = avt::util::TextUnwrapper::new();
    self.vt.lines().map(move |line| {
      let wrapped = unwrapper.push(line).is_none();
      trim_unpainted_padding(ctmux_core::history::capture_row(line, wrapped))
    })
  }

  pub fn resize(&mut self, size: &TerminalSize) {
    self.scrollback_preview.clear();
    if self
      .vt
      .resize(usize::from(size.columns), usize::from(size.rows))
      .scrollback
      .next()
      .is_some()
    {
      self.clear_history();
      self.coverage = HistoryCoverage::Limited;
    }
    self.count_legacy_history_rows();
  }

  ///
  /// # Panics
  /// Panics if a previously validated UTF-8 prefix fails decoding.
  pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
    self.pending.extend_from_slice(bytes);
    let mut replies = Vec::new();
    // AVT collects evicted rows only during feed_str. Collect incrementally
    // so a coalesced newline-heavy frame cannot allocate an unbounded grid.
    let batch_limit = (16_384 / self.vt.size().0.max(1)).clamp(1, 256);
    let mut batch = 0;
    loop {
      let (length, invalid) = match std::str::from_utf8(&self.pending) {
        Ok(_) => (self.pending.len(), None),
        Err(error) => (error.valid_up_to(), error.error_len()),
      };
      if length > 0 {
        let text =
          String::from_utf8(self.pending.drain(..length).collect()).expect("validated UTF-8");
        for ch in text.chars() {
          self.vt.feed(ch);
          self.observe_buffer(ch);
          if self.input_modes.feed(ch) && self.extended_keys {
            replies.extend(format!("\x1b[>4;{}m", self.modify_other_keys().level()).into_bytes());
          }
          self.bracketed_paste = self.input_modes.bracketed_paste();
          replies.extend(self.control(ch));
          batch += 1;
          if batch >= batch_limit {
            self.collect_evictions();
            batch = 0;
          }
        }
      }
      if let Some(length) = invalid {
        self.pending.drain(..length);
        self.vt.feed('\u{fffd}');
        self.observe_buffer('\u{fffd}');
        self.input_modes.feed('\u{fffd}');
        self.bracketed_paste = self.input_modes.bracketed_paste();
      } else {
        break;
      }
    }
    self.collect_evictions();
    replies
  }

  fn collect_evictions(&mut self) {
    if self.vt.feed_str("").scrollback.next().is_some() {
      // Once local rows are evicted, the checkpoint's older history is no
      // longer contiguous with this buffer. Keep only the retained suffix.
      self.clear_history();
      self.coverage = HistoryCoverage::Limited;
    }
  }

  fn observe_buffer(&mut self, ch: char) {
    use avt::parser::{EdScope, Function};
    match self.buffer_parser.feed(ch) {
      Some(function @ (Function::Decset(_) | Function::Decrst(_))) => {
        self.buffer_state.execute(function);
      }
      Some(function @ Function::Ris) => {
        self.buffer_state.execute(function);
        self.clear_history();
      }
      Some(Function::Ed(EdScope::SavedLines)) => self.clear_history(),
      _ => {}
    }
  }

  fn control(&mut self, ch: char) -> Vec<u8> {
    if self.string_control != StringControl::None {
      self.string_control =
        if ch == '\x07' || (self.string_control == StringControl::Escape && ch == '\\') {
          StringControl::None
        } else if ch == '\x1b' {
          StringControl::Escape
        } else {
          StringControl::Active
        };
      return Vec::new();
    }
    if ch == '\x1b' {
      self.escape = ch.to_string();
      return Vec::new();
    }
    if self.escape.is_empty() {
      return Vec::new();
    }
    if self.escape == "\x1b" && matches!(ch, ']' | 'P' | '_' | '^') {
      self.escape.clear();
      self.string_control = StringControl::Active;
      return Vec::new();
    }
    self.escape.push(ch);
    if self.escape == "\x1b[" {
      return Vec::new();
    }
    if !self.escape.starts_with("\x1b[") || self.escape.len() > 64 {
      self.escape.clear();
      return Vec::new();
    }
    if !('@'..='~').contains(&ch) {
      return Vec::new();
    }
    let sequence = std::mem::take(&mut self.escape);
    match sequence.as_str() {
      "\x1b[5n" => return b"\x1b[0n".to_vec(),
      "\x1b[6n" => {
        let cursor = self.vt.cursor();
        return format!("\x1b[{};{}R", cursor.row + 1, cursor.col + 1).into_bytes();
      }
      "\x1b[c" | "\x1b[0c" => return b"\x1b[?1;2c".to_vec(),
      "\x1b[>c" | "\x1b[>0c" => return b"\x1b[>0;1;0c".to_vec(),
      _ => {}
    }
    Vec::new()
  }
}

fn trim_unpainted_padding(mut row: TerminalHistoryRow) -> TerminalHistoryRow {
  if !row.wrapped {
    // Retain painted blank cells, while keeping unpainted padding out of selections.
    let text_end = row.text.trim_end_matches(' ').chars().count();
    let style_end = row.styles.last().map_or(0, |span| {
      (span.start as usize).saturating_add(span.length as usize)
    });
    row.text = row.text.chars().take(text_end.max(style_end)).collect();
  }
  row
}

#[cfg(test)]
mod tests {
  use super::*;
  fn model() -> Model {
    Model::new(&TerminalSize {
      columns: 12,
      rows: 3,
      pixel_width: 0,
      pixel_height: 0,
    })
  }

  #[test]
  fn cached_scrollback_retains_colors_without_replaying_or_restoring_cleared_rows() {
    let mut original = model();
    original.feed(b"\x1b[31;44mold\x1b[0m\r\nfirst\r\nsecond\r\nthird");
    let saved = original.capture_scrollback(7, 0, u64::from(DEFAULT_SCROLLBACK_LIMIT));
    assert_eq!(saved.rows.len(), 1);
    assert_eq!(saved.rows[0].text.trim_end(), "old");
    assert_eq!(
      saved.rows[0].styles[0].style.foreground,
      Some(ctmux_proto::TerminalColor::Indexed { index: 1 })
    );
    assert_eq!(
      saved.rows[0].styles[0].style.background,
      Some(ctmux_proto::TerminalColor::Indexed { index: 4 })
    );

    let mut reopened = model();
    reopened.restore(&saved.checkpoint);
    reopened.set_history(vec!["old".into()]);
    let live = reopened.vt.dump();
    reopened.show_scrollback_preview(saved);
    let (plain, styled) = reopened.copy_snapshot();
    assert_eq!(plain, Vec::<String>::new());
    assert_eq!(styled[0].text, "old");
    assert_eq!(styled[0].styles.len(), 1);
    assert_eq!(reopened.vt.dump(), live);

    reopened.feed(b"\x1b[3J");
    let (plain, styled) = reopened.copy_snapshot();
    assert_eq!(plain, Vec::<String>::new());
    assert!(styled.iter().all(|row| row.text != "old"));
  }

  #[test]
  fn utf8_and_csi_survive_fragmented_output() {
    let mut model = model();
    model.feed(&[0xe7, 0x95]);
    model.feed(&[0x8c, 27, b'[', b'3']);
    model.feed(b"1mX");
    assert!(model.vt.text()[0].starts_with("界X"));
    assert_eq!(
      model.vt.line(0).cells()[2].pen().foreground(),
      Some(avt::Color::Indexed(1))
    );
  }

  #[test]
  fn history_count_tracks_physical_rows_and_excludes_alternate_screen() {
    let mut model = Model::new(&TerminalSize {
      columns: 4,
      rows: 2,
      ..TerminalSize::default()
    });
    assert_eq!(model.history_rows(), 0);
    model.set_history(vec!["界界x".into(), String::new()]);
    assert_eq!(model.history_rows(), 3);
    model.feed(b"12345678x");
    assert_eq!(model.history_rows(), 4);
    model.feed(b"\x1b[?1049h");
    assert_eq!(model.history_rows(), 0);
    model.feed(b"\x1b[?1049l");
    assert_eq!(model.history_rows(), 4);
    model.feed(b"\x1b[3J");
    // Saved-lines clear discards the legacy prefix immediately; the daemon
    // replaces the physical projection with its authoritative checkpoint.
    assert_eq!(model.history_rows(), 1);
    model.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 1,
      terminal_size: TerminalSize {
        columns: 4,
        rows: 2,
        ..TerminalSize::default()
      },
      payload: model.vt.dump().into_bytes(),
      input_prefix: Vec::new(),
    });
    assert_eq!(model.history_rows(), 0);
  }

  #[test]
  fn colored_snapshot_retains_painted_spaces_and_freezes_styles() {
    let mut model = model();
    model.feed(b"\x1b[31;44;1mRED  \x1b[0m\r\nplain");
    let (prefix, rows) = model.copy_snapshot();
    assert_eq!(rows[0].text, "RED  ");
    assert_eq!(rows[1].text, "plain");
    let frozen = crate::copy::CopyMode::from_rows(prefix, rows, 12);
    let pen = frozen.pen(crate::copy::Position { row: 0, column: 4 });
    assert_eq!(pen.foreground(), Some(avt::Color::Indexed(1)));
    assert_eq!(pen.background(), Some(avt::Color::Indexed(4)));
    assert!(pen.is_bold());
    model.feed(b"\x1b[2J\x1b[H\x1b[32mnew");
    assert_eq!(frozen.lines[0].iter().collect::<String>(), "RED  ");
    assert_eq!(frozen.pen(crate::copy::Position { row: 0, column: 4 }), pen);
  }

  #[test]
  fn legacy_count_is_recomputed_on_resize_and_cleared_with_its_text() {
    let mut model = model();
    model.set_history(vec!["界界a".into(), "abcdef".into()]);
    assert_eq!(model.history_rows(), 2);
    model.resize(&TerminalSize {
      columns: 4,
      rows: 3,
      ..TerminalSize::default()
    });
    assert_eq!(model.history_rows(), 4);
    model.set_history(vec!["x".into()]);
    assert_eq!(model.history_rows(), 1);
    model.feed(b"\x1b[3J");
    assert_eq!(model.history_rows(), 0);
  }

  #[test]
  fn checkpoint_reset_retains_pending_utf8_and_resets_screen() {
    let mut model = model();
    model.feed(b"old");
    model.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 7,
      terminal_size: TerminalSize {
        columns: 12,
        rows: 3,
        pixel_width: 0,
        pixel_height: 0,
      },
      payload: b"new".to_vec(),
      input_prefix: vec![0xe7, 0x95],
    });
    model.feed(&[0x8c]);
    assert!(model.vt.text()[0].starts_with("new界"));
  }

  #[test]
  fn local_eviction_drops_the_older_checkpoint_prefix() {
    let mut model = model();
    model.set_history(vec!["old-checkpoint".into()]);
    model.feed("row\r\n".repeat(2_100).as_bytes());
    assert!(!model.copy_lines().join("\n").contains("old-checkpoint"));
    assert!(model.copy_lines().len() <= 2_003);
    assert_eq!(model.coverage, HistoryCoverage::Limited);
    model.feed(b"\x1b[3J");
    assert_eq!(model.coverage, HistoryCoverage::Complete);
  }

  #[test]
  fn copy_joins_soft_wraps_and_preserves_interior_spaces_and_newlines() {
    let mut model = model();
    model.feed(b"abcd  efghijklmnop  \r\nnext");
    let lines = model.copy_lines();
    assert_eq!(lines[0], "abcd  efghijklmnop");
    assert_eq!(lines[1], "next");
  }

  #[test]
  fn copy_snapshot_preserves_physical_wraps_screen_padding_and_cursor_rows() {
    let mut model = Model::new(&TerminalSize {
      columns: 4,
      rows: 3,
      ..TerminalSize::default()
    });
    model.set_history(vec!["older logical history".into()]);
    model.feed(b"ab  c\r\n");
    let (prefix, rows) = model.copy_snapshot();
    assert_eq!(prefix, ["older logical history"]);
    assert_eq!(rows.len(), 3);
    assert_eq!(
      rows[0],
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "ab  ".into(),
        wrapped: true
      }
    );
    assert_eq!(
      rows[1],
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "c".into(),
        wrapped: false
      }
    );
    assert_eq!(
      rows[2],
      TerminalHistoryRow {
        styles: Vec::new(),
        text: String::new(),
        wrapped: false
      }
    );
    assert_eq!(model.vt.cursor().row, 2);
  }

  #[test]
  fn alternate_copy_uses_active_screen_and_omits_primary_history() {
    let mut model = model();
    model.set_history(vec!["saved primary history".into()]);
    model.feed(b"primary\x1b[?1049h\x1b[2;1Halternate");
    let (prefix, rows) = model.copy_snapshot();
    assert_eq!(prefix, Vec::<String>::new());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].text, "");
    assert_eq!(rows[1].text, "alternate");
    assert_eq!(rows[2].text, "");
    assert!(model.copy_lines().join("\n").contains("primary"));
    model.feed(b"\x1b[?1049l");
    let (prefix, rows) = model.copy_snapshot();
    assert_eq!(prefix, ["saved primary history"]);
    assert_eq!(rows[0].text, "primary");
  }

  #[test]
  fn buffer_tracking_handles_aliases_combined_modes_fragments_and_reset() {
    for mode in [47, 1047, 1049] {
      let mut model = model();
      model.set_history(vec!["primary prefix".into()]);
      model.feed(format!("\x1b[?25;{mode}").as_bytes());
      assert_eq!(model.copy_snapshot().0, ["primary prefix"]);
      model.feed(b"h");
      assert_eq!(model.copy_snapshot().0, Vec::<String>::new());
      model.feed(b"\x1bc");
      model.set_history(vec!["new primary prefix".into()]);
      assert_eq!(model.copy_snapshot().0, ["new primary prefix"]);
    }
  }

  #[test]
  fn checkpoint_restoration_keeps_the_active_alternate_copy_screen() {
    let mut source = model();
    source.feed(b"primary\x1b[?1049h\x1b[3;1Hbottom");
    let mut restored = model();
    restored.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 1,
      terminal_size: TerminalSize {
        columns: 12,
        rows: 3,
        ..TerminalSize::default()
      },
      payload: source.vt.dump().into_bytes(),
      input_prefix: Vec::new(),
    });
    restored.set_history(vec!["primary history".into()]);
    let (prefix, rows) = restored.copy_snapshot();
    assert_eq!(prefix, Vec::<String>::new());
    assert_eq!(rows[2].text, "bottom");
    assert_eq!(restored.vt.cursor().row, 2);
    restored.feed(b"\x1b[?1049l");
    assert_eq!(restored.copy_snapshot().0, ["primary history"]);
  }

  #[test]
  fn history_survives_live_output_and_checkpoint_replacement_without_duplication() {
    let mut model = model();
    model.set_history(vec!["before-attach".into()]);
    model.feed(b"one\r\ntwo\r\nthree\r\nfour");
    let text = model.copy_lines().join("\n");
    assert!(text.starts_with("before-attach\none\ntwo\nthree\nfour"));
    let frozen = model.copy_lines();
    model.feed(b"\r\nfive");
    assert!(!frozen.join("\n").contains("five"));
    model.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 100,
      terminal_size: TerminalSize {
        columns: 12,
        rows: 3,
        pixel_width: 0,
        pixel_height: 0,
      },
      payload: b"four\r\nfive".to_vec(),
      input_prefix: Vec::new(),
    });
    model.set_history(vec![
      "before-attach".into(),
      "one".into(),
      "two".into(),
      "three".into(),
    ]);
    let text = model.copy_lines().join("\n");
    assert_eq!(text.matches("one").count(), 1);
    assert_eq!(text.matches("four").count(), 1);
    model.feed(b"\x1b[3J");
    assert!(!model.copy_lines().join("\n").contains("before-attach"));
  }

  #[test]
  fn queries_and_bracketed_paste_are_pane_local() {
    let mut model = model();
    assert_eq!(model.feed(b"ab\x1b[6n"), b"\x1b[1;3R");
    model.feed(b"\x1b[?2004h");
    assert!(model.bracketed_paste);
    model.feed(b"\x1b]0;[?2004l\x07");
    assert!(model.bracketed_paste);
    model.feed(b"\x1b[?2004l");
    assert!(!model.bracketed_paste);
  }

  #[test]
  fn input_modes_follow_combined_fragmented_controls_and_checkpoint_restore() {
    use ctmux_core::mouse::{MouseEncoding, MouseTracking};
    let mut model = model();
    model.feed(b"\x1b[?1002;100");
    model.feed(b"6;2004h");
    assert_eq!(model.input_modes.mouse().tracking(), MouseTracking::Drag);
    assert_eq!(model.input_modes.mouse().encoding(), MouseEncoding::Sgr);
    assert!(model.bracketed_paste);
    let mut payload = model.input_modes.restore_sequences();
    payload.push_str(&model.vt.dump());
    model.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 1,
      terminal_size: TerminalSize {
        columns: 12,
        rows: 3,
        pixel_width: 0,
        pixel_height: 0,
      },
      payload: payload.into_bytes(),
      input_prefix: Vec::new(),
    });
    assert_eq!(model.input_modes.mouse().tracking(), MouseTracking::Drag);
    assert!(model.bracketed_paste);
    model.feed(b"\x1bc");
    assert!(!model.input_modes.mouse().enabled());
    assert!(!model.bracketed_paste);
  }

  #[test]
  fn modified_keys_require_negotiated_support_and_queries_report_pane_state() {
    let mut legacy = model();
    assert_eq!(legacy.feed(b"\x1b[>4;2m\x1b[?4m"), Vec::<u8>::new());
    assert_eq!(legacy.modify_other_keys(), ModifyOtherKeys::Off);

    let mut supported = model();
    supported.extended_keys = true;
    assert_eq!(supported.feed(b"\x1b[?4m"), b"\x1b[>4;0m");
    assert_eq!(supported.feed(b"\x1b[>4;"), Vec::<u8>::new());
    assert_eq!(supported.feed(b"2m\x1b[?4m"), b"\x1b[>4;2m");
    assert_eq!(supported.modify_other_keys(), ModifyOtherKeys::Mode2);
    assert_eq!(supported.feed(b"\x1b]0;[?4m\x07"), Vec::<u8>::new());
    assert_eq!(supported.feed("\u{9b}?4m".as_bytes()), b"\x1b[>4;2m");
    for terminator in ["\u{9c}", "\x18", "\x1a", "\x1b\\"] {
      assert_eq!(supported.feed(b"\x1b]title"), Vec::<u8>::new());
      assert_eq!(supported.feed(terminator.as_bytes()), Vec::<u8>::new());
      assert_eq!(supported.feed(b"\x1b[?4m"), b"\x1b[>4;2m");
    }
    assert_eq!(
      supported.feed("\u{9d}title ?4m\u{9c}".as_bytes()),
      Vec::<u8>::new()
    );
    assert_eq!(supported.feed(b"\x1b[?4m"), b"\x1b[>4;2m");
    assert_eq!(supported.feed(b"\x1b[>4n\x1b[?4m"), b"\x1b[>4;0m");
  }

  #[test]
  fn checkpoint_preserves_keyboard_capability_without_replying_to_old_queries() {
    let mut supported = model();
    supported.extended_keys = true;
    supported.restore(&TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 12,
      terminal_size: TerminalSize::default(),
      payload: b"\x1b[>4;2m\x1b[?4m".to_vec(),
      input_prefix: Vec::new(),
    });
    assert!(supported.extended_keys);
    assert_eq!(supported.modify_other_keys(), ModifyOtherKeys::Mode2);
    assert_eq!(supported.feed(b"\x1b[?4m"), b"\x1b[>4;2m");
  }

  #[test]
  fn checkpoint_parser_prefix_completes_mouse_modes_after_restore() {
    use ctmux_core::mouse::MouseEncoding;
    for prefix in ["\x1b[?100", "\x1b]title\x1b[?100", "\x1bPdata\u{9b}?100"] {
      let mut source = model();
      source.feed(b"\x1b[?1002h");
      source.feed(prefix.as_bytes());
      let mut payload = source.input_modes.restore_sequences();
      payload.push_str(&source.vt.dump());
      let mut restored = model();
      restored.restore(&TerminalCheckpoint {
        format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 1,
        terminal_size: TerminalSize {
          columns: 12,
          rows: 3,
          pixel_width: 0,
          pixel_height: 0,
        },
        payload: payload.into_bytes(),
        input_prefix: Vec::new(),
      });
      assert_eq!(
        restored.input_modes.mouse().encoding(),
        MouseEncoding::Legacy
      );
      source.feed(b"6h");
      restored.feed(b"6h");
      assert_eq!(restored.input_modes.mouse().encoding(), MouseEncoding::Sgr);
      assert_eq!(restored.input_modes.mouse(), source.input_modes.mouse());
      assert_eq!(restored.vt.dump(), source.vt.dump());
    }
  }

  #[test]
  fn invalid_utf8_cancels_an_incomplete_mouse_control_like_the_screen_parser() {
    let mut model = model();
    model.feed(b"\x1b[?100\xff2h");
    assert!(!model.input_modes.mouse().enabled());
    assert!(model.vt.text()[0].starts_with("2h"));
  }

  #[test]
  fn history_publication_keeps_the_current_screen_and_rejects_stale_work() {
    let size = TerminalSize {
      columns: 12,
      rows: 3,
      ..TerminalSize::default()
    };
    let mut source = avt::Vt::builder().size(12, 3).scrollback_limit(10).build();
    drop(source.feed_str("old\r\none\r\ntwo\r\ncurrent"));
    let checkpoint = TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 0,
      terminal_size: size,
      payload: source.dump().into_bytes(),
      input_prefix: Vec::new(),
    };
    let rows = [ctmux_proto::TerminalHistoryRow {
      styles: Vec::new(),
      text: "old".into(),
      wrapped: false,
    }];
    let mut model = Model::new(&checkpoint.terminal_size);
    model.restore(&checkpoint);
    model.feed(b"-new");
    let stale = ctmux_client::history::restore_projection(&checkpoint, &rows, 10).unwrap();
    let current_dump = model.vt.dump();
    assert!(!model.adopt_history_projection(stale, Vec::new(), HistoryCoverage::Complete));
    assert_eq!(model.vt.dump(), current_dump);
    let mut caught_up = ctmux_client::history::restore_projection(&checkpoint, &rows, 10).unwrap();
    drop(caught_up.feed_str("-new"));
    assert!(model.adopt_history_projection(caught_up, Vec::new(), HistoryCoverage::Limited));
    assert_eq!(model.vt.dump(), current_dump);
    assert!(model.copy_lines().join("\n").starts_with("old\none"));
    assert_eq!(model.coverage, HistoryCoverage::Limited);
  }
}
