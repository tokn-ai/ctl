use super::{
  Action, Edit, Event, Guide, Host, KeyCode, KeyEventKind, Mode, Overview, SessionEdit,
  SessionTarget, State,
};
use crate::{
  menu::{Menu, Outcome},
  workspace::EditResult,
};
use ctmux_client::ClientError;
use ctmux_proto::{ErrorCode, SplitAxis};

#[derive(Clone, Copy)]
pub(in crate::workspace) enum Choice {
  Connect,
  Fold,
  New,
  Refresh,
  Open,
  Split(SplitAxis),
  Rename,
  Terminate,
  NextAlert,
  Shortcuts,
}

pub(in crate::workspace) struct Actions {
  pub menu: Menu<Choice>,
  host: usize,
  session: Option<SessionTarget>,
}

impl Overview {
  pub(super) fn open_actions(&mut self, hosts: &[Host]) {
    let Some(selected) = &self.selected else {
      return;
    };
    let index = selected.host;
    let host = &hosts[index];
    let mut context = host.name.clone();
    let session = selected.session.as_ref().and_then(|id| {
      let session = host.inventory.sessions.get(id)?;
      context.push_str(" / ");
      context.push_str(&session.name);
      Some(SessionTarget {
        id: id.clone(),
        name: session.name.clone(),
      })
    });
    let mut menu = Menu::new(context);
    if let Some(target) = &session {
      let row = &host.inventory.sessions[&target.id];
      menu.add("Open session", "Enter", Choice::Open);
      menu.add("Rename session", "", Choice::Rename);
      menu.add(
        "Open and split right",
        "",
        Choice::Split(SplitAxis::Horizontal),
      );
      menu.add(
        "Open and split below",
        "",
        Choice::Split(SplitAxis::Vertical),
      );
      let mut details = target.details(&host.name);
      details.push(("Panes", row.panes.len().to_string()));
      if !row.details.cwd.is_empty() {
        details.push(("Folder", row.details.cwd.clone()));
      }
      let (_, activity) = row.activity();
      if !activity.is_empty() {
        details.push(("Activity", activity));
      }
      menu.details(details);
    } else if !host.ready() {
      let label = if matches!(host.state, State::Failed(_)) {
        "Retry connection"
      } else {
        "Connect to host"
      };
      menu.add(label, "Enter", Choice::Connect);
    } else if !host.inventory.sessions.is_empty() {
      let label = if self.collapsed.contains(&index) {
        "Expand host"
      } else {
        "Fold host"
      };
      menu.add(label, "Enter", Choice::Fold);
    }
    menu.add("New session on this host", "+", Choice::New);
    if host.ready() {
      menu.add("Refresh host details", "r", Choice::Refresh);
    }
    menu.add("Jump to next alert", "!", Choice::NextAlert);
    menu.add("Keyboard shortcuts", "?", Choice::Shortcuts);
    if session.is_some() {
      menu.destructive("Terminate session", "", Choice::Terminate);
    }
    self.mode = Mode::Actions(Box::new(Actions {
      menu,
      host: index,
      session,
    }));
  }

  pub(super) fn action_event(&mut self, hosts: &mut [Host], event: &Event) -> Option<Action> {
    match &mut self.mode {
      Mode::Actions(actions) => {
        let choice = match actions.menu.event(event, self.size) {
          Outcome::Stay => return None,
          Outcome::Close => {
            self.mode = Mode::Browse;
            return None;
          }
          Outcome::Run(choice) => choice,
        };
        let index = actions.host;
        let target = actions.session.take();
        self.mode = Mode::Browse;
        if let Some(target) = &target
          && !hosts[index].inventory.sessions.contains_key(&target.id)
        {
          self.notice = Some(" Selected session no longer exists".into());
          return None;
        }
        match choice {
          Choice::Connect => return Some(Action::Connect(index)),
          Choice::Fold => {
            // Do not dispatch Enter: a host that just became empty would
            // start a new session instead of folding.
            if !self.collapsed.remove(&index) {
              self.collapsed.insert(index);
            }
          }
          Choice::New => self.name(index),
          Choice::Refresh => return self.refresh(hosts, index),
          Choice::NextAlert => self.next_alert(hosts),
          Choice::Shortcuts => {
            self.mode = Mode::Shortcuts(Box::new(Guide::workspace(&self.prefix.label)));
          }
          Choice::Open => return Some(Action::Open(index, target?.id)),
          Choice::Split(axis) => return Some(Action::Split(index, target?.id, axis)),
          Choice::Rename => {
            let target = target?;
            self.prompt.open_text(&target.name);
            self.mode = Mode::Rename(index, target);
          }
          Choice::Terminate => self.mode = Mode::Terminate(index, target?),
        }
      }
      Mode::Rename(index, target) => match event {
        Event::Paste(text) => {
          self.notice = None;
          self.prompt.paste(text);
        }
        Event::Key(key) if key.kind != KeyEventKind::Release => {
          self.notice = None;
          match self.prompt.key(*key) {
            Edit::Closed => self.mode = Mode::Browse,
            Edit::Submit(name) => {
              if let Err(message) = SessionTarget::validate_name(&name) {
                self.notice = Some(message.into());
                self.prompt.open_text(&name);
                return None;
              }
              let (index, target) = (*index, target.clone());
              return self.save(hosts, index, target, SessionEdit::Rename(name));
            }
            Edit::Stay => {}
          }
        }
        _ => {}
      },
      Mode::Terminate(index, target) => {
        if let Event::Key(key) = event
          && key.kind == KeyEventKind::Press
        {
          if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
            let (index, target) = (*index, target.clone());
            return self.save(hosts, index, target, SessionEdit::Terminate);
          }
          self.mode = Mode::Browse;
        }
      }
      Mode::Saving => {}
      _ => unreachable!("action dialog required"),
    }
    None
  }

  fn save(
    &mut self,
    hosts: &[Host],
    index: usize,
    target: SessionTarget,
    edit: SessionEdit,
  ) -> Option<Action> {
    let host = &hosts[index];
    if !host.ready() || !host.inventory.sessions.contains_key(&target.id) {
      self.mode = Mode::Browse;
      self.notice = Some(" Selected session no longer exists".into());
      return None;
    }
    let verb = match edit {
      SessionEdit::Rename(_) => "Renaming",
      SessionEdit::Terminate => "Terminating",
    };
    self.notice = Some(format!(" {verb} {} on {}…", target.name, host.name));
    self.mode = Mode::Saving;
    Some(Action::Edit(index, target, edit))
  }

  pub(in crate::workspace) fn finish_edit(
    &mut self,
    hosts: &mut [Host],
    (index, target, edit, result): EditResult,
  ) {
    let host = &mut hosts[index];
    self.mode = Mode::Browse;
    if let Err(error) = result {
      // Only a definite rejection is safe to correct in place. A timeout
      // may mean the daemon committed an edit whose response was lost.
      if let SessionEdit::Rename(name) = &edit
        && host.inventory.sessions.contains_key(&target.id)
        && matches!(
          error.downcast_ref::<ClientError>(),
          Some(ClientError::Server {
            code: ErrorCode::SessionAlreadyExists,
            ..
          })
        )
      {
        self.notice = Some("Name already in use on this host".into());
        self.prompt.open_text(name);
        self.mode = Mode::Rename(index, target);
        return;
      }
      self.notice = Some(format!(" {} · {error}", host.name));
      return;
    }
    // Snapshot-only hosts don't send a follow-up event. Live feeds may have
    // already applied a newer rename while this operation was pending.
    self.notice = Some(match edit {
      SessionEdit::Rename(name) => {
        if let Some(row) = host.inventory.sessions.get_mut(&target.id)
          && row.name == target.name
        {
          row.name.clone_from(&name);
        }
        format!(" Renamed {} to {name}", target.name)
      }
      SessionEdit::Terminate => {
        host.inventory.sessions.remove(&target.id);
        format!(" Terminated {}", target.name)
      }
    });
  }
}
