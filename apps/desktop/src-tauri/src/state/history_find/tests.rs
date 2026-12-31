use super::*;
use ctmux_proto::{TerminalHistoryStyleSpan, TerminalStyle};

fn manifest(count: u64) -> TerminalHistoryManifest {
  TerminalHistoryManifest {
    snapshot_id: "deep".into(),
    sequence: 1234,
    generation: 12,
    revision: 15,
    total_rows: count,
    deferred_rows: 0,
    total_bytes: 0,
    total_lines: count,
    first_line: 0,
    truncated: false,
    content_hash: "a".repeat(64),
    scrollback_limit: 10_000,
    delta: None,
  }
}

fn line(text: &str) -> TerminalHistoryRow {
  TerminalHistoryRow {
    text: text.into(),
    wrapped: false,
    styles: vec![],
  }
}

fn fixture(rows: Vec<TerminalHistoryRow>) -> Arc<Window> {
  let state = HistoryFind::default();
  let total = rows.len() as u64;
  state.request(10_000, Some(1));
  state.replace(&TerminalSize::default(), Some(&manifest(total)));
  let (_, prefix) = state.ready("deep", rows.into());
  assert!(prefix.is_some());
  state.window(1, "deep").unwrap()
}

#[test]
fn only_find_on_a_matching_complete_checkpoint_keeps_a_prefix() {
  let state = HistoryFind::default();
  let rows: Arc<_> = Arc::<[_]>::from(vec![line("prompt"); 1000]);
  let size = TerminalSize::default();
  let full = manifest(1000);
  state.request(10_000, None);
  state.replace(&size, Some(&full));
  let (ordinary, prefix) = state.ready("deep", Arc::clone(&rows));
  assert!(prefix.is_none() && Arc::ptr_eq(&ordinary, &rows));

  state.request(10_000, Some(8));
  let mut pending = manifest(64);
  pending.deferred_rows = 936;
  state.replace(&size, Some(&pending));
  assert!(state.ready("deep", rows[..64].into()).1.is_none());
  state.replace(&size, Some(&full));
  assert!(state.ready("old", Arc::clone(&rows)).1.is_none());
  let (suffix, prefix) = state.ready("deep", Arc::clone(&rows));
  assert_eq!(prefix, Some(HistoryFindPrefix { id: 8, rows: 744 }));
  assert_eq!(&*suffix, &rows[744..]);
  assert!(state.window(9, "deep").is_none());
  assert!(state.window(8, "old").is_none());
  state.release(7);
  assert!(Arc::ptr_eq(&state.window(8, "deep").unwrap().rows, &rows));
  state.release(8);
  assert!(state.window(8, "deep").is_none());
  drop(ordinary);
  assert_eq!(Arc::strong_count(&rows), 1);
}

#[test]
fn close_replacement_or_resize_retires_the_find_window() {
  let state = HistoryFind::default();
  let size = TerminalSize::default();
  for id in 1..=4 {
    state.request(10_000, Some(id));
    if id == 1 {
      state.release(id);
    }
    state.replace(&size, Some(&manifest(500)));
    if id == 2 {
      state.release(id);
    }
    let (suffix, prefix) = state.ready("deep", vec![line("abc"); 500].into());
    assert_eq!(suffix.len(), 256);
    assert_eq!(prefix, Some(HistoryFindPrefix { id, rows: 244 }));
    assert_eq!(state.window(id, "deep").is_some(), id > 2);
    if id == 3 {
      state.clear();
    }
    if id == 4 {
      state.replace(&size, Some(&manifest(500)));
    }
    assert!(state.window(id, "deep").is_none());
  }
}

#[test]
fn a_wrap_across_the_cut_moves_the_whole_logical_line_to_xterm() {
  let mut rows = vec![line("same"); 10_000];
  rows[9743].wrapped = true;
  rows[9743].text = format!("{:>80}", "br");
  rows[9744] = line("idge");
  rows[9999].wrapped = true;
  let window = fixture(rows);
  assert_eq!(window.prefix, 9743);
  assert_eq!(window.search("bridge", false, false), Some(vec![]));
  assert_eq!(window.search("same", true, false).unwrap().len(), 2 * 9743);
  assert!(window.page(10_000, 1).is_none());
  assert!(window.page(usize::MAX, 1).is_none());
  assert!(window.page(9999, 2).is_none());
  assert!(window.page(0, 0).is_none());
  assert!(window.page(1, 513).is_none());
}

#[test]
fn ranges_use_original_scalar_offsets_and_preserve_wrapping_styles_and_overlaps() {
  let mut rows = vec![line(""); 260];
  rows[0] = line("界面 École banana");
  rows[0].styles.push(TerminalHistoryStyleSpan {
    start: 3,
    length: 5,
    style: TerminalStyle {
      bold: true,
      ..Default::default()
    },
  });
  rows[1] = line(&format!("{:>80}", "br"));
  rows[1].wrapped = true;
  rows[2] = line("idge");
  rows[3] = line("xlog log_ log 中log İ Σςσ");
  let window = fixture(rows);
  assert!(window.page(0, 1).unwrap()[0].styles[0].style.bold);
  assert_eq!(
    window.search("E\u{301}COLE", false, true),
    Some(vec![-317, -312])
  );
  assert_eq!(window.search("école", true, true), Some(vec![]));
  assert_eq!(
    window.search("ana", false, false),
    Some(vec![-310, -307, -308, -305])
  );
  assert_eq!(window.search("bridge", true, true), Some(vec![-162, -156]));
  assert_eq!(window.search("br", true, true), Some(vec![]));
  assert_eq!(window.search("idge", true, true), Some(vec![]));
  assert_eq!(window.search("LOG", false, true), Some(vec![-70, -67]));
  assert_eq!(
    window.search("i\u{307}", false, false),
    Some(vec![-61, -60])
  );
  assert_eq!(
    window.search("σ", false, false),
    Some(vec![-59, -58, -58, -57, -57, -56])
  );
  assert_eq!(window.search("log", true, false).unwrap().len(), 8);
}

#[test]
fn fall_back_on_ambiguous_offsets_dense_queries_or_outsize_windows() {
  let mut rows = vec![line("x"); 1000];
  rows[0] = line("e\u{301}");
  assert!(fixture(rows.clone()).search("é", false, false).is_none());
  let dense = fixture(vec![line(&"a".repeat(80)); 1000]);
  assert!(dense.search("a", true, false).is_none());
  assert!(dense.search("", true, false).is_none());
  assert!(dense.search(&"x".repeat(4097), true, false).is_none());
  let size = TerminalSize::default();
  for row in &mut rows {
    row.wrapped = true;
  }
  assert!(Window::new(1, "deep".into(), 1000, &size, &rows.into()).is_none());
  let mut large = vec![line("a"); 1000];
  large[0].text.reserve(MAX_WINDOW_BYTES);
  assert!(Window::new(1, "deep".into(), 1000, &size, &large.into()).is_none());
  assert!(Window::new(1, "deep".into(), 200, &size, &vec![line("x"); 200].into()).is_none());
}
