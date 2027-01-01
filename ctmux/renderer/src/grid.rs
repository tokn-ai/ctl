//! A frame contains only the visible cells. No connection or PTY operations
//! occur during drawing, including when the host surface changes size.
use avt::Pen;
use ctmux_terminal::{
  copy::{CopyMode, Position},
  model::Model,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
  pub column: usize,
  pub row: usize,
  pub width: u8,
  pub ch: char,
  pub pen: Pen,
  pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
  pub columns: usize,
  pub rows: usize,
  pub cells: Vec<Cell>,
  pub cursor: Option<(usize, usize)>,
}

impl Grid {
  #[must_use]
  pub fn live(model: &Model) -> Self {
    let (columns, rows) = model.vt.size();
    let cursor = model.vt.cursor();
    let mut cells = Vec::with_capacity(columns.saturating_mul(rows).min(8192));
    for (row, line) in model.vt.view().enumerate() {
      for (column, cell) in line.cells().iter().enumerate() {
        if cell.width() == 0 || cell.is_default() {
          continue;
        }
        cells.push(Cell {
          column,
          row,
          width: cell.width(),
          ch: cell.char(),
          pen: *cell.pen(),
          selected: false,
        });
      }
    }
    Self {
      columns,
      rows,
      cells,
      cursor: cursor
        .visible
        .then_some((cursor.col.min(columns.saturating_sub(1)), cursor.row)),
    }
  }

  #[must_use]
  pub fn frozen(copy: &CopyMode, columns: usize) -> Self {
    let rows = copy.viewport_rows;
    let mut cells = Vec::new();
    for (row, line) in copy.lines.iter().skip(copy.top).take(rows).enumerate() {
      let mut x = 0;
      for (column, &ch) in line.iter().enumerate() {
        if x >= columns {
          break;
        }
        let position = Position {
          row: copy.top + row,
          column,
        };
        let width = CopyMode::width(ch).min(2);
        let pen = copy.pen(position);
        let selected = copy.selected(position);
        if selected || !pen.is_default() || ch != ' ' {
          cells.push(Cell {
            column: if width == 0 { x.saturating_sub(1) } else { x },
            row,
            width: u8::try_from(width.max(1)).unwrap_or(1),
            ch,
            pen,
            selected,
          });
        }
        x += width;
      }
    }
    Self {
      columns,
      rows,
      cells,
      cursor: None,
    }
  }
}

/// Local camera, in physical pixels. A scale of one fits the PTY width.
/// Offsets are independent of the terminal's saved dimensions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
  pub width: u32,
  pub height: u32,
  pub cell_width: f32,
  pub cell_height: f32,
  pub left: f32,
  pub top: f32,
}

impl Viewport {
  #[must_use]
  pub fn fit(width: u32, height: u32, columns: usize, zoom: f32) -> Self {
    let width = width.max(1);
    let height = height.max(1);
    let zoom = if zoom.is_finite() {
      zoom.clamp(1., 5.)
    } else {
      1.
    };
    let cell_width = ((width as f32 / columns.max(1) as f32) * zoom).clamp(3., 56.);
    let cell_height = (cell_width * 2.).round();
    Self {
      width,
      height,
      cell_width,
      cell_height,
      left: 0.,
      top: 0.,
    }
  }

  #[must_use]
  pub fn pan(mut self, grid: &Grid, x: f32, y: f32) -> Self {
    let max_x = (grid.columns as f32 * self.cell_width - self.width as f32).max(0.);
    let max_y = grid.rows.saturating_sub(self.visible_rows()) as f32 * self.cell_height;
    self.left = x.clamp(0., max_x).round();
    self.top = y.clamp(0., max_y).round();
    self
  }

  /// Keep an editing cursor visible when a phone keyboard obscures the bottom.
  #[must_use]
  pub fn follow(self, grid: &Grid) -> Self {
    let Some((column, row)) = grid.cursor else {
      return self;
    };
    let x = (column as f32 * self.cell_width)
      .min(self.left)
      .max((column + 1) as f32 * self.cell_width - self.width as f32);
    // When the keyboard leaves a fraction of a row, keep whole lines at the
    // top. A partially obscured line is particularly hard to read on a phone.
    let first = ((self.top / self.cell_height).round() as usize)
      .min(row)
      .max((row + 1).saturating_sub(self.visible_rows()));
    let y = first as f32 * self.cell_height;
    self.pan(grid, x, y)
  }

  #[must_use]
  pub fn cell_at(&self, x: f32, y: f32) -> (usize, usize) {
    (
      ((x + self.left) / self.cell_width) as usize,
      ((y + self.top) / self.cell_height) as usize,
    )
  }

  #[must_use]
  pub fn visible_rows(&self) -> usize {
    ((self.height as f32 / self.cell_height).floor() as usize).max(1)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::TerminalSize;

  #[test]
  fn shape_and_styles_survive_wide_cells_and_surface_changes() {
    let mut model = Model::new(&TerminalSize {
      columns: 80,
      rows: 24,
      ..Default::default()
    });
    model.feed("\x1b[1;31mA界!\x1b[0m\x1b[24;80H".as_bytes());
    let grid = Grid::live(&model);
    assert_eq!(grid.cells.len(), 3);
    assert_eq!(
      (
        grid.cells[1].column,
        grid.cells[1].width,
        grid.cells[2].column
      ),
      (1, 2, 3)
    );
    assert!(grid.cells[1].pen.is_bold());
    let view = Viewport::fit(400, 200, grid.columns, 2.).follow(&grid);
    assert_eq!(view.cell_at(399., 199.), (79, 23));
    let keyboard = Viewport::fit(400, 187, grid.columns, 2.).follow(&grid);
    assert_eq!(keyboard.cell_at(0., 0.), (40, 15));
    assert_eq!(keyboard.cell_at(399., 179.), (79, 23));
    assert_eq!(model.vt.size(), (80, 24));
    model.feed(b"\x1b[?25l");
    assert!(Grid::live(&model).cursor.is_none());
  }

  #[test]
  fn frozen_selection_uses_cell_widths_and_ignores_later_output() {
    let mut copy = CopyMode::new(vec!["abc".into(), "界 x".into()]);
    copy.top = 1;
    copy.viewport_rows = 1;
    copy.begin_drag(0, 0);
    copy.drag(2, 0);
    let frozen = Grid::frozen(&copy, 4);
    assert!(frozen.cells[0].selected);
    assert_eq!(frozen.cells.last().unwrap().column, 3);
    assert_eq!(frozen.cursor, None);
  }
}
