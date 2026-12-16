//! Per-transport screen delivery. The journal is the only queue. Waiting
//! never consumes bytes or advances credit, so switching back is lossless.
use crate::session::Screen;
use ctmux_core::OutputChunk;
use ctmux_proto::{ServerMessage, screen_paint, valid_screen_delta_for_grid};
use std::time::Duration;
use tokio::time::Instant;

const PAINT_INTERVAL: Duration = Duration::from_millis(200);

pub(super) struct StateDelivery {
  baseline: Option<Screen>,
  next_paint: Instant,
}

impl StateDelivery {
  pub(super) fn new(baseline: Option<Screen>) -> Self {
    Self {
      baseline,
      next_paint: Instant::now(),
    }
  }

  /// A deadline means retry from the original cursor. New non-paint output,
  /// an ineligible grid, a filled window or exit bypass this deadline.
  pub(super) fn prepare(
    &mut self,
    chunk: OutputChunk,
    capture: impl FnOnce() -> Option<Screen>,
    applied: Option<u64>,
    flush: bool,
  ) -> Result<ServerMessage, Instant> {
    let now = Instant::now();
    let grid = self
      .baseline
      .as_ref()
      .map_or((u16::MAX, u16::MAX), |s| (s.columns, s.rows));
    let paint = screen_paint(&chunk.data, grid.0, grid.1);
    if paint.is_some() && self.baseline.is_some() && !flush && now < self.next_paint {
      return Err(self.next_paint);
    }
    // Capture only at the deadline. After a barrier, stream the next
    // complete paint to establish a fresh baseline in both renderers.
    let previous = self.baseline.take();
    if paint.is_some() {
      self.baseline = capture();
      self.next_paint = now + PAINT_INTERVAL;
    }
    if let (Some(end), Some(before), Some(after)) = (paint, previous, self.baseline.as_ref()) {
      // Only skip bytes on a confirmed presentation. Charge for the extra
      // end sequence when deciding whether the delta is worth sending.
      if applied == Some(chunk.sequence_start)
        && let Some(data) = before.delta(after, end, chunk.data.len().saturating_sub(8))
        && valid_screen_delta_for_grid(
          chunk.sequence_start,
          chunk.sequence_end(),
          &data,
          after.columns,
          after.rows,
        )
      {
        return Ok(ServerMessage::ScreenDelta {
          sequence_start: chunk.sequence_start,
          sequence_end: chunk.sequence_end(),
          data,
        });
      }
    }
    Ok(chunk.into_server_message())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{PROTOCOL_VERSION, write_sized_server_frame};

  fn screen(text: &str) -> Option<Screen> {
    let mut vt = avt::Vt::new(149, 41);
    drop(vt.feed_str(text));
    Screen::capture(&vt)
  }

  fn chunk(data: &[u8]) -> OutputChunk {
    OutputChunk {
      sequence_start: 0,
      data: data.to_vec(),
    }
  }

  #[test]
  fn waiting_preserves_the_deadline_and_non_paints_bypass_it() {
    let mut state = StateDelivery::new(screen(""));
    let paint = b"\r\x1b[2Kprogress 001";
    assert!(matches!(
      state.prepare(chunk(paint), || screen("progress 001"), Some(0), false),
      Ok(ServerMessage::Output { .. })
    ));
    state.next_paint = Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
      assert_eq!(
        state
          .prepare(
            chunk(paint),
            || panic!("captured before deadline"),
            Some(0),
            false
          )
          .unwrap_err(),
        state.next_paint
      );
    }
    for tail in [
      b"\n".as_slice(),
      b"\x07",
      b"\r\x1b[2KApprove?",
      b"\x1b]0;title\x07",
    ] {
      let data = [paint.as_slice(), tail].concat();
      assert_eq!(
        state
          .prepare(
            chunk(&data),
            || panic!("captured a barrier"),
            Some(0),
            false
          )
          .unwrap(),
        chunk(&data).into_server_message()
      );
      assert!(state.baseline.is_none());
      state.baseline = screen("");
    }
    assert_eq!(
      state
        .prepare(chunk(paint), || screen("progress 001"), Some(0), true)
        .unwrap(),
      chunk(paint).into_server_message()
    );
  }

  #[test]
  fn unknown_or_changing_baselines_never_skip_bytes() {
    let paints = b"\rprogress 001\rprogress 002";
    for (start, end, applied) in [
      (None, screen("progress 002"), Some(0)),
      (screen(""), None, Some(0)),
      (screen(""), Screen::capture(&avt::Vt::new(100, 20)), Some(0)),
      (screen(""), screen("progress 002"), None),
      (screen(""), screen("progress 002"), Some(1)),
    ] {
      let mut state = StateDelivery::new(start);
      assert_eq!(
        state
          .prepare(chunk(paints), || end, applied, false)
          .unwrap(),
        chunk(paints).into_server_message()
      );
    }
  }

  #[test]
  fn styled_deltas_restore_the_cursor_pen_and_next_print_on_both_buffers() {
    let initial = "\x1b[2;1H\x1b[2K\x1b[36m⠋\x1b[0m Working (10s • esc to interrupt)\x1b[22;3H";
    let redraw = "\x1b[2;1H\x1b[2K\x1b[36m⠙\x1b[0m Working (11s • esc to interrupt)\x1b[22;3H";
    for buffer in ["", "\x1b[?1049h"] {
      for suffix in [
        "\x1b[3;1H\x1b[38;5;101;48;2;4;9;7mCPU 52%\x1b[0m",
        "\x1b[2;1H\x1b[31m⠙",
        "\x1b[2;1H\x1b[4;2m⠙\x1b[0m\x1b[22;3H\x1b[35m",
        "\x1b[2;4HWorking",
      ] {
        let mut reference = avt::Vt::new(80, 24);
        let mut viewer = avt::Vt::new(80, 24);
        for vt in [&mut reference, &mut viewer] {
          drop(vt.feed_str(&"history\r\n".repeat(30)));
          drop(vt.feed_str(buffer));
          drop(vt.feed_str(initial));
        }
        let mut delivery = StateDelivery::new(Screen::capture(&reference));
        let source = format!("{redraw}{initial}{redraw}{suffix}");
        drop(reference.feed_str(&source));
        let message = delivery
          .prepare(
            chunk(source.as_bytes()),
            || Screen::capture(&reference),
            Some(0),
            false,
          )
          .unwrap();
        let ServerMessage::ScreenDelta { data, .. } = message else {
          panic!("no patch for {suffix:?}");
        };
        let delta = std::str::from_utf8(&data).unwrap();
        assert!(!delta.contains("interrupt"));
        drop(viewer.feed_str(delta));
        assert_eq!(viewer.dump(), reference.dump(), "{delta:?}");
        for vt in [&mut viewer, &mut reference] {
          drop(vt.feed_str("\x1b[2bnext\x1b[?1049l\r\nhistory"));
        }
        assert_eq!(viewer.dump(), reference.dump());
        assert_eq!(viewer.text(), reference.text());
      }
    }
  }

  #[test]
  fn cannot_compact_wrap_changes_wide_boundaries_or_erased_line_endings() {
    for (before, repaint) in [
      ("12345678901234567890A", "\x1b[2;1H\x1b[2KA"),
      ("界", "\x1b[1;1Hab"),
      ("e\u{301}x", "\r\x1b[2KeXx\x1b[0m"),
      ("e\u{301}x", "\x1b[1;1He\x1b[0m"),
      ("progress 12345", "\r\x1b[2Kprogress 1"),
    ] {
      let mut vt = avt::Vt::new(20, 3);
      drop(vt.feed_str(before));
      let mut delivery = StateDelivery::new(Screen::capture(&vt));
      let raw = repaint.repeat(12);
      drop(vt.feed_str(&raw));
      let output = chunk(raw.as_bytes());
      let message = delivery
        .prepare(output.clone(), || Screen::capture(&vt), Some(0), false)
        .unwrap();
      assert_eq!(message, output.into_server_message());
    }
    assert!(Screen::capture(&avt::Vt::new(512, 129)).is_none());
  }

  #[test]
  fn incomplete_sequences_or_nonstandard_modes_disable_overwrites() {
    for prefix in ["\x1b[", "\x1b]0;title", "\x1b[4h", "\x1b[?6h", "\x1b(0"] {
      let mut terminal = avt::Vt::new(80, 24);
      assert!(terminal.allows_row_overwrites());
      drop(terminal.feed_str(prefix));
      assert!(!terminal.allows_row_overwrites(), "{prefix:?}");
    }
  }

  #[tokio::test]
  async fn repeated_paint_wire_cost_and_terminal_equivalence() {
    let mut stream = Vec::new();
    let mut state = Vec::new();
    let mut original = avt::Vt::new(149, 41);
    let mut presented = avt::Vt::new(149, 41);
    let mut sequence = 0;
    for vt in [&mut original, &mut presented] {
      drop(vt.feed_str(&"line\r\n".repeat(50)));
      drop(vt.feed_str("\x1b[32m"));
    }
    // Ten fixed 200 ms windows of two rows painted at 60 Hz. Compare
    // identical batch boundaries, so smaller headers cannot explain savings.
    let mut delivery = StateDelivery::new(Screen::capture(&original));
    for burst in 0..10 {
      let mut raw = String::new();
      for i in (burst * 12)..(burst * 12 + 12) {
        use std::fmt::Write;
        write!(raw, "\x1b[2;2HCPU {i:03}%\x1b[40;2HWorking {i:03}").unwrap();
      }
      drop(original.feed_str(&raw));
      let output = OutputChunk {
        sequence_start: sequence,
        data: raw.into_bytes(),
      };
      let end = output.sequence_end();
      let full = output.clone().into_server_message();
      write_sized_server_frame(&mut stream, &full, PROTOCOL_VERSION)
        .await
        .unwrap();
      delivery.next_paint = Instant::now();
      let delta = delivery
        .prepare(output, || Screen::capture(&original), Some(sequence), false)
        .unwrap();
      write_sized_server_frame(&mut state, &delta, PROTOCOL_VERSION)
        .await
        .unwrap();
      let ServerMessage::ScreenDelta {
        sequence_start,
        sequence_end,
        data,
      } = delta
      else {
        panic!("expected compact paint")
      };
      assert_eq!((sequence_start, sequence_end), (sequence, end));
      drop(presented.feed_str(std::str::from_utf8(&data).unwrap()));
      assert_eq!(presented.dump(), original.dump());
      sequence = end;
    }
    for vt in [&mut original, &mut presented] {
      drop(vt.feed_str("\x1b[2b\r\nnext\r\nlast"));
    }
    assert_eq!(presented.dump(), original.dump());
    assert_eq!(presented.text(), original.text());
    eprintln!(
      "120 redraws, 10 frames per mode, {} stream bytes, {} state bytes",
      stream.len(),
      state.len()
    );
    assert!(state.len() * 6 < stream.len());
  }
}
