//! A local, searchable list. Shortcuts describe the parent screen: while the
//! menu is open printable keys always edit the filter and never run commands.
use crate::{
  prompt::{Event as Edit, Prompt},
  render::{Frame, column, fit, wrap},
};
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome<T> {
  Stay,
  Close,
  Run(T),
}

struct Item<T> {
  label: &'static str,
  key: String,
  command: Option<T>,
  dangerous: bool,
}

pub(crate) struct Menu<T> {
  context: String,
  items: Vec<Item<T>>,
  matches: Vec<usize>,
  selected: usize,
  filter: Prompt,
  details: Vec<(&'static str, String)>,
  detail_offset: Option<usize>,
}

struct Layout {
  width: u16,
  height: u16,
  header: u16,
  capacity: usize,
  offset: usize,
  details: Vec<String>,
}

impl<T: Copy> Menu<T> {
  pub fn new(context: String) -> Self {
    let mut filter = Prompt::default();
    filter.open_text("");
    Self {
      context,
      items: Vec::new(),
      matches: Vec::new(),
      selected: 0,
      filter,
      details: Vec::new(),
      detail_offset: None,
    }
  }

  pub fn add(&mut self, label: &'static str, key: impl Into<String>, command: T) {
    self.push(label, key.into(), Some(command), false);
  }

  pub fn destructive(&mut self, label: &'static str, key: impl Into<String>, command: T) {
    self.push(label, key.into(), Some(command), true);
  }

  pub fn details(&mut self, fields: Vec<(&'static str, String)>) {
    self.add_details("View session details", fields);
  }

  pub fn add_details(&mut self, label: &'static str, fields: Vec<(&'static str, String)>) {
    self.details = fields;
    self.push(label, String::new(), None, false);
  }

  fn detail_rows(&self, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let indent = if width >= 20 { 9 } else { 0 };
    for (label, value) in &self.details {
      let safe = ctl_core::presence::display_label(value);
      let mut rest = safe.as_str();
      let mut prefix = *label;
      if indent == 0 {
        rows.push(label.to_string());
        prefix = "";
      }
      while !rest.is_empty() {
        let (mut part, mut tail) = wrap(rest, width - indent);
        // Prefer breaking long paths after a complete directory name.
        if !tail.is_empty()
          && part.len() + tail.len() == rest.len()
          && let Some(i) = part.rfind(['/', '\\'])
          && i > 0
        {
          (part, tail) = rest.split_at(i + 1);
        }
        rows.push(format!("{prefix:<indent$}{part}"));
        prefix = "";
        rest = tail;
      }
    }
    rows
  }

  fn push(&mut self, label: &'static str, key: String, command: Option<T>, dangerous: bool) {
    self.matches.push(self.items.len());
    self.items.push(Item {
      label,
      key,
      command,
      dangerous,
    });
  }

  fn refilter(&mut self) {
    let query = self.filter.text().trim().to_ascii_lowercase();
    self.selected = 0;
    self.matches.clear();
    for (i, item) in self.items.iter().enumerate() {
      let label = item.label.to_ascii_lowercase();
      if query.split_whitespace().all(|word| label.contains(word)) {
        self.matches.push(i);
      }
    }
    // A short prefix such as "r" should find Rename before "Split right".
    // Keep the original order within ties.
    self
      .matches
      .sort_by_key(|&i| !self.items[i].label.to_ascii_lowercase().starts_with(&query));
  }

  fn layout(&self, (cols, rows): (u16, u16)) -> Layout {
    // Keep the parent status row clear of the border. On a very short
    // terminal use the entire width instead of cutting that row in half.
    let (width, available) = if cols >= 26 && rows >= 8 {
      ((cols - 2).min(62), rows - 4)
    } else {
      (cols, rows)
    };
    let mut details = Vec::new();
    let lines = if self.detail_offset.is_some() {
      details = self.detail_rows(usize::from(width.saturating_sub(2)));
      details.len()
    } else {
      self.matches.len()
    };
    let height = available.min(u16::try_from(lines.clamp(4, 17)).unwrap() + 2);
    let header = u16::from(height >= 3);
    let capacity = usize::from(height.saturating_sub(header + 1)).max(1);
    let offset = self.detail_offset.map_or_else(
      || {
        self
          .selected
          .saturating_sub(capacity / 2)
          .min(self.matches.len().saturating_sub(capacity))
      },
      |start| start.min(details.len().saturating_sub(capacity)),
    );
    Layout {
      width,
      height,
      header,
      capacity,
      offset,
      details,
    }
  }

  fn choose(&mut self) -> Outcome<T> {
    let Some(&index) = self.matches.get(self.selected) else {
      return Outcome::Stay;
    };
    if let Some(command) = self.items[index].command {
      Outcome::Run(command)
    } else {
      self.detail_offset = Some(0);
      Outcome::Stay
    }
  }

  pub fn event(&mut self, event: &Event, size: (u16, u16)) -> Outcome<T> {
    let layout = self.layout(size);
    let details = self.detail_offset.is_some();
    let code = match event {
      Event::Mouse(mouse) => match mouse.kind {
        MouseEventKind::ScrollUp => KeyCode::Up,
        MouseEventKind::ScrollDown => KeyCode::Down,
        MouseEventKind::Down(MouseButton::Left) if !details => {
          let left = (size.0 - layout.width) / 2;
          let top = (size.1 - layout.height) / 2 + layout.header;
          if (left..left + layout.width).contains(&mouse.column)
            && let Some(line) = mouse.row.checked_sub(top).map(usize::from)
            && line < layout.capacity
            && line + layout.offset < self.matches.len()
          {
            self.selected = layout.offset + line;
          }
          return Outcome::Stay;
        }
        _ => return Outcome::Stay,
      },
      Event::Key(key) if key.kind != KeyEventKind::Release && key.modifiers.is_empty() => key.code,
      _ => KeyCode::Null,
    };
    let (index, last) = if let Some(offset) = &mut self.detail_offset {
      *offset = layout.offset;
      (offset, layout.details.len().saturating_sub(layout.capacity))
    } else {
      (&mut self.selected, self.matches.len().saturating_sub(1))
    };
    match code {
      KeyCode::Up => *index = index.saturating_sub(1),
      KeyCode::Down => *index = (*index + 1).min(last),
      KeyCode::PageUp => *index = index.saturating_sub(layout.capacity),
      KeyCode::PageDown => *index = (*index + layout.capacity).min(last),
      KeyCode::Home => *index = 0,
      KeyCode::End => *index = last,
      KeyCode::Enter | KeyCode::Esc if details => self.detail_offset = None,
      KeyCode::Esc => return Outcome::Close,
      KeyCode::Enter => {
        if matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press) {
          return self.choose();
        }
      }
      _ if details => {}
      _ => {
        let before = self.filter.text().to_owned();
        match event {
          Event::Paste(text) => self.filter.paste(text),
          Event::Key(key)
            if key.code != KeyCode::Enter && self.filter.key(*key) == Edit::Closed =>
          {
            return Outcome::Close;
          }
          _ => {}
        }
        if before != self.filter.text() {
          self.refilter();
        }
      }
    }
    Outcome::Stay
  }

  pub fn draw(&self, frame: &mut Frame, size: (u16, u16)) {
    let layout = self.layout(size);
    let mut panel = Frame::new(layout.width, layout.height);
    let width = usize::from(layout.width);
    let details = self.detail_offset.is_some();
    if layout.header > 0 {
      let title = if details { "Details" } else { "Actions" };
      let count = if !details && !self.matches.is_empty() && width >= 24 {
        format!("  {}/{} ", self.selected + 1, self.matches.len())
      } else {
        String::new()
      };
      let header = column(&format!(" {title}   {}", self.context), width - count.len());
      panel.styled_text(0, 0, &format!("{header}{count}"), "\x1b[1;36m");
    }
    for line in 0..layout.capacity {
      let row = layout.header + u16::try_from(line).expect("visible menu row");
      let i = layout.offset + line;
      if details {
        if let Some(text) = layout.details.get(i) {
          panel.text(0, row, &fit(&format!(" {text}"), width), false);
        }
        continue;
      }
      let Some(&index) = self.matches.get(i) else {
        if self.matches.is_empty() && line == 0 {
          panel.styled_text(0, row, &fit(" No matching actions", width), "\x1b[2m");
        }
        break;
      };
      let item = &self.items[index];
      let selected = self.selected == i;
      let marker = if selected { " › " } else { "   " };
      let label = format!("{marker}{}", item.label);
      let key = if !item.key.is_empty() && label.width() + item.key.width() + 3 <= width {
        format!("{} ", item.key)
      } else {
        String::new()
      };
      let style = match (selected, item.dangerous) {
        (true, true) => "\x1b[1;7;31m",
        (true, false) => "\x1b[7m",
        (_, true) => "\x1b[1;31m",
        _ => "",
      };
      let text = column(&label, width - key.width()) + &key;
      panel.styled_text(0, row, &text, style);
    }
    if layout.height > 1 {
      if !details && !self.filter.text().is_empty() {
        panel.labeled_prompt(" Filter", &self.filter);
      } else {
        let hint = if details {
          " Esc Back   ↑↓ Scroll"
        } else if width >= 50 {
          " Type to filter   ↑↓ Move   Enter Run   Esc Back"
        } else if width >= 30 {
          " Type to filter  ↵ Run  Esc"
        } else {
          " Filter  ↵ Run  Esc"
        };
        panel.styled_text(0, layout.height - 1, &fit(hint, width), "\x1b[2m");
      }
    }
    frame.popup(&panel);
  }
}

#[cfg(test)]
mod tests;
