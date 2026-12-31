//! A local, read-only guide shared by the workspace and attached terminals.
mod catalog;
mod view;

use crate::prompt::{Event as Edit, Prompt};
use catalog::Page;
use crossterm::event::{
  Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

pub(crate) struct Guide {
  pages: Vec<Page>,
  page: usize,
  offset: usize,
  search: Prompt,
  before_search: usize,
  dirty: bool,
}

impl Guide {
  pub fn workspace(prefix: &str) -> Self {
    let mut guide = Self::terminal(prefix, true, false);
    guide.page = 0;
    guide
  }

  pub fn terminal(prefix: &str, in_workspace: bool, copying: bool) -> Self {
    let mut pages = Vec::new();
    if in_workspace {
      pages.push(catalog::workspace(prefix));
    }
    let page = pages.len() + usize::from(copying);
    pages.extend([
      catalog::terminal(prefix, in_workspace),
      catalog::copy_mode(prefix),
      catalog::commands(prefix),
    ]);
    Self {
      pages,
      page,
      offset: 0,
      search: Prompt::default(),
      before_search: 0,
      dirty: true,
    }
  }

  /// Terminal output still drains on every tick while this page stays still.
  pub fn take_dirty(&mut self) -> bool {
    std::mem::take(&mut self.dirty)
  }

  fn switch(&mut self, page: usize) {
    self.page = page % self.pages.len();
    self.offset = 0;
    self.search = Prompt::default();
  }

  fn clear_search(&mut self) {
    self.search = Prompt::default();
    self.offset = self.before_search;
  }

  /// Returns true only when the caller should dismiss the guide. All input
  /// belongs to this page, including keys that have no binding here.
  pub fn event(&mut self, event: &Event, size: (u16, u16)) -> bool {
    self.dirty = true;
    match event {
      Event::Key(key) if key.kind != KeyEventKind::Release => return self.key(*key, size),
      Event::Paste(text) if self.search.is_active() => {
        self.search.paste(text);
        self.offset = 0;
      }
      Event::Mouse(mouse) => match mouse.kind {
        MouseEventKind::ScrollDown => self.scroll(KeyCode::Down, size),
        MouseEventKind::ScrollUp => self.scroll(KeyCode::Up, size),
        MouseEventKind::Down(MouseButton::Left) if mouse.row == 0 => {
          if let Some(page) = self.tab_at(mouse.column, size) {
            self.switch(page);
          }
        }
        _ => {}
      },
      _ => {}
    }
    false
  }

  fn key(&mut self, key: KeyEvent, size: (u16, u16)) -> bool {
    let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
    if plain
      && matches!(
        key.code,
        KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
      )
    {
      self.scroll(key.code, size);
    } else if self.search.is_active() {
      let previous = self.search.text().to_owned();
      match self.search.key(key) {
        Edit::Closed => self.clear_search(),
        Edit::Submit(text) if text.trim().is_empty() => self.clear_search(),
        _ if previous != self.search.text() => self.offset = 0,
        _ => {}
      }
    } else if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
      return true;
    } else if plain {
      match key.code {
        KeyCode::Esc if !self.search.text().is_empty() => self.clear_search(),
        KeyCode::Esc | KeyCode::Char('?' | 'q') => return true,
        KeyCode::Char('/') => {
          if self.search.text().is_empty() {
            self.before_search = self.offset;
          }
          let query = self.search.text().to_owned();
          self.search.open_text(&query);
        }
        KeyCode::Left | KeyCode::BackTab => self.switch(self.page + self.pages.len() - 1),
        KeyCode::Right | KeyCode::Tab => self.switch(self.page + 1),
        KeyCode::Home | KeyCode::End => self.scroll(key.code, size),
        _ => {}
      }
    }
    false
  }
}

#[cfg(test)]
mod tests;
