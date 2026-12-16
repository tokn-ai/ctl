//! Only the visible cells at a journal boundary. Never clone history or run
//! another terminal parser for an attachment.
use avt::terminal::{BufferType, Cursor};
use avt::{Cell, Line, Pen, Vt};
use ctmux_proto::PaintEnd;
use std::cell::LazyCell;
use std::fmt::Write;

// Bound the extra memory per opted-in viewer even on unusually large PTYs.
const MAX_CELLS: usize = 64 * 1024;

pub(crate) struct Screen {
  pub(crate) columns: u16,
  pub(crate) rows: u16,
  buffer: BufferType,
  lines: Vec<Line>,
  cursor: Cursor,
  pen: Pen,
}

impl Screen {
  pub(crate) fn capture(vt: &Vt) -> Option<Self> {
    let (columns, rows) = vt.size();
    if columns.checked_mul(rows)? > MAX_CELLS {
      return None;
    }
    Some(Self {
      columns: columns.try_into().ok()?,
      rows: rows.try_into().ok()?,
      buffer: vt.active_buffer_type(),
      lines: vt.view().cloned().collect(),
      cursor: vt.cursor(),
      pen: vt.pen(),
    })
  }

  /// Generate only changed runs. The caller has already ruled out any input
  /// that could scroll, change modes, or cause out-of-band effects.
  pub(crate) fn delta(&self, next: &Self, end: PaintEnd, budget: usize) -> Option<Vec<u8>> {
    // xterm may have both intensity flags set when AVT reports only one.
    // Stream until we have an unambiguous starting style.
    if self.columns != next.columns
      || self.rows != next.rows
      || self.buffer != next.buffer
      || self.pen.is_bold()
      || self.pen.is_faint()
    {
      return None;
    }
    let mut patch = Patch {
      data: String::new(),
      pen: self.pen,
      position: None,
    };
    for (row, (before, after)) in self.lines.iter().zip(&next.lines).enumerate() {
      // A composed glyph can change in xterm even when its base character
      // compares equal in AVT. Inspect these rows before skipping equal cells.
      if before.is_wrapped() != after.is_wrapped() || before.has_zero_width_glyph() {
        return None;
      }
      let old = before.cells();
      let new = after.cells();
      // An earlier raw write may have left combining characters that xterm
      // joins into one cell while AVT stores them in adjacent columns.
      let aligned = LazyCell::new(|| old.iter().all(|c| ctmux_proto::screen_glyph(c.char())));
      let extent = LazyCell::new(|| {
        new
          .iter()
          .rposition(|cell| !cell.is_default())
          .map_or(0, |i| i + 1)
      });
      for (col, (a, b)) in old.iter().zip(new).enumerate() {
        if a == b {
          continue;
        }
        // Never straddle a wide glyph, set a pending wrap, or turn an
        // erased line ending into literal spaces during selection/reflow.
        if !*aligned
          || a.width() != 1
          || b.width() != 1
          || col + 1 == new.len()
          || (b.is_default() && col >= *extent)
        {
          return None;
        }
        patch.print(row, col, b);
        if patch.data.len() >= budget {
          return None;
        }
      }
    }
    let Cursor { row, col, .. } = next.cursor;
    match end {
      PaintEnd::Control => {
        // Even a no-op CUP clears xterm's preceding glyph for CSI b (REP).
        patch.move_to(row, col);
        patch.style(next.pen);
      }
      PaintEnd::Glyph => {
        // End on the actual last glyph, even when it was unchanged or the
        // last changed span was on a different row. No CSI may follow it.
        if patch.position != Some((row, col)) {
          let last = col.checked_sub(1)?;
          let glyph = &next.lines[row].cells()[last];
          if glyph.width() != 1 || *glyph.pen() != next.pen {
            return None;
          }
          patch.print(row, last, glyph);
        }
      }
    }
    (patch.data.len() < budget).then(|| patch.data.into_bytes())
  }
}

struct Patch {
  data: String,
  pen: Pen,
  position: Option<(usize, usize)>,
}

impl Patch {
  fn move_to(&mut self, row: usize, col: usize) {
    write!(self.data, "\x1b[{};{}H", row + 1, col + 1).unwrap();
  }

  fn style(&mut self, pen: Pen) {
    if pen != self.pen {
      self.data.push_str(&pen.sgr());
      self.pen = pen;
    }
  }

  fn print(&mut self, row: usize, col: usize, cell: &Cell) {
    if self.position != Some((row, col)) {
      self.move_to(row, col);
    }
    self.style(*cell.pen());
    self.data.push(cell.char());
    self.position = Some((row, col + 1));
  }
}
