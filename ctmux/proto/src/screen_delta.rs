//! Compact only independent row overwrites. The journal remains byte-exact.
//! Unknown controls, incomplete input and anything capable of scrolling use
//! ordinary Output. No attempt is made to interpret arbitrary VT programs here.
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
  end.checked_sub(start).is_some_and(|len| {
    len <= MAX_RANGE
      && len > data.len() as u64
      && ScreenUpdates::parse(data, columns, rows).is_some()
  })
}

/// The last independent overwrite at each addressed row, in execution order.
/// A carriage return addresses the current row and cannot mix with absolute rows.
pub struct ScreenUpdates<'a> {
  source: &'a [u8],
  last: BTreeMap<u16, Paint<'a>>,
}

struct Paint<'a> {
  offset: usize,
  column: u16,
  erase: bool,
  text: &'a [u8],
  bytes: &'a [u8],
}

impl<'a> ScreenUpdates<'a> {
  /// Require an aligned parser, ordinary overwrite mode and ASCII character
  /// set at the starting sequence. The caller owns those emulator checks.
  #[must_use]
  pub fn parse(data: &'a [u8], columns: u16, rows: u16) -> Option<Self> {
    if data.is_empty() || data.len() as u64 > MAX_RANGE {
      return None;
    }
    let relative = data[0] == b'\r';
    let mut input = data;
    let mut last = BTreeMap::<u16, Paint>::new();
    while !input.is_empty() {
      let before = input;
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
      // Leave the right margin untouched. A delayed wrap must never become
      // a line feed or alter the saved scrollback.
      if width == 0 || usize::from(column) + width > usize::from(columns) {
        return None;
      }
      let text = &input[..width];
      input = &input[width..];
      let paint = Paint {
        offset: data.len() - before.len(),
        column,
        erase,
        text,
        bytes: &before[..before.len() - input.len()],
      };
      if let Some(previous) = last.insert(row, paint) {
        // Keep changing messages (including transient prompts) visible to
        // activity detectors. Only numeric counters may vary between paints.
        if previous.column != column
          || previous.erase != erase
          || (!erase && previous.text.len() != width)
          || !same_label(previous.text, text)
        {
          return None;
        }
      }
    }
    Some(Self { source: data, last })
  }

  /// Only send a delta when it saves bytes including the second sequence.
  #[must_use]
  pub fn compact(self) -> Option<Vec<u8>> {
    let size = self
      .last
      .values()
      .map(|paint| paint.bytes.len())
      .sum::<usize>();
    if size + 8 >= self.source.len() {
      return None;
    }
    let mut paints: Vec<_> = self.last.into_values().collect();
    // Preserve final cursor position and last printed character (REP).
    paints.sort_unstable_by_key(|paint| paint.offset);
    let mut delta = Vec::with_capacity(size);
    for paint in paints {
      delta.extend_from_slice(paint.bytes);
    }
    Some(delta)
  }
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

  #[test]
  fn only_independent_progress_paints_are_compacted() {
    let data = b"\x1b[2;1Hprogress 01\x1b[1;1Hcpu 58%\x1b[2;1Hprogress 02";
    assert_eq!(
      ScreenUpdates::parse(data, 20, 2)
        .unwrap()
        .compact()
        .unwrap(),
      b"\x1b[1;1Hcpu 58%\x1b[2;1Hprogress 02"
    );
    let data = b"\r\x1b[2Kprogress 100\r\x1b[2Kprogress 5";
    assert_eq!(
      ScreenUpdates::parse(data, 20, 2)
        .unwrap()
        .compact()
        .unwrap(),
      b"\r\x1b[2Kprogress 5"
    );
    assert!(
      ScreenUpdates::parse(b"\r1\r2", 20, 2)
        .unwrap()
        .compact()
        .is_none()
    );
  }

  #[test]
  fn ambiguous_paints_prompts_and_side_effects_require_streaming() {
    for data in [
      "",
      "123",
      "\r",
      "\r1234567890",
      "\r123\r1",
      "\r\x1b[2K123\r123",
      "\r1\n",
      "\r1\t",
      "\r1\x07",
      "\r1\x1b]0;title\x07",
      "\r\x1b[31mred",
      "\r界",
      "\r1\x1b[1;1H2",
      "\x1b[3;1H1",
      "\x1b[2;10H2",
      "\x1b[0;1H1",
      "\x1b[65536;1H1",
      "\x1b[1;2H1\x1b[1;3H2",
      "\r123\x1b[",
      "\r\x1b[2KApprove?\r\x1b[2KWorking",
      "\rWorking\rDone!!!",
      "\r\x1b[2Kcode 1234\r\x1b[2Kcode ",
      "\rstep 1 ok\rstep  ok1",
    ] {
      assert!(
        ScreenUpdates::parse(data.as_bytes(), 10, 2).is_none(),
        "{data:?}"
      );
    }
    assert!(!valid_screen_delta(0, MAX_RANGE + 1, b"\r1"));
    assert!(!valid_screen_delta(1, 0, b"\r1"));
    assert!(!valid_screen_delta(0, 2, b"\r1"));
  }
}
