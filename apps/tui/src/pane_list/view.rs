use super::{Entry, Frame, PaneList, Placement, Row, ViewInfo};
use crate::{
  app::picker::Page,
  prompt::Prompt,
  render::{column, fit},
  workspace::directory,
};
use crossterm::event::MouseEvent;
use unicode_width::UnicodeWidthStr;

const TITLE: &str = "\x1b[1;36m";
const MUTED: &str = "\x1b[2m";
const SELECTED: &str = "\x1b[7m";
const WARNING: &str = "\x1b[1;33m";

pub(super) struct Layout {
  left: u16,
  top: u16,
  pub width: u16,
  height: u16,
  pub list_height: u16,
}

impl Layout {
  pub fn new((cols, lines): (u16, u16), count: usize) -> Self {
    let (width, available) = if cols >= 26 && lines >= 10 {
      ((cols - 2).min(104), lines - 4)
    } else {
      (cols, lines)
    };
    let height = available.min(u16::try_from(count.clamp(2, 16)).unwrap() + 4);
    Self {
      left: (cols - width) / 2,
      top: (lines - height) / 2,
      width,
      height,
      list_height: height - u16::from(height >= 5),
    }
  }

  pub fn local_mouse(&self, mut mouse: MouseEvent) -> Option<MouseEvent> {
    mouse.column = mouse.column.checked_sub(self.left)?;
    mouse.row = mouse.row.checked_sub(self.top)?;
    Some(mouse)
  }
}

/// Keep number, focus and placement legible as columns disappear. The
/// selected row's full ID and directory remain available in pane details.
fn columns(width: usize, pane: &str, layout: &str, activity: &str, folder: &str) -> String {
  if width < 32 {
    return fit(pane, width);
  }
  let folder_width = if width < 54 { 0 } else { width * 3 / 10 };
  let layout_width = if width < 68 { 0 } else { 10 };
  let name_width = (width * 3 / 10).clamp(18, 30);
  let activity_width = width - name_width - folder_width - layout_width;
  let mut line = column(pane, name_width - 1) + " ";
  line.push_str(&column(layout, layout_width));
  line.push_str(&column(activity, activity_width - 1));
  if folder_width > 0 {
    line.push(' ');
    line.push_str(&directory(folder, folder_width));
  }
  line
}

impl Entry<'_> {
  fn line(&self, width: usize, current: bool, selected: bool) -> String {
    let cursor = if selected { '>' } else { ' ' };
    let focus = if current { '*' } else { ' ' };
    let number = format!(" {cursor} {:>2}{focus} ", self.number);
    let kind = if self.zoomed {
      "zoomed"
    } else {
      self.placement.label()
    };
    let activity = if width < 68 && (self.zoomed || self.placement != Placement::Tiled) {
      format!("{kind}  {}", self.activity)
    } else {
      format!("{} {}", self.marker, self.activity)
    };
    if width < 32 {
      let label = if self.placement == Placement::Tiled && !self.zoomed {
        format!("{} {}", self.marker, self.terminal.name)
      } else {
        format!("{kind}  {}", self.terminal.name)
      };
      return fit(&format!("{number}{label}"), width);
    }
    let pane = format!("{number}{}", self.terminal.name);
    columns(width, &pane, kind, &activity, &self.folder)
  }
}

fn hints(width: usize, detached: bool, filtered: bool) -> String {
  let enter = if detached { "Actions" } else { "Focus" };
  let shortcuts = if detached {
    "Enter / Space Actions"
  } else {
    "Enter Focus  Space Actions"
  };
  let back = if filtered { "Clear" } else { "Back" };
  [
    format!(" ↑↓ Move   {shortcuts}   / Search   Esc {back}"),
    format!(" {shortcuts}  / Search  Esc {back}"),
    format!(" {shortcuts}  / Find"),
    format!(" ↵ {enter}  / Find  Esc"),
    format!(" ↵ {enter}  / Find"),
  ]
  .into_iter()
  .find(|s| s.width() <= width)
  .unwrap_or_else(|| fit(" / Find", width))
}

fn title(
  session: &str,
  page: &Page<'_, Entry<'_>>,
  total: usize,
  search: &Prompt,
  read_only: bool,
  width: usize,
) -> String {
  let query = search.text().trim();
  let editing = search.is_active();
  let count = page.matches.len();
  let label = if editing && width >= 48 {
    if query.is_empty() {
      " Panes   Name, ID, folder, activity or #12".into()
    } else {
      " Panes   ↑↓ Move   Enter Choose   Tab Keep   Esc Clear".into()
    }
  } else if !editing && !query.is_empty() {
    format!(" Panes  / {query}")
  } else {
    format!(" Panes   {session}")
  };
  let status = if read_only {
    "Read only   "
  } else if width >= 64 && !editing {
    "* Current    "
  } else {
    ""
  };
  let position = if count > page.capacity {
    format!(
      "{}–{} / {count}",
      page.offset + 1,
      page.offset + page.capacity
    )
  } else if query.is_empty() {
    format!("{count} {}", if count == 1 { "pane" } else { "panes" })
  } else {
    format!("{count} of {total}")
  };
  let right = format!("  {status}{position} ");
  if width >= right.width() + 6 {
    column(&label, width - right.width()) + &right
  } else {
    fit(&label, width)
  }
}

impl PaneList {
  pub(super) fn draw(
    &mut self,
    frame: &mut Frame,
    size: (u16, u16),
    view: &ViewInfo,
    rows: &[Entry<'_>],
    focused: &str,
    read_only: bool,
  ) {
    let layout = Layout::new(size, rows.len());
    let width = usize::from(layout.width);
    let mut panel = Frame::new(layout.width, layout.height);
    let page = self.picker.page(rows, layout.list_height);
    let query = self.picker.search.text().trim();
    let editing = self.picker.search.is_active();
    let selected = page.index.map(|i| page.matches[i]);
    let count = page.matches.len();
    if page.header > 0 {
      let title = title(
        &view.session_name,
        &page,
        rows.len(),
        &self.picker.search,
        read_only,
        width,
      );
      panel.styled_text(0, 0, &title, TITLE);
    }
    if page.header > 1 {
      let labels = columns(width, "    #  Pane", "Layout", "Activity", "Folder");
      panel.styled_text(0, 1, &labels, MUTED);
    }
    for (line, row) in page
      .matches
      .iter()
      .skip(page.offset)
      .take(page.capacity)
      .enumerate()
    {
      let highlighted = page.index == Some(line + page.offset);
      let current = row.id() == focused;
      let style = if highlighted {
        SELECTED
      } else if current {
        TITLE
      } else {
        ""
      };
      let y = u16::try_from(page.header + line).expect("visible pane row");
      panel.styled_text(0, y, &row.line(width, current, highlighted), style);
    }
    if count == 0 {
      panel.styled_text(
        0,
        u16::try_from(page.header).unwrap(),
        &fit(" No matching panes", width),
        MUTED,
      );
    }
    let unavailable = selected.is_none() && count > 0;
    let warning = " Selected pane unavailable. Use ↑↓ to choose another.";
    if layout.list_height < layout.height {
      let (line, style) = if unavailable {
        (warning.into(), WARNING)
      } else if let Some(row) = selected {
        let size = &row.terminal.terminal_size;
        let details = format!(" ID {}   {}×{}", row.id(), size.columns, size.rows);
        (details, MUTED)
      } else {
        (" Esc clears the search".into(), MUTED)
      };
      panel.styled_text(0, layout.height - 2, &fit(&line, width), style);
    }
    if editing && layout.height > 1 {
      panel.labeled_prompt(" / Search", &self.picker.search);
    } else if layout.height > 1 {
      let line = if unavailable && layout.list_height == layout.height {
        fit(warning, width)
      } else {
        hints(
          width,
          selected.is_some_and(|row| row.placement == Placement::Detached),
          !query.is_empty(),
        )
      };
      panel.styled_text(0, layout.height - 1, &line, MUTED);
    }
    frame.popup(&panel);
    if let Some(actions) = &self.actions {
      actions.draw(frame, size);
    }
  }
}
