//! The pane switcher observes the current view and its existing attachments.
//! Filtering and moving the highlight never change focus or request a lease.
use super::{
  App, Overlay,
  picker::{Input, Picker, Row},
};
use crate::{
  Result,
  menu::{Menu, Outcome},
  pane::Pane,
  prompt::PaneCommand,
  render::Frame,
  workspace::pane_details,
};
use crossterm::event::{Event, KeyEventKind};
use ctmux_proto::{TerminalInfo, ViewInfo};
use std::collections::BTreeMap;

#[path = "pane_list/view.rs"]
mod view;
use view::Layout;

pub(super) struct PaneList {
  pub(super) picker: Picker,
  view_id: String,
  actions: Option<Menu<Choice>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
  Tiled,
  Floating,
  Detached,
}

impl Placement {
  fn label(self) -> &'static str {
    match self {
      Self::Tiled => "tiled",
      Self::Floating => "floating",
      Self::Detached => "detached",
    }
  }
}

#[derive(Clone, Copy)]
enum Choice {
  Focus,
  Dock(Placement),
}

struct Entry<'a> {
  number: usize,
  terminal: &'a TerminalInfo,
  placement: Placement,
  folder: String,
  marker: char,
  activity: String,
  zoomed: bool,
}

impl Row for Entry<'_> {
  fn id(&self) -> &str {
    &self.terminal.terminal_id
  }

  fn matches(&self, query: &str) -> bool {
    if query.is_empty() {
      return true;
    }
    let text = format!(
      "{} {} {} {} {} {}",
      self.terminal.name,
      self.id(),
      self.placement.label(),
      self.folder,
      self.activity,
      if self.zoomed { "zoomed" } else { "" }
    )
    .to_lowercase();
    query.split_whitespace().all(|word| {
      if let Some(number) = word
        .strip_prefix('#')
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
      {
        number.is_empty() || number.parse() == Ok(self.number)
      } else {
        text.contains(word)
      }
    })
  }
}

impl Entry<'_> {
  fn actions(&self, read_only: bool) -> Menu<Choice> {
    let mut menu = Menu::new(format!("Pane {} / {}", self.number, self.terminal.name));
    if self.placement != Placement::Detached {
      menu.add("Focus pane", "Enter", Choice::Focus);
    }
    if !read_only && self.placement != Placement::Tiled {
      menu.add("Dock pane for everyone", "", Choice::Dock(self.placement));
    }
    let size = &self.terminal.terminal_size;
    let mut fields = vec![
      ("Pane", self.terminal.name.clone()),
      ("ID", self.id().into()),
      ("Layout", self.placement.label().into()),
      ("Size", format!("{}×{}", size.columns, size.rows)),
    ];
    if !self.folder.is_empty() {
      fields.push(("Folder", self.folder.clone()));
    }
    if !self.activity.is_empty() {
      fields.push(("Activity", self.activity.clone()));
    }
    menu.add_details("View pane details", fields);
    menu
  }
}

fn entries<'a>(view: &'a ViewInfo, panes: &BTreeMap<String, Pane>) -> Vec<Entry<'a>> {
  // Keep the daemon's member numbers, including detached terminals which
  // have neither a geometry nor a local shell-state cache.
  let placements: BTreeMap<_, _> = view
    .layout
    .detached()
    .iter()
    .map(|id| (id, Placement::Detached))
    .chain(
      view
        .layout
        .floating()
        .iter()
        .map(|pane| (&pane.terminal_id, Placement::Floating)),
    )
    .collect();
  view
    .terminals
    .iter()
    .enumerate()
    .map(|(index, terminal)| {
      let id = &terminal.terminal_id;
      let placement = placements.get(id).copied().unwrap_or(Placement::Tiled);
      let (folder, marker, activity) = match panes.get(id) {
        _ if placement == Placement::Detached => (String::new(), '·', String::new()),
        Some(pane) if pane.ended.is_some() => (String::new(), '·', "exited".into()),
        Some(pane) if pane.connected => {
          pane_details(&pane.control.state().shell_state_cache().snapshot())
        }
        Some(_) => (String::new(), '·', "disconnected".into()),
        None => (String::new(), '·', "connecting".into()),
      };
      Entry {
        number: index + 1,
        terminal,
        placement,
        folder,
        marker,
        activity,
        zoomed: view.zoomed_terminal_id.as_ref() == Some(id),
      }
    })
    .collect()
}

impl PaneList {
  fn event(
    &mut self,
    event: &Event,
    rows: &[Entry<'_>],
    size: (u16, u16),
    read_only: bool,
  ) -> Outcome<Choice> {
    if let Some(actions) = &mut self.actions {
      return match actions.event(event, size) {
        Outcome::Close => {
          self.actions = None;
          Outcome::Stay
        }
        result => result,
      };
    }
    let layout = Layout::new(size, rows.len());
    match event {
      Event::Mouse(mouse) => {
        if let Some(mouse) = layout.local_mouse(*mouse) {
          self
            .picker
            .mouse(mouse, rows, (layout.width, layout.list_height));
        }
      }
      Event::Paste(text) => self.picker.paste(text, rows),
      Event::Key(key) if key.kind != KeyEventKind::Release => {
        match self.picker.key(*key, rows, layout.list_height) {
          Input::Close => return Outcome::Close,
          input @ (Input::Open | Input::Shortcut(' ')) if key.kind == KeyEventKind::Press => {
            if let Some(entry) = self.picker.target(rows) {
              if matches!(input, Input::Open) && entry.placement != Placement::Detached {
                return Outcome::Run(Choice::Focus);
              }
              self.actions = Some(entry.actions(read_only));
            }
          }
          _ => {}
        }
      }
      _ => {}
    }
    Outcome::Stay
  }
}

impl App<'_> {
  pub(super) async fn open_pane_list(&mut self) -> Result<()> {
    self.release_mouse().await?;
    let view = self.view.as_ref().ok_or("No session to browse")?;
    let selected = view
      .terminals
      .iter()
      .find(|t| t.terminal_id == self.focused)
      .or_else(|| view.terminals.first());
    self.overlay = Overlay::PaneList(Box::new(PaneList {
      picker: Picker::new(selected.map(|t| t.terminal_id.as_str())),
      view_id: view.view_id.clone(),
      actions: None,
    }));
    Ok(())
  }

  pub(super) async fn pane_list_event(&mut self, event: &Event) -> Result<()> {
    let Overlay::PaneList(list) = &mut self.overlay else {
      return Ok(());
    };
    let Some(view) = self.view.as_ref().filter(|v| v.view_id == list.view_id) else {
      self.overlay = Overlay::None;
      return Err("The session changed. Reopen the pane list.".into());
    };
    let rows = entries(view, &self.panes);
    let choice = match list.event(event, &rows, self.size, self.read_only) {
      Outcome::Close => {
        self.overlay = Overlay::None;
        return Ok(());
      }
      Outcome::Stay => return Ok(()),
      Outcome::Run(choice) => choice,
    };
    // While the menu was open the daemon could have removed or reparented
    // this terminal. Never use its old number to select a replacement.
    list.actions = None;
    let Some(target) = list.picker.target(&rows) else {
      return Ok(());
    };
    let id = target.id().to_owned();
    self.overlay = Overlay::None;
    match choice {
      Choice::Focus if target.placement != Placement::Detached => {
        self.select_pane(id).await?;
      }
      Choice::Dock(original) if !self.read_only && original == target.placement => {
        self.edit_pane(PaneCommand::Dock(Some(id))).await?;
      }
      _ => return Err("The pane layout changed. Reopen the pane list.".into()),
    }
    Ok(())
  }

  pub(super) fn draw_pane_list(&mut self, frame: &mut Frame) {
    if let Overlay::PaneList(list) = &mut self.overlay
      && let Some(view) = self.view.as_ref().filter(|v| v.view_id == list.view_id)
    {
      list.draw(
        frame,
        self.size,
        view,
        &entries(view, &self.panes),
        &self.focused,
        self.read_only,
      );
    }
  }
}

#[cfg(test)]
#[path = "pane_list/tests.rs"]
mod tests;
