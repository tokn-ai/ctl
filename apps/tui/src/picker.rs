use crate::prompt::{Event as Edit, Prompt};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Default)]
struct Cursor {
  id: Option<String>,
  offset: usize,
}

/// The cursor stays pinned to an ID, including when its row disappears.
/// Only explicit navigation or a change to the query can pick another ID.
#[derive(Default)]
pub(super) struct Picker {
  cursor: Cursor,
  pub(super) search: Prompt,
  before_search: Option<Cursor>,
  next_draw: Option<Instant>,
}

pub(super) trait Row {
  fn id(&self) -> &str;
  fn matches(&self, query: &str) -> bool;
}

pub(super) enum Input {
  Stay,
  Close,
  Open,
  Shortcut(char),
}

pub(super) struct Page<'a, T> {
  pub matches: Vec<&'a T>,
  pub index: Option<usize>,
  pub header: usize,
  pub capacity: usize,
  pub offset: usize,
}

impl Picker {
  pub(super) fn invalidate(&mut self) {
    self.next_draw = None;
  }

  /// Input and inventory changes invalidate immediately. Between those,
  /// update ages and cached activity at most once per second.
  pub(super) fn take_dirty(&mut self) -> bool {
    let now = Instant::now();
    if self.next_draw.is_some_and(|next| next > now) {
      return false;
    }
    self.next_draw = Some(now + Duration::from_secs(1));
    true
  }

  pub(super) fn selected_id(&self) -> Option<&str> {
    self.cursor.id.as_deref()
  }

  pub(super) fn new(id: Option<&str>) -> Self {
    let mut picker = Self::default();
    picker.cursor.id = id.map(str::to_owned);
    picker
  }

  pub(super) fn target<'a, T: Row>(&self, rows: &'a [T]) -> Option<&'a T> {
    let id = self.selected_id()?;
    let query = self.search.text().trim().to_lowercase();
    rows
      .iter()
      .find(|row| row.id() == id && row.matches(&query))
  }

  pub(super) fn page<'a, T: Row>(&mut self, rows: &'a [T], height: u16) -> Page<'a, T> {
    let header = match height {
      0..=2 => 0,
      3..=4 => 1,
      _ => 2,
    };
    let capacity = usize::from(height).saturating_sub(header + 1).max(1);
    let query = self.search.text().trim().to_lowercase();
    let matches: Vec<_> = rows.iter().filter(|row| row.matches(&query)).collect();
    let index = matches
      .iter()
      .position(|row| Some(row.id()) == self.selected_id());
    let mut offset = self
      .cursor
      .offset
      .min(matches.len().saturating_sub(capacity));
    if let Some(row) = index {
      offset = offset.clamp((row + 1).saturating_sub(capacity), row);
    }
    self.cursor.offset = offset;
    Page {
      matches,
      index,
      header,
      capacity,
      offset,
    }
  }

  fn choose<T: Row>(&mut self, page: &Page<'_, T>, index: usize) {
    if let Some(row) = page.matches.get(index) {
      self.cursor.id = Some(row.id().to_owned());
    }
  }

  fn navigate(&mut self, key: KeyCode, rows: &[impl Row], height: u16) {
    let page = self.page(rows, height);
    let last = page.matches.len().saturating_sub(1);
    let next = match key {
      KeyCode::Up => page.index.map_or(last, |i| i.saturating_sub(1)),
      KeyCode::Down => page.index.map_or(0, |i| (i + 1).min(last)),
      KeyCode::PageUp => page.index.map_or(last, |i| i.saturating_sub(page.capacity)),
      KeyCode::PageDown => page.index.map_or(0, |i| (i + page.capacity).min(last)),
      KeyCode::Home => 0,
      KeyCode::End => last,
      _ => return,
    };
    self.choose(&page, next);
  }

  pub(super) fn mouse(&mut self, mouse: MouseEvent, rows: &[impl Row], size: (u16, u16)) {
    if mouse.column >= size.0 || mouse.row >= size.1 {
      return;
    }
    match mouse.kind {
      MouseEventKind::ScrollUp => self.navigate(KeyCode::Up, rows, size.1),
      MouseEventKind::ScrollDown => self.navigate(KeyCode::Down, rows, size.1),
      MouseEventKind::Down(MouseButton::Left) => {
        let page = self.page(rows, size.1);
        if let Some(row) = usize::from(mouse.row).checked_sub(page.header)
          && row < page.capacity
        {
          self.choose(&page, page.offset + row);
        }
      }
      _ => {}
    }
  }

  fn refilter(&mut self, rows: &[impl Row]) {
    if self.target(rows).is_none() {
      let query = self.search.text().trim().to_lowercase();
      self.cursor.id = rows
        .iter()
        .find(|row| row.matches(&query))
        .map(|row| row.id().to_owned());
      self.cursor.offset = 0;
    }
  }

  pub(super) fn paste(&mut self, text: &str, rows: &[impl Row]) {
    if self.search.is_active() {
      let previous = self.search.text().to_owned();
      self.search.paste(text);
      if self.search.text() != previous {
        self.refilter(rows);
      }
    }
  }

  fn clear_search(&mut self) {
    self.search = Prompt::default();
    if let Some(previous) = self.before_search.take() {
      self.cursor = previous;
    }
  }

  pub(super) fn retain_selection(&mut self, rows: &[impl Row]) {
    // A local edit can remove the selected row from the results. Keep that ID.
    if self.before_search.is_some() && self.target(rows).is_none() {
      self.before_search = None;
      self.search = Prompt::default();
    }
  }

  pub(super) fn key(&mut self, key: KeyEvent, rows: &[impl Row], height: u16) -> Input {
    let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
    let editing = self.search.is_active();
    if plain
      && (matches!(
        key.code,
        KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
      ) || !editing && matches!(key.code, KeyCode::Home | KeyCode::End))
    {
      self.navigate(key.code, rows, height);
    } else if plain && key.code == KeyCode::Enter {
      return Input::Open;
    } else if editing {
      let previous = self.search.text().to_owned();
      let event = if plain && key.code == KeyCode::Tab {
        self.search.submit()
      } else {
        self.search.key(key)
      };
      match event {
        Edit::Closed => self.clear_search(),
        Edit::Submit(query) if query.trim().is_empty() => self.clear_search(),
        _ if self.search.text() != previous => self.refilter(rows),
        _ => {}
      }
    } else if plain {
      match key.code {
        KeyCode::Char('/') => {
          self
            .before_search
            .get_or_insert_with(|| self.cursor.clone());
          let query = self.search.text().to_owned();
          self.search.open_text(&query);
        }
        KeyCode::Esc if self.before_search.is_some() => self.clear_search(),
        KeyCode::Esc | KeyCode::Char('q') => return Input::Close,
        KeyCode::Char(ch) => return Input::Shortcut(ch),
        _ => {}
      }
    }
    Input::Stay
  }
}
