//! Read the live emulator at a single output boundary. No replay, attachment,
//! checkpoint generation or access to the durable archive is needed.
use super::{Terminal, lock};
use avt::terminal::BufferType;
use ctmux_proto::{CaptureBuffer, MAX_CAPTURE_BYTES, MAX_CAPTURE_LINES, PaneCapture};

// Also bound work on mostly blank grids where a byte limit alone cannot help.
const MAX_SCAN_CELLS: usize = 2 * 1024 * 1024;

impl Terminal {
  pub(crate) fn capture_pane(&self, lines: Option<u16>, join_wrapped: bool) -> PaneCapture {
    let state = lock(&self.state);
    let owner = lock(&self.owner).clone();
    let vt = &state.terminal;
    let buffer = match vt.active_buffer_type() {
      BufferType::Primary => CaptureBuffer::Primary,
      BufferType::Alternate => CaptureBuffer::Alternate,
    };
    let rows = capture_rows(vt, lines, join_wrapped);
    let next_sequence = state.journal.next_sequence();
    let terminal_size = state.terminal_size.clone();
    drop(state);

    PaneCapture {
      session_id: owner.session_id,
      view_id: owner.view_id,
      terminal_id: self.id.clone(),
      next_sequence,
      terminal_size,
      buffer,
      row_count: u16::try_from(rows.chunks.len()).expect("bounded capture"),
      truncated: rows.truncated,
      text: rows.chunks.concat(),
    }
  }
}

#[derive(Default)]
struct Rows {
  chunks: Vec<String>,
  truncated: bool,
}

fn capture_rows(vt: &avt::Vt, lines: Option<u16>, join_wrapped: bool) -> Rows {
  let limit = usize::from(lines.unwrap_or(MAX_CAPTURE_LINES));
  if lines.is_some() && vt.active_buffer_type() == BufferType::Primary {
    rows_from_bottom(vt.primary_lines().rev(), limit, join_wrapped)
  } else {
    // The alternate buffer is a self-contained screen. Never mix in the
    // hidden primary buffer, even when asked for more rows than are visible.
    let visible = (0..vt.size().1).rev().map(|index| vt.line(index));
    rows_from_bottom(visible, limit, join_wrapped)
  }
}

fn rows_from_bottom<'a>(
  source: impl Iterator<Item = &'a avt::Line>,
  limit: usize,
  join_wrapped: bool,
) -> Rows {
  let mut rows = Rows::default();
  let mut cells_left = MAX_SCAN_CELLS;
  let mut bytes_left = MAX_CAPTURE_BYTES;
  for line in source {
    if rows.chunks.len() == limit || line.len() > cells_left {
      rows.truncated = true;
      break;
    }
    cells_left -= line.len();
    if rows.chunks.is_empty() && line.chars().all(|ch| ch == ' ') {
      continue;
    }
    // Line::chars skips the second cell of a wide glyph. Keep spaces
    // across a soft wrap, including a word boundary at the last column.
    let mut chunk = String::with_capacity(line.len() + 1);
    chunk.extend(
      line
        .chars()
        .map(|ch| if ch.is_control() { '\u{fffd}' } else { ch }),
    );
    let join = join_wrapped && line.is_wrapped() && !rows.chunks.is_empty();
    if !join {
      chunk.truncate(chunk.trim_end_matches(' ').len());
      if !rows.chunks.is_empty() {
        chunk.push('\n');
      }
    }
    if chunk.len() > bytes_left {
      rows.truncated = true;
      break;
    }
    bytes_left -= chunk.len();
    rows.chunks.push(chunk);
  }
  rows.chunks.reverse();
  rows
}

#[cfg(test)]
mod tests {
  use super::*;
  use avt::Vt;

  fn text(vt: &Vt, lines: Option<u16>, join: bool) -> String {
    capture_rows(vt, lines, join).chunks.concat()
  }

  #[test]
  fn joins_only_soft_wraps_inside_the_selected_rows() {
    let mut vt = Vt::builder().size(5, 2).scrollback_limit(10).build();
    vt.feed_str("four five\r\nend");
    assert_eq!(text(&vt, None, true), "five\nend");
    assert_eq!(text(&vt, Some(3), false), "four\nfive\nend");
    assert_eq!(text(&vt, Some(3), true), "four five\nend");
    let tail = capture_rows(&vt, Some(2), true);
    assert!(tail.truncated);
    assert_eq!(tail.chunks.concat(), "five\nend");
  }

  #[test]
  fn cleared_scrollback_is_no_longer_capturable() {
    use super::super::{TerminalState, feed_terminal_output};
    let size = ctmux_proto::TerminalSize {
      columns: 8,
      rows: 2,
      ..Default::default()
    };
    let mut state = TerminalState::new(size, 1024, 1024);
    feed_terminal_output(&mut state, b"history\r\nprimary\r\nlive");
    assert_eq!(
      text(&state.terminal, Some(3), false),
      "history\nprimary\nlive"
    );
    feed_terminal_output(&mut state, b"\x1b[3J");
    assert_eq!(text(&state.terminal, Some(3), false), "primary\nlive");
  }

  #[test]
  fn alternate_screen_cannot_read_primary_scrollback_or_hidden_rows() {
    let mut vt = Vt::builder().size(32, 2).scrollback_limit(10).build();
    vt.feed_str("old secret\r\nother secret\r\nshell");
    vt.feed_str("\x1b[?1049h\x1b[H\x1b[2J\x1b[35mlive 界\x1b[0m");
    assert_eq!(text(&vt, None, false), "live 界");
    assert_eq!(text(&vt, Some(MAX_CAPTURE_LINES), true), "live 界");
    vt.feed_str("\x1b[?1049l");
    assert_eq!(text(&vt, Some(3), false), "old secret\nother secret\nshell");
  }

  #[test]
  fn reads_final_cells_without_draining_or_replaying_control_strings() {
    let mut vt = Vt::new(20, 8);
    assert_eq!(text(&vt, None, false), "");
    vt.feed_str("\x1b]0;private title\x07\r\nabc\r\x1b[2K  新\r\n\r\nok  ");
    let before = vt.dump();
    assert_eq!(text(&vt, None, false), "\n  新\n\nok");
    assert_eq!(text(&vt, Some(1), false), "ok");
    assert_eq!(vt.dump(), before);
    vt.feed_str("\x1b[2J");
    assert_eq!(text(&vt, None, false), "");
  }

  #[test]
  fn byte_limit_retains_whole_recent_rows_and_bounds_blank_scans() {
    let mut vt = Vt::new(1024, 2);
    let wide = "é".repeat(1024);
    vt.feed_str(&wide);
    vt.feed_str("\r\nlatest");
    let source = std::iter::once(vt.line(1)).chain(std::iter::repeat(vt.line(0)));
    let rows = rows_from_bottom(source, 10_000, false);
    let result = rows.chunks.concat();
    assert!(rows.truncated);
    assert!(result.ends_with("\nlatest"));
    assert_eq!(result.lines().next(), Some(wide.as_str()));
    assert!(result.len() <= MAX_CAPTURE_BYTES);
    assert!(result.len() + wide.len() >= MAX_CAPTURE_BYTES);
    let blank = Vt::new(4096, 1);
    let rows = rows_from_bottom(std::iter::repeat_n(blank.line(0), 513), 10_000, false);
    assert!(rows.truncated);
    assert_eq!(rows.chunks, Vec::<String>::new());
  }
}
