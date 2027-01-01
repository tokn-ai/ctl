use super::{
  feed::{Host, State},
  model::Activity,
};
use crate::{
  app::{SessionEdit, SessionTarget},
  input::Prefix,
  prompt::{Event as Edit, Prompt},
  shortcuts::Guide,
};
use crossterm::event::{
  Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ctmux_proto::SplitAxis;
use std::collections::BTreeSet;

#[path = "actions.rs"]
mod actions;

/// A host index is stable for this invocation. Daemon IDs are only meaningful
/// inside that host and names can change while the cursor is on a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Target {
  pub host: usize,
  pub session: Option<String>,
}

pub(super) struct Row {
  pub target: Target,
  pub activity: Activity,
  pub label: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
  Quit,
  Connect(usize),
  Open(usize, String),
  New(usize, Option<String>),
  Split(usize, String, SplitAxis),
  Edit(usize, SessionTarget, SessionEdit),
}

pub(super) enum Mode {
  Browse,
  Search,
  Name(usize),
  Actions(Box<actions::Actions>),
  Rename(usize, SessionTarget),
  Terminate(usize, SessionTarget),
  Saving,
  Shortcuts(Box<Guide>),
}

pub(super) struct Overview {
  pub prefix: Prefix,
  pub selected: Option<Target>,
  pub offset: usize,
  pub size: (u16, u16),
  pub mode: Mode,
  pub prompt: Prompt,
  pub collapsed: BTreeSet<usize>,
  pub notice: Option<String>,
}

impl Overview {
  pub fn new(prefix: Prefix) -> Self {
    Self {
      prefix,
      selected: None,
      offset: 0,
      size: (0, 0),
      mode: Mode::Browse,
      prompt: Prompt::default(),
      collapsed: BTreeSet::new(),
      notice: None,
    }
  }

  pub fn query(&self) -> &str {
    if matches!(self.mode, Mode::Search) {
      self.prompt.text()
    } else {
      ""
    }
  }

  pub fn rows(&self, hosts: &[Host]) -> Vec<Row> {
    self.collect_rows(hosts, false)
  }

  fn collect_rows(&self, hosts: &[Host], include_collapsed: bool) -> Vec<Row> {
    let query = self.query().to_lowercase();
    let mut rows = Vec::new();
    for (host, source) in hosts.iter().enumerate() {
      let all = query.is_empty() || source.name.to_lowercase().contains(&query);
      let start = rows.len();
      rows.push(Row {
        target: Target {
          host,
          session: None,
        },
        activity: Activity::Unknown,
        label: String::new(),
      });
      if !include_collapsed && query.is_empty() && self.collapsed.contains(&host) {
        continue;
      }
      for (id, session) in &source.inventory.sessions {
        let (activity, label) = session.activity();
        if all
          || [&session.name, &session.details.cwd, &label]
            .iter()
            .any(|field| field.to_lowercase().contains(&query))
        {
          rows.push(Row {
            target: Target {
              host,
              session: Some(id.clone()),
            },
            activity,
            label,
          });
        }
      }
      if !all && rows.len() == start + 1 {
        rows.pop();
      } else {
        rows[start + 1..].sort_by_cached_key(|row| {
          let id = row.target.session.as_ref().expect("session row");
          source.inventory.sessions[id].name.to_lowercase()
        });
      }
    }
    rows
  }

  fn next_alert(&mut self, hosts: &[Host]) {
    let rows = self.collect_rows(hosts, true);
    let start = rows
      .iter()
      .position(|row| self.selected.as_ref() == Some(&row.target))
      .map_or(0, |i| i + 1);
    let next = rows[start..]
      .iter()
      .chain(&rows[..start])
      .find(|row| row.activity.attention());
    if let Some(row) = next {
      self.collapsed.remove(&row.target.host);
      self.selected = Some(row.target.clone());
    } else {
      self.notice = Some(" No sessions need attention".into());
    }
  }

  pub fn header_height(&self) -> usize {
    match self.size.1 {
      0..=2 => 0,
      3..=6 => 1,
      _ => 2,
    }
  }

  pub fn page_size(&self) -> usize {
    usize::from(self.size.1)
      .saturating_sub(self.header_height() + 1)
      .max(1)
  }

  fn select(&mut self, rows: &[Row], index: usize) {
    self.selected = rows.get(index).map(|row| row.target.clone());
    let height = self.page_size();
    self.offset = self
      .offset
      .min(rows.len().saturating_sub(height))
      .min(index);
    self.offset = self.offset.max((index + 1).saturating_sub(height));
  }

  pub fn sync(&mut self, rows: &[Row]) -> usize {
    let current = self.selected.as_ref();
    let index = rows
      .iter()
      .position(|row| Some(&row.target) == current)
      .or_else(|| {
        // If a live session disappeared, land on its host. Never silently
        // redirect Enter to the next session occupying the same row.
        let current = current.filter(|_| !matches!(self.mode, Mode::Search))?;
        rows.iter().position(|row| row.target.host == current.host)
      })
      .unwrap_or_else(|| {
        rows
          .iter()
          .position(|row| row.target.session.is_some())
          .unwrap_or(0)
      });
    self.select(rows, index);
    index
  }

  pub fn select_host(&mut self, host: usize) {
    self.collapsed.remove(&host);
    self.selected = Some(Target {
      host,
      session: None,
    });
  }

  fn name(&mut self, host: usize) {
    self.prompt.open_text("");
    self.mode = Mode::Name(host);
  }

  fn activate(&mut self, hosts: &[Host]) -> Option<Action> {
    let target = self.selected.clone()?;
    self.mode = Mode::Browse;
    let host = target.host;
    if let Some(id) = target.session {
      self.collapsed.remove(&host);
      return Some(Action::Open(host, id));
    }
    if !hosts[host].ready() {
      return Some(Action::Connect(host));
    }
    if hosts[host].inventory.sessions.is_empty() {
      self.name(host);
    } else if !self.collapsed.remove(&host) {
      self.collapsed.insert(host);
    }
    None
  }

  fn navigate(&mut self, rows: &[Row], index: usize, code: KeyCode) -> bool {
    let last = rows.len().saturating_sub(1);
    let next = match code {
      KeyCode::Up => index.saturating_sub(1),
      KeyCode::Down => (index + 1).min(last),
      KeyCode::PageUp => index.saturating_sub(self.page_size()),
      KeyCode::PageDown => (index + self.page_size()).min(last),
      KeyCode::Home => 0,
      KeyCode::End => last,
      KeyCode::Tab => rows
        .iter()
        .enumerate()
        .skip(index + 1)
        .find(|(_, row)| row.target.session.is_none())
        .map_or(0, |(i, _)| i),
      KeyCode::BackTab => rows
        .iter()
        .take(index)
        .rposition(|row| row.target.session.is_none())
        .or_else(|| rows.iter().rposition(|row| row.target.session.is_none()))
        .unwrap_or(0),
      _ => return false,
    };
    self.select(rows, next);
    true
  }

  pub fn event(&mut self, hosts: &mut [Host], event: Event) -> Option<Action> {
    if let Event::Resize(columns, rows) = event {
      self.size = (columns, rows);
      return None;
    }
    if matches!(
      self.mode,
      Mode::Actions(_) | Mode::Rename(..) | Mode::Terminate(..) | Mode::Saving
    ) {
      return self.action_event(hosts, &event);
    }
    if let Mode::Shortcuts(guide) = &mut self.mode {
      if guide.event(&event, self.size) {
        self.mode = Mode::Browse;
      }
      return None;
    }
    match event {
      Event::Key(key) if key.kind != KeyEventKind::Release => return self.key(hosts, key),
      Event::Paste(text) if !matches!(self.mode, Mode::Browse) => self.prompt.paste(&text),
      Event::Mouse(mouse) if !matches!(self.mode, Mode::Name(_)) => {
        let rows = self.rows(hosts);
        let index = self.sync(&rows);
        match mouse.kind {
          MouseEventKind::ScrollUp => {
            self.navigate(&rows, index, KeyCode::Up);
          }
          MouseEventKind::ScrollDown => {
            self.navigate(&rows, index, KeyCode::Down);
          }
          MouseEventKind::Down(MouseButton::Left) => {
            let line = usize::from(mouse.row).checked_sub(self.header_height())?;
            if line < self.page_size() && self.offset + line < rows.len() {
              self.select(&rows, self.offset + line);
            }
          }
          _ => {}
        }
      }
      _ => {}
    }
    None
  }

  fn key(&mut self, hosts: &mut [Host], key: KeyEvent) -> Option<Action> {
    self.notice = None;
    if let Mode::Name(host) = self.mode {
      match self.prompt.key(key) {
        Edit::Submit(text) => {
          self.mode = Mode::Browse;
          let name = text.trim();
          return Some(Action::New(
            host,
            (!name.is_empty()).then(|| name.to_owned()),
          ));
        }
        Edit::Closed => self.mode = Mode::Browse,
        Edit::Stay => {}
      }
      return None;
    }
    let rows = self.rows(hosts);
    let index = self.sync(&rows);
    let search = matches!(self.mode, Mode::Search);
    if key.modifiers.is_empty()
      && (!search
        || matches!(
          key.code,
          KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown | KeyCode::Tab
        ))
      && self.navigate(&rows, index, key.code)
    {
      return None;
    }
    if search {
      match self.prompt.key(key) {
        Edit::Closed => self.mode = Mode::Browse,
        Edit::Submit(_) if self.selected.is_some() => return self.activate(hosts),
        Edit::Submit(query) => self.prompt.open_text(&query),
        Edit::Stay => {}
      }
      return None;
    }
    if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
      return Some(Action::Quit);
    }
    if key.modifiers == KeyModifiers::SHIFT && key.code == KeyCode::BackTab {
      self.navigate(&rows, index, KeyCode::BackTab);
      return None;
    }
    if !key.modifiers.is_empty() && key.modifiers != KeyModifiers::SHIFT {
      return None;
    }
    match key.code {
      KeyCode::Char('q') | KeyCode::Esc => return Some(Action::Quit),
      KeyCode::Char('?') => {
        self.mode = Mode::Shortcuts(Box::new(Guide::workspace(&self.prefix.label)));
      }
      KeyCode::Char('/') => {
        self.prompt.open_text("");
        self.mode = Mode::Search;
        self.selected = None;
      }
      KeyCode::Enter => return self.activate(hosts),
      KeyCode::Char(' ') => self.open_actions(hosts),
      KeyCode::Char('!') => self.next_alert(hosts),
      KeyCode::Char('+') => self.name(self.selected.as_ref()?.host),
      KeyCode::Char('r') => return self.refresh(hosts, self.selected.as_ref()?.host),
      _ => {}
    }
    None
  }

  fn refresh(&mut self, hosts: &mut [Host], host: usize) -> Option<Action> {
    match hosts[host].state {
      State::Live => {
        for session in hosts[host].inventory.sessions.values_mut() {
          session.checked = None;
        }
      }
      State::Saved => self.notice = Some(" Press Enter to connect to this host".into()),
      State::Failed(_) | State::Snapshot => return Some(Action::Connect(host)),
    }
    None
  }
}
