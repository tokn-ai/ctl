//! Visible terminal state for a single attachment. The cache owns scrollback.
//! Deferred writes are replayed verbatim to xterm, including their styling.

use crate::dto::ActivityRegion;
use ctmux_client::{AttachmentEvent, history};
use ctmux_proto::{TerminalCheckpoint, screen_glyph, valid_screen_delta_for_grid};

const MAX_CELLS: usize = 64 * 1024;
const MAX_ACTIVITY_COLUMNS: usize = 512;

#[derive(Default)]
pub(super) struct Projection {
  screen: Option<Box<Screen>>,
}

struct Screen {
  vt: avt::Vt,
  sequence: u64,
  pending_utf8: Vec<u8>,
  aligned: bool,
}

impl Projection {
  /// Track foreground writes too, so hiding a pane requires no extra snapshot.
  /// True means the native model can present this whole range on its own.
  pub(super) fn apply(&mut self, event: &AttachmentEvent) -> bool {
    match event {
      AttachmentEvent::Replace { checkpoint, .. } => {
        self.screen = Screen::restore(checkpoint).map(Box::new);
        false
      }
      AttachmentEvent::PtyGeometryChanged { .. } => {
        // Reflow can draw on history outside this projection.
        self.screen = None;
        false
      }
      AttachmentEvent::Advance {
        sequence_start,
        sequence_end,
        data,
        ..
      } => {
        let Some(screen) = self.screen.as_mut() else {
          return false;
        };
        let delta = matches!(
          event,
          AttachmentEvent::Advance {
            kind: ctmux_client::AdvanceKind::Repaint,
            ..
          }
        );
        if let Some(native) = screen.advance(*sequence_start, *sequence_end, data, delta) {
          return native;
        }
        // A gap or invalid delta invalidates the baseline until a checkpoint.
        self.screen = None;
        false
      }
      // Verified history belongs to the saved replacement and never moves this cursor.
      _ => false,
    }
  }

  /// Match the bounded screen regions read by `activityReader.ts`.
  pub(super) fn lines(&self, region: ActivityRegion) -> Vec<String> {
    let Some(screen) = &self.screen else {
      return Vec::new();
    };
    let vt = &screen.vt;
    let (columns, rows) = vt.size();
    let (end, count) = match region {
      ActivityRegion::Header => (rows.min(48), 48),
      ActivityRegion::Cursor => (vt.cursor().row + 1, 6),
      ActivityRegion::Footer => (rows.min(vt.cursor().row + 4), 12),
    };
    (end.saturating_sub(count)..end)
      .map(|row| {
        let cells = &vt.line(row).cells()[..columns.min(MAX_ACTIVITY_COLUMNS)];
        let mut line: String = cells
          .iter()
          .filter(|cell| cell.width() > 0)
          .map(avt::Cell::char)
          .collect();
        line.truncate(line.trim_end_matches(' ').len());
        line
      })
      .collect()
  }
}

impl Screen {
  fn restore(checkpoint: &TerminalCheckpoint) -> Option<Self> {
    let columns = usize::from(checkpoint.terminal_size.columns);
    let rows = usize::from(checkpoint.terminal_size.rows);
    if !checkpoint.is_supported()
      || !(1..=MAX_CELLS).contains(&columns.checked_mul(rows)?)
      || checkpoint.input_prefix.len() > 3
    {
      return None;
    }
    let text = std::str::from_utf8(&checkpoint.payload).ok()?;
    let mut vt = avt::Vt::builder()
      .size(columns, rows)
      .reflow_cursor_line(false)
      .scrollback_limit(0)
      .build();
    feed(&mut vt, text);
    Some(Self {
      aligned: aligned(&vt),
      vt,
      sequence: checkpoint.sequence,
      pending_utf8: checkpoint.input_prefix.clone(),
    })
  }

  fn advance(&mut self, start: u64, end: u64, data: &[u8], delta: bool) -> Option<bool> {
    if start != self.sequence {
      return None;
    }
    let ready = self.pending_utf8.is_empty() && self.vt.allows_row_overwrites();
    if delta {
      let (columns, rows) = self.vt.size();
      if !ready
        || !valid_screen_delta_for_grid(
          start,
          end,
          data,
          columns.try_into().ok()?,
          rows.try_into().ok()?,
        )
      {
        return None;
      }
    } else if end.checked_sub(start)? != data.len() as u64 {
      return None;
    }
    let native = if self.pending_utf8.is_empty()
      && let Ok(text) = std::str::from_utf8(data)
    {
      feed(&mut self.vt, text);
      ready && self.aligned && (delta || passive_output(text))
    } else {
      // Both sides of a split UTF-8 sequence must reach the same parser.
      history::feed_projection(&mut self.vt, &mut self.pending_utf8, data).ok()?;
      false
    };
    self.sequence = end;
    if !native {
      // Unknown text or a buffer switch can expose different cell widths.
      // A normal repaint needs no extra walk over the grid.
      self.aligned = aligned(&self.vt);
    }
    Some(native && self.vt.allows_row_overwrites())
  }
}

fn feed(vt: &mut avt::Vt, text: &str) {
  for chunk in history::projection_chunks(text, vt.size().0) {
    drop(vt.feed_str(chunk));
  }
}

fn aligned(vt: &avt::Vt) -> bool {
  vt.view().all(|line| line.chars().all(screen_glyph))
}

/// Allow ordinary text and scrolling, cursor positioning, erasure and SGR.
/// Queries, bells, titles, OSC notifications and mode changes need xterm now.
fn passive_output(text: &str) -> bool {
  let mut input = text.chars();
  while let Some(ch) = input.next() {
    match ch {
      '\x1b' => {
        let Some(csi) = input.as_str().strip_prefix('[') else {
          return false;
        };
        let Some(index) = csi.find(|c: char| !c.is_ascii_digit() && c != ';') else {
          return false;
        };
        let (params, rest) = csi.split_at(index);
        input = rest.chars();
        match input.next() {
          Some('H')
            if params.matches(';').count() <= 1
              && params
                .split(';')
                .all(|p| p.is_empty() || p.parse::<u16>().is_ok()) => {}
          Some('K') if matches!(params, "" | "0" | "1" | "2") => {}
          Some('m')
            if params.matches(';').count() < 32
              && params
                .split(';')
                .all(|p| p.is_empty() || p.parse::<u8>().is_ok()) => {}
          _ => return false,
        }
      }
      // Preserve transient questions in the same way as screen_paint.
      _ if matches!(ch, '\r' | '\n') || (ch != '?' && screen_glyph(ch)) => {}
      _ => return false,
    }
  }
  !text.is_empty()
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{TerminalHistorySnapshot, TerminalSize};

  fn checkpoint(columns: u16, rows: u16, text: &str) -> AttachmentEvent {
    AttachmentEvent::Replace {
      checkpoint: TerminalCheckpoint {
        format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 10,
        terminal_size: TerminalSize {
          columns,
          rows,
          ..TerminalSize::default()
        },
        payload: text.as_bytes().to_vec(),
        input_prefix: Vec::new(),
      },
      history: TerminalHistorySnapshot {
        format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
        format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
        sequence: 10,
        generation: 0,
        revision: 0,
        retained_bytes: 0,
        truncated: false,
        lines: Vec::new(),
      },
      history_manifest: None,
      history_gap: false,
    }
  }

  fn write(projection: &mut Projection, data: impl AsRef<[u8]>) -> bool {
    let sequence_start = projection.screen.as_ref().unwrap().sequence;
    let data = data.as_ref().to_vec();
    projection.apply(&AttachmentEvent::Advance {
      kind: ctmux_client::AdvanceKind::Raw,
      sequence_start,
      sequence_end: sequence_start + data.len() as u64,
      data,
    })
  }

  #[test]
  fn follows_styled_deltas_at_raw_offsets_without_retaining_scrollback() {
    let mut projection = Projection::default();
    assert!(!projection.apply(&checkpoint(80, 3, "old\r\nCPU 23%\r\nworking")));
    assert!(projection.apply(&AttachmentEvent::Advance {
      kind: ctmux_client::AdvanceKind::Repaint,
      sequence_start: 10,
      sequence_end: 500,
      data: b"\x1b[2;6H\x1b[0;32m4\x1b[0m\x1b[3;1H".to_vec(),
    }));
    assert!(projection.apply(&AttachmentEvent::Advance {
      kind: ctmux_client::AdvanceKind::Raw,
      sequence_start: 500,
      sequence_end: 502,
      data: b"\r\n".to_vec(),
    }));
    assert!(write(
      &mut projection,
      "\x1b[36m⠋\x1b[0m Working (1s • esc to interrupt)"
    ));
    assert_eq!(
      projection.lines(ActivityRegion::Header),
      ["CPU 24%", "working", "⠋ Working (1s • esc to interrupt)"]
    );
    assert!(write(
      &mut projection,
      "\r\x1b[2K\x1b[38;2;1;2;3m✓ Done\x1b[m"
    ));
    assert_eq!(projection.lines(ActivityRegion::Footer)[2], "✓ Done");
    assert!(write(&mut projection, "log\r\n".repeat(500)));
    assert_eq!(projection.screen.as_ref().unwrap().vt.lines().count(), 3);
  }

  #[test]
  fn bounded_activity_regions_follow_the_live_cursor() {
    let mut projection = Projection::default();
    let mut text = (1..=60)
      .map(|n| format!("L{n}"))
      .collect::<Vec<_>>()
      .join("\r\n");
    text.push_str("\x1b[18;1H");
    assert!(!projection.apply(&checkpoint(600, 60, &text)));
    let header = projection.lines(ActivityRegion::Header);
    assert_eq!(header.len(), 48);
    assert_eq!(header[0], "L1");
    assert_eq!(header[47], "L48");
    assert_eq!(
      projection.lines(ActivityRegion::Cursor),
      ["L13", "L14", "L15", "L16", "L17", "L18"]
    );
    let footer = projection.lines(ActivityRegion::Footer);
    assert_eq!(footer.len(), 12);
    assert_eq!(footer[0], "L10");
    assert_eq!(footer[11], "L21");
    assert!(write(&mut projection, "x".repeat(550)));
    assert_eq!(projection.lines(ActivityRegion::Cursor)[5].len(), 512);
  }

  #[test]
  fn split_controls_queries_and_side_effects_stay_with_the_renderer() {
    let mut projection = Projection::default();
    projection.apply(&checkpoint(80, 2, ""));
    for data in [
      "\x1b]0;title",
      "still in title",
      "\x1b",
      "\\",
      "\x1b[",
      "6n",
      "\x07",
      "\x1b]7501;status\x07",
      "\x1b[?6h",
      "origin",
      "\x1b[?6l",
      "\x1b[4h",
      "insert",
      "\x1b[4l",
      "\rApprove?",
      "\x1b[?1049h\x1b[H",
    ] {
      assert!(!write(&mut projection, data), "{data:?}");
    }
    assert!(write(&mut projection, "\x1b[1;1H\x1b[2KCPU 24%"));
    assert_eq!(projection.lines(ActivityRegion::Header)[0], "CPU 24%");
    assert!(!write(&mut projection, "\x1b[?1049l"));
    assert!(write(&mut projection, "\r\x1b[2Kshell"));
    assert_eq!(projection.lines(ActivityRegion::Header)[0], "shell");
  }

  #[test]
  fn split_utf8_and_ambiguous_widths_require_streaming_until_aligned() {
    let mut projection = Projection::default();
    let mut seed = checkpoint(80, 2, "");
    if let AttachmentEvent::Replace { checkpoint, .. } = &mut seed {
      checkpoint.input_prefix = vec![0xe2];
    }
    projection.apply(&seed);
    assert!(!write(&mut projection, [0xa0, 0x8b]));
    assert!(!write(&mut projection, [0xe2, 0xa0]));
    assert!(!write(&mut projection, [0x99]));
    assert!(write(&mut projection, "!"));
    assert_eq!(projection.lines(ActivityRegion::Header)[0], "⠋⠙!");
    for data in ["界", "e\u{301}"] {
      assert!(!write(&mut projection, data));
      assert!(!write(&mut projection, "more"));
      assert!(!write(&mut projection, "\r\x1b[2K"));
      assert!(write(&mut projection, "again"));
    }
  }

  #[test]
  fn late_history_does_not_rewind_live_output() {
    let mut projection = Projection::default();
    let baseline = checkpoint(80, 2, "past");
    projection.apply(&baseline);
    assert!(write(&mut projection, "\rnow "));
    assert!(!projection.apply(&AttachmentEvent::HistoryReady {
      snapshot_id: "late".into(),
      rows: [].into(),
    }));
    assert!(projection.apply(&AttachmentEvent::Advance {
      kind: ctmux_client::AdvanceKind::Raw,
      sequence_start: 15,
      sequence_end: 20,
      data: b"ready".to_vec(),
    }));
    assert_eq!(projection.lines(ActivityRegion::Header)[0], "now ready");
  }

  #[test]
  fn only_a_checkpoint_recovers_a_missing_or_invalid_grid() {
    let mut projection = Projection::default();
    let delta = AttachmentEvent::Advance {
      kind: ctmux_client::AdvanceKind::Repaint,
      sequence_start: 10,
      sequence_end: 100,
      data: b"\x1b[1;1Htest".to_vec(),
    };
    for event in [
      checkpoint(0, 1, ""),
      checkpoint(u16::MAX, u16::MAX, ""),
      AttachmentEvent::Advance {
        kind: ctmux_client::AdvanceKind::Raw,
        sequence_start: 11,
        sequence_end: 12,
        data: vec![b'x'],
      },
      AttachmentEvent::Advance {
        kind: ctmux_client::AdvanceKind::Raw,
        sequence_start: 10,
        sequence_end: 12,
        data: vec![b'x'],
      },
      AttachmentEvent::Advance {
        kind: ctmux_client::AdvanceKind::Repaint,
        sequence_start: 10,
        sequence_end: 50,
        data: b"\x1b[3;1Hx".to_vec(),
      },
      AttachmentEvent::PtyGeometryChanged {
        observed_sequence: 10,
        terminal_size: TerminalSize::default(),
      },
    ] {
      assert!(!projection.apply(&delta));
      assert!(!projection.apply(&checkpoint(80, 2, "base")));
      assert!(!projection.apply(&event));
      assert!(projection.screen.is_none());
    }
    projection.apply(&checkpoint(80, 2, ""));
    assert!(projection.apply(&delta));
  }
}
