use super::{Picker, Target};
use crate::app::picker::{Input, Row};
use crossterm::event::KeyEvent;
use ctmux_proto::SessionInfo;

pub(in crate::app) enum Action {
  Stay,
  Close,
  Actions(Option<Target>),
  Open(Target),
  New,
  Rename(Target),
  Terminate(Target),
}

impl Row for SessionInfo {
  fn id(&self) -> &str {
    &self.session_id
  }

  fn matches(&self, query: &str) -> bool {
    if query.is_empty() {
      return true;
    }
    let name = self.name.to_lowercase();
    let id = self.session_id.to_lowercase();
    query
      .split_whitespace()
      .all(|term| name.contains(term) || id.contains(term))
  }
}

impl Picker {
  pub(super) fn session_key(
    &mut self,
    key: KeyEvent,
    sessions: &[SessionInfo],
    height: u16,
  ) -> Action {
    let input = self.key(key, sessions, height);
    let target = || self.target(sessions).map(Target::from);
    match input {
      Input::Close => Action::Close,
      Input::Open => target().map_or(Action::Stay, Action::Open),
      Input::Shortcut(' ') => Action::Actions(target()),
      Input::Shortcut('n' | '+') => Action::New,
      Input::Shortcut('r') => target().map_or(Action::Stay, Action::Rename),
      Input::Shortcut('x') => target().map_or(Action::Stay, Action::Terminate),
      _ => Action::Stay,
    }
  }
}
