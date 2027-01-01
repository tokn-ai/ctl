use self::Choice::Terminal;
use super::{
  App, Overlay,
  sessions::{Action as SessionAction, Target},
};
use crate::{
  Result,
  actions::Action,
  menu::{Menu, Outcome},
  transport::Transport,
};
use crossterm::event::Event;
use ctmux_proto::{LeaseKind, SplitAxis};
use std::fmt::Write;

#[derive(Clone, Copy)]
pub(super) enum Choice {
  Terminal(Action),
  Open,
  Rename,
  Terminate,
  New,
}

pub(super) struct Actions {
  pub menu: Menu<Choice>,
  target: Option<Target>,
  pane: Option<String>,
}

impl App<'_> {
  pub(super) fn host_label(&self) -> &str {
    self
      .workspace_host
      .as_deref()
      .unwrap_or_else(|| self.transport.map_or("local", Transport::label))
  }

  pub(super) fn open_picker_actions(&mut self, target: Option<Target>) {
    let host = self.host_label();
    let context = target
      .as_ref()
      .map_or_else(|| host.to_owned(), |t| format!("{host} / {}", t.name));
    let mut menu = Menu::new(context);
    if let Some(target) = &target {
      menu.add("Open session", "Enter", Choice::Open);
      if !self.read_only {
        menu.add("Rename session", "r", Choice::Rename);
      }
      let mut details = target.details(host);
      if let Some(info) = self.sessions.iter().find(|s| s.session_id == target.id) {
        let size = &info.terminal_size;
        details.push(("Size", format!("{}×{}", size.columns, size.rows)));
      }
      menu.details(details);
    } else if self.read_only {
      return;
    }
    if !self.read_only {
      menu.add("New session", "n", Choice::New);
      if target.is_some() {
        menu.destructive("Terminate session", "x", Choice::Terminate);
      }
    }
    self.action_menu = Some(Box::new(Actions {
      menu,
      target,
      pane: None,
    }));
  }

  pub(super) async fn open_terminal_actions(&mut self) -> Result<()> {
    self.release_mouse().await?;
    let host = self.host_label();
    let target = self
      .view
      .as_ref()
      .filter(|_| self.ended.is_none())
      .map(|v| Target {
        id: v.session_id.clone(),
        name: v.session_name.clone(),
      });
    let mut context = host.to_owned();
    if let Some(target) = &target {
      let _ = write!(context, " / {}", target.name);
    }
    if let Some(index) = self.pane_number() {
      let _ = write!(context, " · pane {index}");
    }
    let mut menu = Menu::new(context);
    let key = |keys: &str| format!("{} {keys}", self.prefix.label);
    let pane = self.panes.get(&self.focused);
    let live = pane.is_some_and(|p| p.connected && p.ended.is_none());
    let writable = !self.read_only && target.is_some();
    if writable {
      menu.add("Rename session", key("s r"), Choice::Rename);
    }
    if writable && live {
      menu.add(
        "Split right",
        key("%"),
        Terminal(Action::Split(SplitAxis::Horizontal)),
      );
      menu.add(
        "Split below",
        key("\""),
        Terminal(Action::Split(SplitAxis::Vertical)),
      );
      let zoom = if self
        .view
        .as_ref()
        .is_some_and(|view| view.zoomed_terminal_id.is_some())
      {
        "Unzoom pane"
      } else {
        "Zoom pane"
      };
      menu.add(zoom, key("z"), Terminal(Action::ToggleZoom));
    }
    if self
      .view
      .as_ref()
      .is_some_and(|view| !view.terminals.is_empty())
    {
      menu.add("Browse panes", key("P"), Terminal(Action::Panes));
    }
    menu.add("Browse sessions", key("s"), Terminal(Action::Sessions));
    if !self.read_only {
      menu.add("New session", key("s n"), Choice::New);
    }
    if let Some(target) = &target {
      let mut details = target.details(host);
      if let Some(view) = &self.view {
        details.push(("Panes", view.panes.len().to_string()));
      }
      let shell = self.shell_summary();
      if !shell.cwd.is_empty() {
        details.push(("Folder", shell.cwd));
      }
      if !shell.program.is_empty() {
        details.push(("Activity", shell.program));
      }
      details.push(("Status", self.connection_history_status()));
      menu.details(details);
    }
    if pane.is_some() {
      self.add_pane_actions(&mut menu, writable && live);
    }
    menu.add("Command prompt", key(":"), Terminal(Action::CommandPrompt));
    menu.add("Keyboard shortcuts", key("?"), Terminal(Action::Help));
    let detach = if self.workspace_host.is_some() {
      "Detach to workspace"
    } else {
      "Detach"
    };
    menu.add(detach, key("d"), Terminal(Action::Detach));
    if writable {
      if live {
        menu.destructive("Terminate pane", key("x"), Terminal(Action::KillPane));
      }
      menu.destructive("Terminate session", key("s x"), Choice::Terminate);
    }
    self.action_menu = Some(Box::new(Actions {
      menu,
      target,
      pane: Some(self.focused.clone()),
    }));
    Ok(())
  }

  fn add_pane_actions(&self, menu: &mut Menu<Choice>, writable: bool) {
    let key = |keys: &str| format!("{} {keys}", self.prefix.label);
    menu.add(
      "Copy mode",
      key("["),
      Terminal(Action::History { page_back: false }),
    );
    if self.view.as_ref().is_some_and(|view| view.panes.len() > 1) {
      menu.add(
        "Show pane numbers",
        key("q"),
        Terminal(Action::DisplayPanes),
      );
      menu.add("Next pane", key("o"), Terminal(Action::NextPane));
    }
    if writable {
      menu.add(
        "Toggle input control",
        key("I"),
        Terminal(Action::ToggleLease(LeaseKind::Input)),
      );
      menu.add(
        "Toggle resize control",
        key("R"),
        Terminal(Action::ToggleLease(LeaseKind::Layout)),
      );
    }
  }

  pub(super) async fn action_event(&mut self, event: &Event) -> Result<bool> {
    let Some(mut actions) = self.action_menu.take() else {
      return Ok(false);
    };
    let choice = match actions.menu.event(event, self.size) {
      Outcome::Stay => {
        self.action_menu = Some(actions);
        return Ok(false);
      }
      Outcome::Close => return Ok(false),
      Outcome::Run(choice) => choice,
    };
    // No keyboard or mouse input changes focus behind a menu, but a daemon
    // update can remove a pane or move it to another session.
    if let Some(pane) = actions.pane.as_deref() {
      if self.focused != pane
        || actions.target.as_ref().is_some_and(|t| {
          self
            .view
            .as_ref()
            .is_none_or(|view| view.session_id != t.id)
        })
      {
        return Err("The focused pane changed. Reopen actions.".into());
      }
    } else if !matches!(self.overlay, Overlay::Sessions(_)) {
      return Err("The session list changed. Reopen actions.".into());
    }
    let target = || actions.target.ok_or("Select a session first");
    let action = match choice {
      Choice::Terminal(action) => return self.execute(action).await,
      Choice::Open => SessionAction::Open(target()?),
      Choice::Rename => SessionAction::Rename(target()?),
      Choice::Terminate => SessionAction::Terminate(target()?),
      Choice::New => SessionAction::New,
    };
    self.session_action(action).await
  }
}
