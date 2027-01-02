//! Single-row hints and focused terminal metadata. No requests on redraw.
use super::App;
use crate::{
  pane::Pane,
  render::{column, fit},
  workspace::{directory, focus_line},
};
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct ShellSummary {
  pub cwd: String,
  pub program: String,
}

impl App<'_> {
  pub(super) fn prefix_status(&self) -> String {
    let width = usize::from(self.size.0);
    let mut line = if self.workspace_host.is_none() && width >= 45 {
      format!(" {} | PREFIX", self.connection_status())
    } else if width < 22 {
      return fit(" Space Actions", width);
    } else {
      " PREFIX".to_owned()
    };
    let back = if self.workspace_host.is_some() {
      "d Workspace"
    } else {
      "d Detach"
    };
    let writable = !self.read_only && self.panes.get(&self.focused).is_some_and(|p| p.connected);
    let multiple = self
      .view
      .as_ref()
      .is_some_and(|view| view.terminals.len() > 1 || !view.layout.detached().is_empty());
    for hint in [
      "Space Actions",
      back,
      "s Sessions",
      if multiple { "P Panes" } else { "" },
      "? Help",
      if writable { "% Split" } else { "" },
      if writable { "z Zoom" } else { "" },
      if self.read_only { "" } else { "c New" },
      "[ Copy",
      "Esc Cancel",
    ] {
      if !hint.is_empty() && line.len() + 2 + hint.len() <= width {
        line.push_str("  ");
        line.push_str(hint);
      }
    }
    line
  }

  /// Read both labels from the same focused attachment. In particular, never
  /// substitute the client's own working directory for a remote or WSL pane.
  pub(super) fn shell_summary(&self) -> ShellSummary {
    let Some(pane) = self.panes.get(&self.focused).filter(|pane| pane.connected) else {
      return ShellSummary::default();
    };
    let shell = pane.control.state().shell_state_cache().snapshot();
    let cwd = shell.displayed_cwd().unwrap_or_default().to_owned();
    let mut program = String::new();
    if let Some(status) = shell.program_status
      && let Some(record) = status.primary()
    {
      let name = status
        .app_for(record)
        .or(record.id.as_deref())
        .unwrap_or("program");
      program = format!("{name} {}", record.label());
    }
    ShellSummary { cwd, program }
  }

  pub(super) fn session_status(&self) -> String {
    let width = usize::from(self.size.0);
    let name = self
      .view
      .as_ref()
      .map_or("no session", |view| view.session_name.as_str());
    let index = self.pane_number();
    let pane = self.panes.get(&self.focused);
    let input = !self.read_only
      && pane.is_some_and(|pane| pane.control.state().leases().input.owned_by_client);
    let ShellSummary { cwd, program } = self.shell_summary();
    let program = if program.is_empty() {
      String::new()
    } else {
      format!(" | {}", fit(&program, width / 3))
    };
    let prefix = &self.prefix.label;
    let connection = self.connection_status();
    let zoom = self
      .view
      .as_ref()
      .is_some_and(|view| view.zoomed_terminal_id.is_some());
    if let Some(host) = &self.workspace_host {
      let mut status = String::new();
      if connection != "connected" || width >= 65 && input {
        status.push_str(" | ");
        status.push_str(connection);
      } else if !input {
        status.push_str(" | view only");
      }
      if let (Some(view), Some(index)) = (&self.view, index)
        && view.panes.len() > 1
      {
        let _ = write!(status, " | pane {index}/{}", view.panes.len());
      }
      if zoom {
        status.push_str(" | ZOOM");
      }
      if let Some(state) = pane.and_then(Pane::history_state) {
        status.push_str(" | history ");
        status.push_str(state);
      }
      status.push_str(&program);
      return focus_line(self.size.0, host, name, &status, &cwd, prefix);
    }

    let connection = if width >= 104 || pane.and_then(Pane::history_state).is_some() {
      self.connection_history_status()
    } else if zoom {
      format!("{connection} | ZOOM")
    } else {
      connection.to_owned()
    };
    let mut state = String::new();
    if let Some(index) = index
      && (width >= 54 || self.view.as_ref().is_some_and(|view| view.panes.len() > 1))
    {
      let _ = write!(state, " pane {index}");
    }
    state.push_str(&program);
    if pane.is_some() && (!input || width >= 64) {
      state.push_str(if input { " | input" } else { " | view only" });
    }
    if pane.is_some() && (width >= 104 || (width >= 74 && cwd.is_empty())) {
      let owner = self
        .panes
        .values()
        .any(|p| p.connected && p.control.state().leases().layout.owned_by_client);
      state.push_str(if owner {
        " | resize owner"
      } else {
        " | shared size"
      });
    }
    self.direct_line(&connection, name, &state, &cwd)
  }

  fn direct_line(&self, connection: &str, name: &str, state: &str, cwd: &str) -> String {
    let width = usize::from(self.size.0);
    let mut left = format!(" {connection} | ");
    let available = width.saturating_sub(left.width() + state.width());
    let prefix = &self.prefix.label;
    let full = format!(" | {prefix} Space Actions ");
    let brief = format!(" | {prefix} Space ");
    // Leave room for the session and a recognizable tail of a reported
    // directory before expanding the shortcut into a full description.
    let session_width = name.width() + if width >= 104 { 11 } else { 3 };
    let label_width = self.host_label().width() + session_width;
    let folder_width = if cwd.is_empty() {
      0
    } else {
      3 + cwd.width().min(11)
    };
    let mut hint = if available >= full.width() + label_width.clamp(16, 32) + folder_width {
      full
    } else if available >= brief.width() + 17 {
      brief
    } else {
      String::new()
    };
    if width >= 150 && !self.sessions.is_empty() {
      hint = format!(
        " | {}/{} sessions{hint}",
        self.session_index() + 1,
        self.sessions.len()
      );
    }
    let end = width.saturating_sub(hint.width());
    let room = available.saturating_sub(hint.width());
    let host = fit(
      self.host_label(),
      room.saturating_sub(session_width).max(room / 3),
    );
    let label = if width >= 104 {
      format!("{host} / ctmux [{name}]")
    } else {
      format!("{host} / {name}")
    };
    left.push_str(&fit(&label, room));
    left.push_str(state);
    let spare = end.saturating_sub(left.width());
    if !cwd.is_empty() && spare >= 7 {
      left.push_str(" | ");
      left.push_str(&directory(cwd, spare - 3));
    }
    fit(&(column(&left, end) + &hint), width)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::input::parse_prefix;
  use std::path::PathBuf;

  #[test]
  fn direct_status_keeps_identity_and_permissions_before_optional_hints() {
    let mut app = App::new(PathBuf::new(), true, parse_prefix("Alt+x").unwrap());
    let line =
      |app: &App<'_>| app.direct_line("connected", "项目", " | view only", "/work/dev/界面");
    for columns in 0..=160 {
      app.size.0 = columns;
      assert!(line(&app).width() <= usize::from(columns));
      assert!(app.prefix_status().width() <= usize::from(columns));
    }
    app.size.0 = 45;
    let compact = line(&app);
    assert!(compact.contains("local / 项目 | view only"), "{compact}");
    app.size.0 = 80;
    let full = line(&app);
    assert!(
      full.contains("界面") && full.contains("Alt+x Space Actions"),
      "{full}"
    );
    assert!(!app.session_status().contains("pane 0"));
    assert!(app.prefix_status().contains("Space Actions"));
    assert!(!app.prefix_status().contains("Split"));
  }
}
