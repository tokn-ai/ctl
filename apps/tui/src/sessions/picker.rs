use super::Target;
use crate::prompt::{Event as Edit, Prompt};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ctmux_proto::SessionInfo;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Default)]
struct Cursor {
  id: Option<String>,
  offset: usize,
}

/// The cursor is pinned to a session, including when its row disappears.
/// Only explicit navigation or a change to the query can pick another ID.
#[derive(Default)]
pub(crate) struct Picker {
  cursor: Cursor,
  pub(super) search: Prompt,
  before_search: Option<Cursor>,
  next_draw: Option<Instant>,
}

pub(in crate::app) enum Action {
  Stay,
  Close,
  Actions(Option<Target>),
  Open(Target),
  New,
  Rename(Target),
  Terminate(Target),
}

pub(super) struct Page<'a> {
  pub matches: Vec<&'a SessionInfo>,
  pub index: Option<usize>,
  pub header: usize,
  pub capacity: usize,
  pub offset: usize,
}

impl Picker {
  pub(super) fn invalidate(&mut self) {
    self.next_draw = None;
  }

  /// Between input events and inventory updates only the ages change.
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

  pub(super) fn new(selected: Option<&SessionInfo>) -> Self {
    let mut picker = Self::default();
    picker.cursor.id = selected.map(|s| s.session_id.clone());
    picker
  }

  fn filter(&self) -> impl Fn(&&SessionInfo) -> bool + use<> {
    let query = self.search.text().trim().to_lowercase();
    move |session| {
      if query.is_empty() {
        return true;
      }
      let name = session.name.to_lowercase();
      let id = session.session_id.to_lowercase();
      query
        .split_whitespace()
        .all(|term| name.contains(term) || id.contains(term))
    }
  }

  fn target(&self, sessions: &[SessionInfo]) -> Option<Target> {
    let id = self.selected_id()?;
    sessions
      .iter()
      .find(|session| session.session_id == id)
      .filter(self.filter())
      .map(Target::from)
  }

  pub(super) fn page<'a>(&mut self, sessions: &'a [SessionInfo], height: u16) -> Page<'a> {
    let header = match height {
      0..=2 => 0,
      3..=4 => 1,
      _ => 2,
    };
    let capacity = usize::from(height).saturating_sub(header + 1).max(1);
    let matches: Vec<_> = sessions.iter().filter(self.filter()).collect();
    let index = matches
      .iter()
      .position(|session| Some(&session.session_id) == self.cursor.id.as_ref());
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

  fn choose(&mut self, page: &Page<'_>, index: usize) {
    if let Some(session) = page.matches.get(index) {
      self.cursor.id = Some(session.session_id.clone());
    }
  }

  fn navigate(&mut self, key: KeyCode, sessions: &[SessionInfo], height: u16) {
    let page = self.page(sessions, height);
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

  pub(crate) fn mouse(&mut self, mouse: MouseEvent, sessions: &[SessionInfo], size: (u16, u16)) {
    if mouse.column >= size.0 || mouse.row >= size.1 {
      return;
    }
    match mouse.kind {
      MouseEventKind::ScrollUp => self.navigate(KeyCode::Up, sessions, size.1),
      MouseEventKind::ScrollDown => self.navigate(KeyCode::Down, sessions, size.1),
      MouseEventKind::Down(MouseButton::Left) => {
        let page = self.page(sessions, size.1);
        if let Some(row) = usize::from(mouse.row).checked_sub(page.header)
          && row < page.capacity
        {
          self.choose(&page, page.offset + row);
        }
      }
      _ => {}
    }
  }

  fn refilter(&mut self, sessions: &[SessionInfo]) {
    if self.target(sessions).is_none() {
      self.cursor.id = sessions
        .iter()
        .find(self.filter())
        .map(|s| s.session_id.clone());
      self.cursor.offset = 0;
    }
  }

  pub(crate) fn paste(&mut self, text: &str, sessions: &[SessionInfo]) {
    if self.search.is_active() {
      let previous = self.search.text().to_owned();
      self.search.paste(text);
      if self.search.text() != previous {
        self.refilter(sessions);
      }
    }
  }

  fn clear_search(&mut self) {
    self.search = Prompt::default();
    if let Some(previous) = self.before_search.take() {
      self.cursor = previous;
    }
  }

  pub(super) fn renamed(&mut self, sessions: &[SessionInfo]) {
    // A local rename can remove the selected row from the results. Keep the
    // renamed session selected instead of jumping to a different match.
    if self.before_search.is_some() && self.target(sessions).is_none() {
      self.before_search = None;
      self.search = Prompt::default();
    }
  }

  pub(super) fn key(&mut self, key: KeyEvent, sessions: &[SessionInfo], height: u16) -> Action {
    let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
    let editing = self.search.is_active();
    if plain
      && (matches!(
        key.code,
        KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
      ) || !editing && matches!(key.code, KeyCode::Home | KeyCode::End))
    {
      self.navigate(key.code, sessions, height);
    } else if plain && key.code == KeyCode::Enter {
      return self.target(sessions).map_or(Action::Stay, Action::Open);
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
        _ if self.search.text() != previous => self.refilter(sessions),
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
        KeyCode::Esc | KeyCode::Char('q') => return Action::Close,
        KeyCode::Char(' ') => return Action::Actions(self.target(sessions)),
        KeyCode::Char('n' | '+') => return Action::New,
        KeyCode::Char('r') => return self.target(sessions).map_or(Action::Stay, Action::Rename),
        KeyCode::Char('x') => {
          return self
            .target(sessions)
            .map_or(Action::Stay, Action::Terminate);
        }
        _ => {}
      }
    }
    Action::Stay
  }
}
