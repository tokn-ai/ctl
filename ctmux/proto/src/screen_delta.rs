//! Screen deltas carry a bounded subset of VT. The original bytes remain
//! in the journal. The sender verifies the AVT baseline and the receiver
//! checks the replacement again against its actual grid.
use crate::{ProtocolVersion, supports_avt_deltas, supports_state_delivery};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
  #[default]
  Stream,
  State,
}

const MAX_RANGE: u64 = 64 * 1024;

/// A patch starts at an exact raw boundary. Its own length never advances
/// the raw cursor. The sender additionally checks the actual PTY geometry.
#[must_use]
pub fn valid_screen_delta(start: u64, end: u64, data: &[u8]) -> bool {
  valid_screen_delta_for_grid(start, end, data, u16::MAX, u16::MAX)
}

#[must_use]
pub fn valid_screen_delta_for_grid(
  start: u64,
  end: u64,
  data: &[u8],
  columns: u16,
  rows: u16,
) -> bool {
  rows > 0
    && valid_range(start, end, data)
    && (parse_paint(data, columns, rows, PaintSource::Delta).is_some()
      || legacy_delta(data, columns, rows).is_some())
}

pub(super) fn valid_for_version(
  start: u64,
  end: u64,
  data: &[u8],
  version: ProtocolVersion,
) -> bool {
  if supports_avt_deltas(version) {
    valid_screen_delta(start, end, data)
  } else {
    supports_state_delivery(version)
      && valid_range(start, end, data)
      && legacy_delta(data, u16::MAX, u16::MAX).is_some()
  }
}

fn valid_range(start: u64, end: u64, data: &[u8]) -> bool {
  end
    .checked_sub(start)
    .is_some_and(|len| len <= MAX_RANGE && len > data.len() as u64)
}

/// A following REP can repeat the last glyph only if a control did not
/// intervene. Even an unchanged final glyph can therefore matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintEnd {
  Glyph,
  Control,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaintSource {
  Journal,
  Delta,
}

/// Recognize complete screen writes in the raw journal. The caller must
/// also verify parser state, modes, initial intensity and wrap boundaries.
/// Preserve question marks even when followed immediately by another redraw.
#[must_use]
pub fn screen_paint(data: &[u8], columns: u16, rows: u16) -> Option<PaintEnd> {
  if data.len() as u64 > MAX_RANGE || data.contains(&b'?') {
    return None;
  }
  parse_paint(data, columns, rows, PaintSource::Journal)
}

/// Glyphs with a known single-cell representation in both AVT and xterm.
#[must_use]
pub fn screen_glyph(ch: char) -> bool {
  matches!(ch, ' '..='~' | '·' | '•' | '›' | '✓' | '\u{2800}'..='\u{28ff}')
}

fn parse_paint(data: &[u8], columns: u16, rows: u16, source: PaintSource) -> Option<PaintEnd> {
  if data.is_empty() || columns == 0 || rows == 0 {
    return None;
  }
  let mut input = std::str::from_utf8(data).ok()?.chars();
  // Zero means no explicit starting position has been established.
  let mut column = 0;
  let mut intensity = 0;
  let mut end = PaintEnd::Control;
  while let Some(ch) = input.next() {
    end = PaintEnd::Control;
    match ch {
      '\r' if source == PaintSource::Journal => column = 1,
      '\x1b' => {
        let csi = input.as_str().strip_prefix('[')?;
        let terminator = csi.find(|c: char| !c.is_ascii_digit() && c != ';')?;
        let (params, rest) = csi.split_at(terminator);
        input = rest.chars();
        match input.next()? {
          'H' => {
            let (row, col) = params.split_once(';')?;
            if row.len() > 5 || col.len() > 5 || !(1..=rows).contains(&row.parse::<u16>().ok()?) {
              return None;
            }
            column = col.parse().ok()?;
            if !(1..=columns).contains(&column) {
              return None;
            }
          }
          'K' if source == PaintSource::Journal && column == 1 && params == "2" => {}
          'm' if column != 0 => validate_sgr(params, &mut intensity)?,
          _ => return None,
        }
      }
      // Restrict writes to glyphs that occupy one cell in both renderers.
      // Leave the right margin untouched to avoid a pending wrap.
      ch if column > 0 && column < columns && screen_glyph(ch) => {
        column += 1;
        end = PaintEnd::Glyph;
      }
      _ => return None,
    }
  }
  Some(end)
}

fn validate_sgr(params: &str, intensity: &mut u8) -> Option<()> {
  if params.is_empty() {
    *intensity = 0;
    return Some(());
  }
  // AVT accepts up to 32 CSI parameters. Unknown attributes or a truncated
  // color must never be interpreted as a different style by the receiver.
  if params.matches(';').count() >= 32 {
    return None;
  }
  let mut fields = params.split(';').map(|field| {
    if field.len() > 3 {
      return None;
    }
    field.parse::<u8>().ok()
  });
  while let Some(field) = fields.next() {
    match field? {
      0 | 22 => *intensity = 0,
      // xterm keeps independent bold and faint flags. AVT only keeps one.
      value @ (1 | 2) => {
        if *intensity != 0 && *intensity != value {
          return None;
        }
        *intensity = value;
      }
      3..=5 | 7 | 9 | 23..=25 | 27 | 29 | 30..=37 | 39..=47 | 49 | 90..=97 | 100..=107 => {}
      38 | 48 => {
        let channels = match fields.next()?? {
          5 => 1,
          2 => 3,
          _ => return None,
        };
        for _ in 0..channels {
          fields.next()??;
        }
      }
      _ => return None,
    }
  }
  Some(())
}

// Contract 1.4.27 accepts only independent ASCII row overwrites. Retain its
// exact wire checks for peers that negotiate that version.
fn legacy_delta(data: &[u8], columns: u16, rows: u16) -> Option<()> {
  let relative = *data.first()? == b'\r';
  let mut input = data;
  let mut last = BTreeMap::new();
  while !input.is_empty() {
    let (row, column) = if relative {
      input = input.strip_prefix(b"\r")?;
      (0, 1)
    } else {
      input = input.strip_prefix(b"\x1b[")?;
      let row = position(&mut input, b';')?;
      let column = position(&mut input, b'H')?;
      if row > rows {
        return None;
      }
      (row, column)
    };
    let erase = column == 1 && input.starts_with(b"\x1b[2K");
    if erase {
      input = &input[4..];
    }
    let width = input
      .iter()
      .take_while(|&&c| (b' '..=b'~').contains(&c))
      .count();
    if width == 0 || usize::from(column) + width > usize::from(columns) {
      return None;
    }
    let text = &input[..width];
    input = &input[width..];
    if let Some((old_column, old_erase, previous)) = last.insert(row, (column, erase, text))
      && (old_column != column
        || old_erase != erase
        || (!erase && previous.len() != width)
        || !same_label(previous, text))
    {
      return None;
    }
  }
  Some(())
}

fn same_label(left: &[u8], right: &[u8]) -> bool {
  fn tokens(text: &[u8]) -> impl Iterator<Item = u8> + '_ {
    text
      .chunk_by(|a, b| a.is_ascii_digit() && b.is_ascii_digit())
      .map(|run| {
        if run[0].is_ascii_digit() {
          b'0'
        } else {
          run[0]
        }
      })
  }
  tokens(left).eq(tokens(right))
}

fn position(input: &mut &[u8], terminator: u8) -> Option<u16> {
  let mut value = 0_u16;
  for index in 0..=5 {
    let byte = *input.get(index)?;
    if byte == terminator && value > 0 {
      *input = &input[index + 1..];
      return Some(value);
    }
    if !byte.is_ascii_digit() {
      return None;
    }
    value = value.checked_mul(10)?.checked_add(u16::from(byte - b'0'))?;
  }
  None
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{CONTRACT_V1_4_27, CONTRACT_V1_4_28};

  #[test]
  fn styled_updates_preserve_the_last_operation_and_respect_cell_width() {
    let redraw = concat!(
      "\x1b[2;1H\x1b[2K\x1b[2m109 files · 100 tokens\x1b[0m",
      "\x1b[20;1H\x1b[2K\x1b[36m⠋\x1b[0m Working (2s • esc to interrupt)",
      "\x1b[22;1H\x1b[2K› Queue a follow-up",
      "\x1b[20;1H\x1b[2K\x1b[36m⠼\x1b[0m Working (3s • esc to interrupt)",
      "\x1b[22;3H",
    );
    assert_eq!(
      screen_paint(redraw.as_bytes(), 80, 24),
      Some(PaintEnd::Control)
    );
    assert_eq!(
      screen_paint(b"\r\x1b[2K99\r\x1b[2K100", 4, 2),
      Some(PaintEnd::Glyph)
    );
    assert_eq!(
      screen_paint(b"\x1b[1;1Ha\x1b[0m", 2, 1),
      Some(PaintEnd::Control)
    );
    assert_eq!(
      screen_paint("\x1b[1;1H⠼".as_bytes(), 2, 1),
      Some(PaintEnd::Glyph)
    );
    assert_eq!(screen_paint("\x1b[1;1H⠼ ".as_bytes(), 2, 1), None);
    for delta in [
      "\x1b[2;10H",
      "\x1b[1;1H\x1b[38;2;0;127;255;48;5;15;1m✓\x1b[0m\x1b[2;10H",
      "\x1b[2;1H\x1b[1;3;4;5;7;9mabc\x1b[22;23;24;25;27;29m\x1b[m",
      "\x1b[2;1H\x1b[1mabc\x1b[22;2mdef\x1b[m\x1b[1m",
      "\x1b[2;2H\x1b[97;100mCPU\x1b[39;49m\x1b[2;6H⠋",
    ] {
      assert!(
        valid_screen_delta_for_grid(5, 105, delta.as_bytes(), 10, 2),
        "{delta:?}"
      );
    }
  }

  #[test]
  fn sgr_cannot_truncate_color_channels_at_the_parameter_limit() {
    for (count, expected) in [(29, true), (30, false)] {
      let paint = format!("\x1b[1;1H\x1b[{}38;5;200mtext", "0;".repeat(count));
      assert_eq!(screen_paint(paint.as_bytes(), 10, 1).is_some(), expected);
      assert_eq!(valid_screen_delta(0, 100, paint.as_bytes()), expected);
    }
  }

  #[test]
  fn unsupported_controls_styles_and_widths_require_streaming() {
    for data in [
      "",
      "123",
      "\x1b[31mred",
      "\x1b[1;1H1234567890",
      "\x1b[1;1H1\n",
      "\x1b[1;1H1\t",
      "\x1b[1;1H1\x07",
      "\x1b[1;1H1\x1b]0;title\x07",
      "\x1b[1;1H\x1b[?1049h",
      "\x1b[1;1H\x1b[1A",
      "\x1b[1;2H\x1b[2K",
      "\x1b[1;1H界",
      "\x1b[1;1Ha\u{301}",
      "\x1b[1;1H⠼\u{fe0f}",
      "\x1b[1;1H\x1b[8m",
      "\x1b[1;1H\x1b[1;2m",
      "\x1b[1;1H\x1b[2mabc\x1b[2;1H\x1b[1mdef",
      "\x1b[1;1H\x1b[21m",
      "\x1b[1;1H\x1b[4:2m",
      "\x1b[1;1H\x1b[38;5;256m",
      "\x1b[1;1H\x1b[48;2;1;2m",
      "\x1b[1;1H\x1b[38;5;m",
      "\x1b[1;1H\x1b[38;3;20m",
      "\x1b[3;1H1",
      "\x1b[2;10H2",
      "\x1b[0;1H1",
      "\x1b[65536;1H1",
      "\x1b[1;1H123\x1b[",
    ] {
      assert_eq!(screen_paint(data.as_bytes(), 10, 2), None, "{data:?}");
      assert!(
        !valid_screen_delta_for_grid(0, 1024, data.as_bytes(), 10, 2),
        "{data:?}"
      );
    }
    assert_eq!(
      screen_paint(b"\r\x1b[2KApprove?\r\x1b[2KWorking", 10, 2),
      None
    );
    assert_eq!(screen_paint(b"\r\xe2\x85", 10, 2), None);
    assert!(!valid_screen_delta(0, 64, b"\x1b[1;1H\xff"));
    assert!(!valid_screen_delta(0, 64, b"\r\x1b[31mred"));
    assert!(!valid_screen_delta(0, 64, b"\x1b[1;1H\x1b[2K\x1b[31mred"));
  }

  #[test]
  fn legacy_deltas_keep_the_original_grid_and_label_rules() {
    for data in [
      b"\r\x1b[2Kprogress 100\r\x1b[2Kprogress 5".as_slice(),
      b"\x1b[2;1Hprogress 01\x1b[1;1Hcpu 58%\x1b[2;1Hprogress 02",
    ] {
      for version in [CONTRACT_V1_4_27, CONTRACT_V1_4_28] {
        assert!(valid_for_version(0, MAX_RANGE, data, version));
      }
    }
    for data in [
      "\r",
      "\r123\r1",
      "\r\x1b[2K123\r123",
      "\r1\x1b[1;1H2",
      "\x1b[1;2H1\x1b[1;3H2",
      "\r\x1b[2KApprove?\r\x1b[2KWorking",
      "\rWorking\rDone!!!",
      "\r\x1b[2Kcode 1234\r\x1b[2Kcode ",
      "\rstep 1 ok\rstep  ok1",
      "\x1b[1;1H\x1b[31mred",
      "\x1b[1;1H⠼",
    ] {
      assert!(
        !valid_for_version(0, MAX_RANGE, data.as_bytes(), CONTRACT_V1_4_27),
        "{data:?}"
      );
    }
    for data in [b"\r1".as_slice(), b"\x1b[1;1H\x1b[0m"] {
      assert!(!valid_screen_delta(0, MAX_RANGE + 1, data));
      assert!(!valid_screen_delta(1, 0, data));
      assert!(!valid_screen_delta(0, data.len() as u64, data));
    }
  }
}
