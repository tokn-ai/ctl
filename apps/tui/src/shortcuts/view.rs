use super::{
  Guide,
  catalog::{Group, Page},
};
use crate::render::{Frame, fit};
use crossterm::event::KeyCode;
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

enum Line {
  Space,
  Heading(String),
  Entry {
    key: &'static str,
    text: &'static str,
    indent: usize,
  },
}

struct Layout {
  columns: [Vec<Line>; 2],
  width: usize,
  header: usize,
  height: usize,
  matches: usize,
}

impl Layout {
  fn len(&self) -> usize {
    self.columns[0].len().max(self.columns[1].len())
  }

  fn max_offset(&self) -> usize {
    self.len().saturating_sub(self.height)
  }

  fn new(guide: &Guide, size: (u16, u16)) -> Self {
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    let header = usize::from(height >= 3) + usize::from(height >= 5);
    let query: Vec<_> = guide
      .search
      .text()
      .split_whitespace()
      .map(SearchTerm::new)
      .collect();
    let split = width >= 80 && query.is_empty();
    let mut layout = Self {
      columns: [Vec::new(), Vec::new()],
      width: if split { width / 2 } else { width },
      header,
      height: height.saturating_sub(header + 1).max(1),
      matches: 0,
    };
    for (i, page) in guide.pages.iter().enumerate() {
      if query.is_empty() && i != guide.page {
        continue;
      }
      for (side, groups) in page.columns.iter().enumerate() {
        for group in groups {
          let column = &mut layout.columns[if split { side } else { 0 }];
          layout.matches += group.append(column, layout.width, page, &query);
        }
      }
    }
    layout
  }
}

// Match single keys literally, even inside a sequence like "Ctrl+a R".
// Longer terms search the whole description regardless of case.
enum SearchTerm<'a> {
  Key(&'a str),
  Word(String),
}

impl<'a> SearchTerm<'a> {
  fn new(word: &'a str) -> Self {
    if word.chars().count() == 1 {
      Self::Key(word)
    } else {
      Self::Word(word.to_lowercase())
    }
  }

  fn matches(&self, key: &str, label: &str) -> bool {
    match self {
      // The slash between alternatives is not itself a binding.
      Self::Key(ch) => key
        .split(" / ")
        .any(|part| part.split_whitespace().any(|k| k == *ch)),
      Self::Word(word) => label.contains(word),
    }
  }
}

impl Group {
  fn append(
    &self,
    lines: &mut Vec<Line>,
    width: usize,
    page: &Page,
    query: &[SearchTerm<'_>],
  ) -> usize {
    let entries: Vec<_> = self
      .entries
      .iter()
      .copied()
      .filter(|(key, text)| {
        if query.is_empty() {
          return true;
        }
        let label =
          format!("{} {} {} {key} {text}", page.name, page.scope, self.title).to_lowercase();
        query.iter().all(|term| term.matches(key, &label))
      })
      .collect();
    if entries.is_empty() {
      return 0;
    }
    if !lines.is_empty() {
      lines.push(Line::Space);
    }
    let title = if query.is_empty() {
      self.title.to_owned()
    } else {
      format!("{}  ·  {}", page.scope, self.title)
    };
    lines.push(Line::Heading(title));
    let key_width = entries
      .iter()
      .map(|(key, _)| key.width())
      .max()
      .unwrap_or(0);
    let available = width.saturating_sub(3);
    for &(key, mut text) in &entries {
      // Stack the action below the key if a narrow split leaves too little
      // space for a useful word. Even command names remain fully reachable.
      let mut key = key;
      let indent = if available < key_width + 12 {
        while !key.is_empty() {
          let (part, rest) = wrap(key, available);
          lines.push(Line::Entry {
            key: part,
            text: "",
            indent: 0,
          });
          key = rest;
        }
        2
      } else {
        key_width + 2
      };
      while !text.is_empty() {
        let (part, rest) = wrap(text, available.saturating_sub(indent));
        lines.push(Line::Entry {
          key,
          text: part,
          indent,
        });
        key = "";
        text = rest;
      }
    }
    entries.len()
  }
}

fn wrap(text: &str, width: usize) -> (&str, &str) {
  let mut used = 0;
  for (i, ch) in text.char_indices() {
    used += ch.width().unwrap_or(0);
    if i > 0 && used > width {
      let end = if ch == ' ' {
        i
      } else {
        text[..i].rfind(' ').unwrap_or(i)
      };
      return (&text[..end], text[end..].trim_start());
    }
  }
  (text, "")
}

const FIRST_TAB: usize = 14;

impl Guide {
  pub(super) fn scroll(&mut self, key: KeyCode, size: (u16, u16)) {
    let layout = Layout::new(self, size);
    let last = layout.max_offset();
    let row = self.offset.min(last);
    self.offset = match key {
      KeyCode::Up => row.saturating_sub(1),
      KeyCode::Down => (row + 1).min(last),
      KeyCode::PageUp => row.saturating_sub(layout.height),
      KeyCode::PageDown => (row + layout.height).min(last),
      KeyCode::Home => 0,
      KeyCode::End => last,
      _ => row,
    };
  }

  fn tabs(&self, width: usize) -> Vec<(usize, String)> {
    let mut x = FIRST_TAB;
    let mut tabs = Vec::new();
    for page in &self.pages {
      let title = format!(" {} ", page.name);
      if x + title.width() > width {
        return Vec::new();
      }
      let left = x;
      x += title.width() + 1;
      tabs.push((left, title));
    }
    tabs
  }

  pub(super) fn tab_at(&self, x: u16, size: (u16, u16)) -> Option<usize> {
    if size.1 < 3 || self.search.is_active() || !self.search.text().is_empty() {
      return None;
    }
    self
      .tabs(usize::from(size.0))
      .iter()
      .position(|(left, title)| (*left..*left + title.width()).contains(&usize::from(x)))
  }

  fn header(&self, frame: &mut Frame, layout: &Layout, width: usize, offset: usize) {
    if layout.header == 0 {
      return;
    }
    let page = &self.pages[self.page];
    let range = if layout.max_offset() == 0 || width < 29 {
      String::new()
    } else if width < 40 {
      format!(
        " {}–{}/{}",
        offset + 1,
        offset + layout.height,
        layout.len()
      )
    } else {
      format!(
        " {}–{} / {} ",
        offset + 1,
        offset + layout.height,
        layout.len()
      )
    };
    let room = width.saturating_sub(range.width());
    let hint = if self.search.is_active() || !self.search.text().is_empty() {
      let suffix = if layout.matches == 1 {
        "match"
      } else {
        "matches"
      };
      let title = if self.search.text().trim().is_empty() {
        " Search all   ·   Type a key or action".to_owned()
      } else {
        format!(" Search all   {} {suffix}", layout.matches)
      };
      frame.styled_text(0, 0, &fit(&title, width), "\x1b[1m");
      if self.search.is_active() {
        match room {
          0..=23 => " Esc Clear",
          24..=42 => " Esc Clear  Enter Keep",
          _ => " Esc Clear   Enter Keep results   ↑↓ Scroll",
        }
        .into()
      } else {
        format!(" / {}   ·   Esc Clear", self.search.text())
      }
    } else {
      let tabs = self.tabs(width);
      if tabs.is_empty() {
        let title = if width >= 28 {
          format!(" Shortcuts   ‹ {} ›", page.name)
        } else {
          format!(" ‹ {} ›", page.name)
        };
        frame.styled_text(0, 0, &fit(&title, width), "\x1b[1m");
      } else {
        frame.styled_text(0, 0, " Shortcuts", "\x1b[1m");
        for (i, (x, label)) in tabs.iter().enumerate() {
          frame.text(cell(*x), 0, label, self.page == i);
          if self.page == i {
            frame.text(cell(x + label.width()), 0, "", false);
          }
        }
      }
      let full = format!(" {}  ·  {}", page.hint, page.tip);
      if full.width() <= room {
        full
      } else if page.hint.width() >= room && page.scope.width() < room {
        format!(" {}", page.scope)
      } else {
        format!(" {}", page.hint)
      }
    };
    if layout.header == 2 {
      let hint = fit(&hint, room);
      let line = format!(
        "{hint}{}{range}",
        " ".repeat(room.saturating_sub(hint.width()))
      );
      frame.styled_text(0, 1, &fit(&line, width), "\x1b[2m");
    }
  }

  pub fn frame(&self, size: (u16, u16)) -> Frame {
    let mut frame = Frame::new(size.0, size.1);
    let width = usize::from(size.0);
    let layout = Layout::new(self, size);
    let offset = self.offset.min(layout.max_offset());
    self.header(&mut frame, &layout, width, offset);
    for (side, lines) in layout.columns.iter().enumerate() {
      let x = cell(side * layout.width);
      for (row, line) in lines.iter().skip(offset).take(layout.height).enumerate() {
        let y = cell(layout.header + row);
        match line {
          Line::Heading(title) => {
            frame.styled_text(
              x + 1,
              y,
              &fit(title, layout.width.saturating_sub(2)),
              "\x1b[1;36m",
            );
          }
          Line::Entry { key, text, indent } => {
            if !key.is_empty() {
              frame.styled_text(x + 2, y, key, "\x1b[1;33m");
            }
            if !text.is_empty() {
              frame.text(x + 2 + cell(*indent), y, text, false);
            }
          }
          Line::Space => {}
        }
      }
    }
    if layout.matches == 0 {
      frame.text(
        1,
        cell(layout.header),
        &fit(
          "No matches. Try another key or action.",
          width.saturating_sub(1),
        ),
        false,
      );
    }
    if self.search.is_active() {
      frame.labeled_prompt(" / Search", &self.search);
    } else if size.1 > 1 {
      let hints = match width {
        0..=16 => " Esc  /  ←→",
        17..=21 => " Esc Back  / Find",
        22..=31 => " Esc Back  / Find  ←→",
        32..=43 => " Esc Back  / Find  ←→ Tabs  ↑↓",
        44..=67 => " Esc Back  / Search  Tab Switch  ↑↓ Scroll",
        _ => " Esc Back   / Search all   ← → or Tab Switch   ↑↓ Scroll   PgUp/PgDn",
      };
      frame.text(0, size.1 - 1, &fit(hints, width), true);
    }
    frame
  }
}

fn cell(value: usize) -> u16 {
  u16::try_from(value).expect("visible column or row")
}
