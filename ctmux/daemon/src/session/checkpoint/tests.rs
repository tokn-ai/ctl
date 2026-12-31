#[cfg(unix)]
use super::{COMPACT_LENGTH_BYTES, take_compact_bytes};
use super::{CheckpointError, CheckpointLimits, SavedTerminal, VERSION};
use crate::session::TerminalState;
use ctmux_core::mouse::{ModifyOtherKeys, MouseEncoding};
use ctmux_proto::{TerminalSize, TuiHint};

const MAX_ENCODED_BYTES: usize = 1024 * 1024;
const CHECKPOINT_EVERY_WRITE: u64 = 1;

fn limits() -> CheckpointLimits {
  CheckpointLimits {
    max_encoded_bytes: MAX_ENCODED_BYTES,
    max_journal_bytes: 1024,
    vt: avt::StateLimits::default(),
  }
}

fn size(columns: u16, rows: u16) -> TerminalSize {
  TerminalSize {
    columns,
    rows,
    ..TerminalSize::default()
  }
}

fn restore(terminal: &TerminalState) -> TerminalState {
  let bytes = terminal
    .encode_runtime_checkpoint(MAX_ENCODED_BYTES)
    .unwrap();
  let restored = TerminalState::decode_runtime_checkpoint(&bytes, limits()).unwrap();
  assert_equivalent(terminal, &restored);
  assert_eq!(
    restored
      .encode_runtime_checkpoint(MAX_ENCODED_BYTES)
      .unwrap(),
    bytes,
  );
  #[cfg(unix)]
  {
    let compact = terminal
      .encode_compact_runtime_checkpoint(limits())
      .unwrap();
    let compact_restored =
      TerminalState::decode_compact_runtime_checkpoint(&compact, limits()).unwrap();
    assert_equivalent(terminal, &compact_restored);
    assert_eq!(
      compact_restored
        .encode_runtime_checkpoint(MAX_ENCODED_BYTES)
        .unwrap(),
      bytes,
    );
  }
  restored
}

fn assert_equivalent(uninterrupted: &TerminalState, restored: &TerminalState) {
  assert_eq!(
    uninterrupted.terminal.export_state(),
    restored.terminal.export_state(),
  );
  assert_eq!(
    uninterrupted.input_modes.export_state(),
    restored.input_modes.export_state(),
  );
  assert_eq!(
    uninterrupted.alternate_screen.export_state(),
    restored.alternate_screen.export_state(),
  );
  assert_eq!(
    uninterrupted.history_control_parser.export_state(),
    restored.history_control_parser.export_state(),
  );
  assert_eq!(uninterrupted.pending_input, restored.pending_input);
  assert_eq!(uninterrupted.terminal_size, restored.terminal_size);
  assert_eq!(uninterrupted.shell_state, restored.shell_state);
  assert_eq!(uninterrupted.checkpoint, restored.checkpoint);
  assert_eq!(
    uninterrupted.checkpoint_history,
    restored.checkpoint_history,
  );
  assert_eq!(
    uninterrupted.checkpoint_history_rows,
    restored.checkpoint_history_rows,
  );
  assert_eq!(uninterrupted.geometry_revision, restored.geometry_revision);
  assert_eq!(uninterrupted.durable_history, restored.durable_history);
  assert_eq!(
    uninterrupted.journal.snapshot_from(None).unwrap(),
    restored.journal.snapshot_from(None).unwrap(),
  );
}

#[test]
fn a_full_scrollback_is_complete_until_the_first_eviction() {
  let size = size(8, 2);
  let limit = crate::session::terminal_scrollback_rows(&size);
  let mut terminal =
    TerminalState::new(size, 1024, crate::session::TERMINAL_HISTORY_CAPACITY_BYTES);
  let initial = format!("{}last\r\nprompt", "row\r\n".repeat(limit));
  terminal.append_output(initial.as_bytes(), CHECKPOINT_EVERY_WRITE);
  assert_eq!(terminal.checkpoint_history_rows.len(), limit);
  assert_eq!(terminal.durable_history.next_row, 0);
  assert!(!terminal.checkpoint_history.truncated);

  terminal.append_output(b"\r\nnext", CHECKPOINT_EVERY_WRITE);
  assert_eq!(terminal.checkpoint_history_rows.len(), limit);
  assert_eq!(terminal.durable_history.next_row, 1);
  assert!(terminal.checkpoint_history.truncated);

  terminal.append_output(b"\x1b[3J", CHECKPOINT_EVERY_WRITE);
  assert_eq!(terminal.durable_history.next_row, 0);
  assert!(!terminal.checkpoint_history.truncated);
}

#[test]
fn a_wider_checkpoint_can_exclude_rows_still_in_avt() {
  let wide = size(500, 2);
  let limit = crate::session::terminal_scrollback_rows(&wide);
  let mut terminal = TerminalState::new(
    size(8, 2),
    1024,
    crate::session::TERMINAL_HISTORY_CAPACITY_BYTES,
  );
  let initial = format!("{}last\r\nprompt", "row\r\n".repeat(limit + 1));
  terminal.append_output(initial.as_bytes(), CHECKPOINT_EVERY_WRITE);
  assert_eq!(terminal.checkpoint_history_rows.len(), limit + 1);
  assert!(!terminal.checkpoint_history.truncated);

  assert!(terminal.resize(wide));
  assert_eq!(terminal.durable_history.next_row, 0);
  assert_eq!(terminal.checkpoint_history_rows.len(), limit);
  assert!(terminal.checkpoint_history.truncated);
}

#[test]
fn preserves_pending_history_frontier_across_exec() {
  let mut uninterrupted = TerminalState::new(size(8, 2), 128, 1024);
  uninterrupted.terminal = avt::Vt::builder().size(8, 2).scrollback_limit(2).build();
  uninterrupted.append_output(
    b"one\r\ntwo\r\nthree\r\nfour\r\nfive",
    CHECKPOINT_EVERY_WRITE,
  );
  assert_eq!(uninterrupted.durable_history.next_row, 1);
  assert_eq!(uninterrupted.durable_history.pending[0].text, "one");
  assert!(uninterrupted.checkpoint_history.truncated);
  let mut restored = restore(&uninterrupted);
  append_both(
    &mut uninterrupted,
    &mut restored,
    b"\r\nsix",
    CHECKPOINT_EVERY_WRITE,
  );
  assert_eq!(restored.durable_history.pending[1].text, "two");
  restored.durable_history.acknowledge(0, 1);
  assert_eq!(restored.durable_history.next_row, 2);
  assert_eq!(restored.durable_history.pending.len(), 1);
}

fn append_both(
  uninterrupted: &mut TerminalState,
  restored: &mut TerminalState,
  data: &[u8],
  interval: u64,
) {
  let update = uninterrupted.append_output(data, interval);
  assert!(update.0);
  assert_eq!(restored.append_output(data, interval), update);
  assert_equivalent(uninterrupted, restored);
}

#[test]
fn resumes_partial_controls_and_decodes_later_pty_bytes() {
  let mut uninterrupted = TerminalState::new(size(20, 3), 128, 256);
  uninterrupted.append_output(
    b"\x1b[>4;2m\x1b[?1002;2004h\x1b[?1006",
    CHECKPOINT_EVERY_WRITE,
  );
  let mut restored = restore(&uninterrupted);
  append_both(
    &mut uninterrupted,
    &mut restored,
    b"h\x1b[38;2;12;34;56m\xf0\x9f",
    CHECKPOINT_EVERY_WRITE,
  );
  assert_eq!(restored.input_modes.mouse().encoding(), MouseEncoding::Sgr);
  assert!(restored.input_modes.bracketed_paste());
  assert_eq!(
    restored.input_modes.modify_other_keys(),
    ModifyOtherKeys::Mode2,
  );
  assert_eq!(restored.pending_input, [0xf0, 0x9f]);

  let mut restored = restore(&restored);
  append_both(
    &mut uninterrupted,
    &mut restored,
    b"\x8c\x8a!\xff",
    CHECKPOINT_EVERY_WRITE,
  );
  assert_eq!(restored.pending_input, b"");
  assert!(restored.terminal.text().concat().contains("🌊!�"));
  let color = avt::Color::rgb(12, 34, 56);
  assert!(
    restored
      .terminal
      .lines()
      .flat_map(avt::Line::cells)
      .any(|cell| { cell.pen().foreground() == Some(color) })
  );
}

#[test]
fn alternate_resize_retains_styled_rows_until_deferred_history_clear() {
  let mut uninterrupted = TerminalState::new(size(8, 2), 128, 8);
  uninterrupted.append_output(
    b"old-1\r\nold-2\r\n\x1b[1;31mretain\x1b[0m\r\nscreen\r\nlive\x1b[?1049hUI",
    CHECKPOINT_EVERY_WRITE,
  );
  let sequence_before_resize = uninterrupted.journal.next_sequence();
  assert!(uninterrupted.resize(size(5, 2)));
  assert!(uninterrupted.resize(size(6, 2)));
  assert_eq!(uninterrupted.geometry_revision, 2);
  assert_eq!(
    uninterrupted.last_geometry_change_sequence,
    Some(sequence_before_resize),
  );
  assert!(uninterrupted.history_alternate_screen);
  assert!(uninterrupted.primary_reflow_pending);
  assert_eq!(uninterrupted.checkpoint_history.lines, ["retain"]);
  assert!(uninterrupted.checkpoint_history.truncated);
  assert_eq!(uninterrupted.primary_history_rows.len(), 3);
  assert_eq!(uninterrupted.primary_history_rows[2].styles.len(), 1);

  uninterrupted.append_output(b"\x1b[3", CHECKPOINT_EVERY_WRITE);
  let mut restored = restore(&uninterrupted);
  assert!(restored.primary_reflow_pending);
  for styled in [false, true] {
    let expected = uninterrupted
      .checkpoint_history_rows
      .encoded(styled)
      .unwrap();
    let actual = restored.checkpoint_history_rows.encoded(styled).unwrap();
    assert_eq!(actual.data, expected.data);
    assert_eq!(actual.content_hash, expected.content_hash);
  }
  append_both(
    &mut uninterrupted,
    &mut restored,
    b"J\x1b[?1049",
    CHECKPOINT_EVERY_WRITE,
  );
  assert!(restored.history_clear_pending);
  assert!(restored.primary_reflow_pending);
  assert_eq!(restored.checkpoint_history.generation, 1);
  assert_eq!(restored.geometry_revision, 3);

  let mut restored = restore(&restored);
  assert!(restored.history_clear_pending);
  assert!(restored.primary_reflow_pending);
  append_both(
    &mut uninterrupted,
    &mut restored,
    b"l",
    CHECKPOINT_EVERY_WRITE,
  );
  assert!(!restored.history_clear_pending);
  assert!(!restored.primary_reflow_pending);
  assert!(!restored.history_alternate_screen);
  assert_eq!(restored.shell_state.tui_hint, TuiHint::Inline);
  assert_eq!(restored.geometry_revision, 4);
  assert_eq!(restored.checkpoint_history.generation, 1);
  assert!(restored.checkpoint_history_rows.is_empty());
  assert!(!restored.terminal.text().concat().contains("old-"));

  let final_size = size(10, 3);
  assert!(uninterrupted.resize(final_size.clone()));
  assert!(restored.resize(final_size));
  assert_eq!(restored.geometry_revision, 5);
  assert!(restored.checkpoint_history_rows.is_empty());
  assert_equivalent(&uninterrupted, &restored);
}

#[test]
fn journal_keeps_evicted_offsets_bounded_frames_and_geometry_fences() {
  let interval = u64::MAX;
  let mut uninterrupted = TerminalState::new(size(8, 2), 10, 64);
  uninterrupted.append_output(b"abcd", interval);
  assert!(uninterrupted.resize(size(7, 2)));
  uninterrupted.append_output(b"efgh", interval);
  uninterrupted.append_output(b"ijkl", interval);

  let mut restored = restore(&uninterrupted);
  let bounds = restored.journal.bounds_from(Some(1)).unwrap();
  assert!(bounds.history_gap);
  assert_eq!((bounds.earliest_sequence, bounds.next_sequence), (2, 12));
  assert_eq!(bounds.replay_from, 2);
  assert_eq!(restored.checkpoint.sequence, 4);
  assert!(restored.needs_geometry_checkpoint(4, Some(0)));
  assert!(!restored.needs_geometry_checkpoint(4, Some(1)));
  assert!(!restored.needs_geometry_checkpoint(5, None));
  assert!(restored.journal.read_frame(1, 3).is_none());
  let first = restored.journal.read_frame(3, 3).unwrap();
  assert_eq!((first.sequence_start, first.sequence_end()), (3, 6));
  assert_eq!(first.data, b"def");
  let second = restored
    .journal
    .read_frame(first.sequence_end(), 16)
    .unwrap();
  assert_eq!(second.data, b"ghijkl");

  append_both(
    &mut uninterrupted,
    &mut restored,
    b"mnopqrstuvwxyz",
    interval,
  );
  let restored = restore(&restored);
  let bounds = restored.journal.bounds_from(Some(4)).unwrap();
  assert!(bounds.history_gap);
  assert_eq!((bounds.earliest_sequence, bounds.next_sequence), (16, 26));
  assert_eq!(restored.checkpoint.sequence, 26);
  let geometry = restored.last_geometry_checkpoint.as_ref().unwrap();
  assert_eq!(geometry.checkpoint.sequence, 4);
  assert_eq!(geometry.geometry_revision, 1);
  assert_eq!(
    restored.journal.read_frame(16, 32).unwrap().data,
    b"qrstuvwxyz"
  );
}

#[test]
fn encode_and_decode_enforce_the_byte_limit() {
  let mut state = TerminalState::new(size(8, 3), 32, 128);
  state.append_output(b"raw output", u64::MAX);
  let original = state.encode_runtime_checkpoint(MAX_ENCODED_BYTES).unwrap();
  assert_eq!(
    state.encode_runtime_checkpoint(original.len()).unwrap(),
    original
  );
  let too_small = original.len() - 1;
  assert!(
    matches!(state.encode_runtime_checkpoint(too_small), Err(CheckpointError::EncodedLimit(limit)) if limit == too_small)
  );
  // The invalid input must be rejected on size before trying to parse it.
  assert!(matches!(
    TerminalState::decode_runtime_checkpoint(
      b"not json",
      CheckpointLimits {
        max_encoded_bytes: 2,
        ..limits()
      }
    ),
    Err(CheckpointError::EncodedLimit(2))
  ));
  assert!(matches!(
    TerminalState::decode_runtime_checkpoint(
      &original,
      CheckpointLimits {
        max_journal_bytes: 31,
        ..limits()
      }
    ),
    Err(CheckpointError::Journal(_))
  ));
  assert_eq!(
    state.encode_runtime_checkpoint(MAX_ENCODED_BYTES).unwrap(),
    original
  );
}

#[cfg(unix)]
#[test]
fn compact_checkpoint_preserves_styled_state_under_the_encoded_limit() {
  let mut state = TerminalState::new(size(20, 3), 128, 1024);
  state.append_output(
    b"raw-history-only\r\nnew\r\n\x1b[1;38;2;10;20;30mwide \xe7\x95\x8c\r\n\x1b[?1006",
    CHECKPOINT_EVERY_WRITE,
  );
  let json = state.encode_runtime_checkpoint(MAX_ENCODED_BYTES).unwrap();
  let compact = state.encode_compact_runtime_checkpoint(limits()).unwrap();
  assert!(compact.len() < json.len() / 2);
  let mut metadata = compact.as_slice();
  let raw = take_compact_bytes(&mut metadata).unwrap();
  let text = b"raw-history-only";
  assert!(raw.windows(text.len()).any(|window| window == text));
  assert!(!metadata.windows(text.len()).any(|window| window == text));
  assert!(raw.windows(4).any(|window| window == b"\x1b[1;"));
  assert_eq!(
    serde_json::from_slice::<SavedTerminal>(metadata)
      .unwrap()
      .delivery
      .checkpoint
      .payload,
    b"",
  );
  let exact_limit = CheckpointLimits {
    max_encoded_bytes: compact.len(),
    ..limits()
  };
  assert_eq!(
    state
      .encode_compact_runtime_checkpoint(exact_limit)
      .unwrap(),
    compact
  );
  let mut restored =
    TerminalState::decode_compact_runtime_checkpoint(&compact, exact_limit).unwrap();
  assert_equivalent(&state, &restored);
  assert_eq!(
    restored
      .encode_runtime_checkpoint(MAX_ENCODED_BYTES)
      .unwrap(),
    json
  );
  let too_small = CheckpointLimits {
    max_encoded_bytes: compact.len() - 1,
    ..limits()
  };
  assert!(matches!(
    state.encode_compact_runtime_checkpoint(too_small),
    Err(CheckpointError::EncodedLimit(limit)) if limit == too_small.max_encoded_bytes
  ));
  assert!(matches!(
    TerminalState::decode_compact_runtime_checkpoint(&compact, too_small),
    Err(CheckpointError::EncodedLimit(limit)) if limit == too_small.max_encoded_bytes
  ));
  let small_journal = CheckpointLimits {
    max_journal_bytes: 127,
    ..limits()
  };
  assert!(
    state
      .encode_compact_runtime_checkpoint(small_journal)
      .is_err()
  );
  assert!(TerminalState::decode_compact_runtime_checkpoint(&compact, small_journal).is_err());
  append_both(
    &mut state,
    &mut restored,
    b"h\r\nsuffix",
    CHECKPOINT_EVERY_WRITE,
  );
}

#[cfg(unix)]
#[test]
fn compact_checkpoint_rejects_malformed_content() {
  let state = TerminalState::new(size(10, 2), 128, 1024);
  let mut compact = state.encode_compact_runtime_checkpoint(limits()).unwrap();
  let (prefix, _) = compact.split_first_chunk::<COMPACT_LENGTH_BYTES>().unwrap();
  let length = u32::from_be_bytes(*prefix);
  assert!(matches!(
    TerminalState::decode_compact_runtime_checkpoint(
      &compact[..COMPACT_LENGTH_BYTES - 1],
      limits()
    ),
    Err(CheckpointError::Invalid("missing compact content length"))
  ));
  assert!(matches!(
    TerminalState::decode_compact_runtime_checkpoint(&compact[..COMPACT_LENGTH_BYTES], limits()),
    Err(CheckpointError::Invalid("truncated compact content"))
  ));
  let content_end = COMPACT_LENGTH_BYTES + length as usize;
  let mut metadata: serde_json::Value = serde_json::from_slice(&compact[content_end..]).unwrap();
  metadata["pending_input"] = serde_json::json!([255]);
  let mut hidden_content = compact[..content_end].to_vec();
  serde_json::to_writer(&mut hidden_content, &metadata).unwrap();
  assert!(matches!(
    TerminalState::decode_compact_runtime_checkpoint(&hidden_content, limits()),
    Err(CheckpointError::Invalid("compact content in JSON metadata"))
  ));
  compact.insert(content_end, b'x');
  compact[..COMPACT_LENGTH_BYTES].copy_from_slice(&(length + 1).to_be_bytes());
  assert!(matches!(
    TerminalState::decode_compact_runtime_checkpoint(&compact, limits()),
    Err(CheckpointError::Invalid("trailing compact content"))
  ));
}

#[test]
fn private_history_restores_del_cells_without_rewriting_them() {
  let mut state = TerminalState::new(size(12, 2), 64, 128);
  state.append_output(b"a\x7fb\r\nnext\r\nlast", CHECKPOINT_EVERY_WRITE);
  assert!(state.primary_history_rows[0].text.contains('\x7f'));
  let restored = restore(&state);
  assert_eq!(
    restored.primary_history_rows[0].text,
    state.primary_history_rows[0].text
  );
}

#[test]
fn corrupted_terminal_boundaries_and_metadata_are_rejected() {
  type Corruption = (&'static str, fn(&mut SavedTerminal));

  let mut state = TerminalState::new(size(8, 3), 32, 128);
  state.append_output(b"raw output", CHECKPOINT_EVERY_WRITE);
  state.resize(size(7, 3));

  let decode = |saved: &SavedTerminal| {
    TerminalState::decode_runtime_checkpoint(&serde_json::to_vec(saved).unwrap(), limits())
  };
  let mut saved = SavedTerminal::capture(&state);
  saved.version = VERSION + 1;
  assert!(matches!(decode(&saved), Err(CheckpointError::Version(_))));

  let invalid: [Corruption; 12] = [
    ("complete UTF-8 tail", |saved| {
      saved.pending_input = b"a".to_vec();
    }),
    ("live tail differs from the journal", |saved| {
      saved.pending_input = vec![0xe6];
    }),
    ("checkpoint tail differs from the journal", |saved| {
      saved.delivery.checkpoint.input_prefix = vec![0xe6];
    }),
    ("wrong active buffer", |saved| {
      saved.history_alternate_screen = true;
    }),
    ("mismatched grid", |saved| {
      saved.delivery.checkpoint.terminal_size.columns += 1;
    }),
    ("future replay cursor", |saved| {
      saved.delivery.checkpoint.sequence += 1;
    }),
    ("pair at different cursors", |saved| {
      saved.delivery.history.sequence -= 1;
    }),
    ("out-of-bounds keyboard preamble", |saved| {
      saved.delivery.keyboard_prefix_bytes = usize::MAX;
    }),
    ("missing resize checkpoint", |saved| {
      saved.last_replacement = None;
    }),
    ("bad replacement revision", |saved| {
      saved.last_replacement.as_mut().unwrap().geometry_revision += 1;
    }),
    ("wrong retained history byte count", |saved| {
      saved.history.retained_bytes += 1;
    }),
    ("logical history without its physical rows", |saved| {
      saved.history.lines.push_back("invented".into());
      saved.history.retained_bytes = "invented\n".len();
    }),
  ];
  for (case, corrupt) in invalid {
    let mut saved = SavedTerminal::capture(&state);
    corrupt(&mut saved);
    assert!(
      matches!(decode(&saved), Err(CheckpointError::Invalid(_))),
      "{case}"
    );
  }
}

#[test]
fn program_status_and_partial_osc_survive_handoff() {
  let mut terminal = TerminalState::new(size(8, 2), 1024, 1024);
  terminal.append_output(
    b"\x1b]7501;state=working:app=codex\x07\x1b]7501;state=blocked:id=child\x1b",
    1,
  );
  let mut restored = restore(&terminal);
  restored.append_output(b"\\", 1);
  let status = restored.shell_state.program_status.unwrap();
  assert_eq!(status.records.len(), 2);
  assert_eq!(status.app_for(status.primary().unwrap()), Some("codex"));
}
