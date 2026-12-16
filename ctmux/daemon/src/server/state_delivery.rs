//! Per-transport screen delivery. The journal is the only queue. Waiting
//! never consumes bytes or advances credit, so switching back is lossless.
use ctmux_core::OutputChunk;
use ctmux_proto::{ScreenUpdates, ServerMessage};
use std::time::Duration;
use tokio::time::Instant;

const PAINT_INTERVAL: Duration = Duration::from_millis(200);

pub(super) struct StateDelivery {
  grid: Option<(u16, u16)>,
  next_paint: Instant,
}

impl StateDelivery {
  pub(super) fn new(grid: Option<(u16, u16)>) -> Self {
    Self {
      grid,
      next_paint: Instant::now(),
    }
  }

  /// A deadline means retry from the original cursor. New non-paint output,
  /// an ineligible grid, a filled window or exit bypass this deadline.
  pub(super) fn prepare(
    &mut self,
    chunk: OutputChunk,
    head: Option<(u16, u16)>,
    applied: Option<u64>,
    flush: bool,
  ) -> Result<ServerMessage, Instant> {
    let now = Instant::now();
    let updates = self
      .grid
      .filter(|grid| Some(*grid) == head)
      .and_then(|(cols, rows)| ScreenUpdates::parse(&chunk.data, cols, rows));
    if updates.is_some() && !flush && now < self.next_paint {
      return Err(self.next_paint);
    }
    self.grid = head;
    if let Some(updates) = updates {
      self.next_paint = now + PAINT_INTERVAL;
      // Only a confirmed presentation can be the base for skipping bytes.
      if applied == Some(chunk.sequence_start)
        && let Some(data) = updates.compact()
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

  const GRID: Option<(u16, u16)> = Some((149, 41));

  fn chunk(data: &[u8]) -> OutputChunk {
    OutputChunk {
      sequence_start: 0,
      data: data.to_vec(),
    }
  }

  #[test]
  fn waiting_preserves_the_deadline_and_non_paints_bypass_it() {
    let mut state = StateDelivery::new(GRID);
    let paint = b"\r\x1b[2Kprogress 001";
    assert!(matches!(
      state.prepare(chunk(paint), GRID, Some(0), false),
      Ok(ServerMessage::Output { .. })
    ));
    state.next_paint = Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
      assert_eq!(
        state
          .prepare(chunk(paint), GRID, Some(0), false)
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
        state.prepare(chunk(&data), GRID, Some(0), false).unwrap(),
        chunk(&data).into_server_message()
      );
    }
    assert_eq!(
      state.prepare(chunk(paint), GRID, Some(0), true).unwrap(),
      chunk(paint).into_server_message()
    );
  }

  #[test]
  fn unknown_or_changing_baselines_never_skip_bytes() {
    let paints = b"\rprogress 001\rprogress 002";
    for (start, end, applied) in [
      (None, GRID, Some(0)),
      (GRID, None, Some(0)),
      (GRID, Some((100, 20)), Some(0)),
      (GRID, GRID, None),
      (GRID, GRID, Some(1)),
    ] {
      let mut state = StateDelivery::new(start);
      assert_eq!(
        state.prepare(chunk(paints), end, applied, false).unwrap(),
        chunk(paints).into_server_message()
      );
    }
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
    let mut delivery = StateDelivery::new(GRID);
    let mut sequence = 0;
    for vt in [&mut original, &mut presented] {
      drop(vt.feed_str(&"line\r\n".repeat(50)));
      drop(vt.feed_str("\x1b[32m"));
    }
    // Ten fixed 200 ms windows of two rows painted at 60 Hz. Compare
    // identical batch boundaries, so smaller headers cannot explain savings.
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
        .prepare(output, GRID, Some(sequence), false)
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
