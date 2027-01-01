use super::{
  feed::{Host, State},
  model::Activity,
  overview::{Mode, Overview, Row, Target},
};
use crate::{
  app::SessionDialog,
  render::{Frame, column, fit},
};
use ctl_core::presence::display_label;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const HEADING: &str = "\x1b[1;36m";
const MUTED: &str = "\x1b[2m";
const SELECTED: &str = "\x1b[7m";
const WARNING: &str = "\x1b[1;33m";

pub(crate) fn directory(path: &str, width: usize) -> String {
  let path = display_label(path);
  if path.width() <= width {
    return column(&path, width);
  }
  // Prefer a complete trailing path component on Unix and Windows.
  let mut start = path.len();
  let mut used = 1;
  for (i, ch) in path.char_indices().rev() {
    used += ch.width().unwrap_or(0);
    if used > width {
      break;
    }
    start = i;
  }
  let suffix = &path[start..];
  let suffix = suffix
    .trim_end_matches(['/', '\\'])
    .find(['/', '\\'])
    .map_or(suffix, |i| &suffix[i..]);
  column(&format!("…{suffix}"), width)
}

fn session_line(host: &Host, row: &Row, id: &str, width: usize) -> String {
  let session = &host.inventory.sessions[id];
  let marker = row.activity.marker();
  let cells = width.saturating_sub(5);
  if width < 33 {
    return format!(" {marker} {}  {}", session.name, row.label);
  }
  let name_width = (cells / 3).min(36);
  let name = column(&session.name, name_width);
  if width < 58 {
    return format!("   {marker} {name}  {}", row.label);
  }
  let remaining = cells - name_width - 4;
  let cwd_width = (remaining / 2).min(remaining.saturating_sub(20));
  let cwd = directory(&session.details.cwd, cwd_width);
  format!("   {marker} {name}  {cwd}  {}", row.label)
}

fn host_line(host: &Host, collapsed: bool, width: usize) -> String {
  let count = host.inventory.sessions.len();
  let marker = if !host.ready() || collapsed {
    '▸'
  } else {
    '▾'
  };
  let title = fit(&host.name, (width / 2).max(10));
  let suffix = match &host.state {
    State::Saved => "Enter to connect".into(),
    State::Failed(error) => format!("retry · {error}"),
    State::Snapshot => format!("{count} · r to refresh"),
    State::Live if count == 0 => "No sessions · + New".into(),
    State::Live => format!("{count}"),
  };
  format!(" {marker} {title}  {suffix}")
}

impl Overview {
  pub fn frame(&self, hosts: &[Host], rows: &[Row]) -> Frame {
    if let Mode::Shortcuts(guide) = &self.mode {
      return guide.frame(self.size);
    }
    let (columns, height) = self.size;
    let width = usize::from(columns);
    let mut frame = Frame::new(columns, height);
    let header = self.header_height();
    self.header(&mut frame, hosts, rows);
    if rows.is_empty() {
      frame.styled_text(0, u16::try_from(header).unwrap(), "  No matches", MUTED);
    }
    for (line, row) in rows
      .iter()
      .skip(self.offset)
      .take(self.page_size())
      .enumerate()
    {
      let host = &hosts[row.target.host];
      let selected = self.selected.as_ref() == Some(&row.target);
      let (text, style) = if let Some(id) = &row.target.session {
        let style = match row.activity {
          Activity::Blocked => WARNING,
          Activity::Error => "\x1b[1;31m",
          Activity::Done => "\x1b[32m",
          Activity::Working => "\x1b[36m",
          Activity::Unknown | Activity::Idle => "",
        };
        (session_line(host, row, id, width), style)
      } else {
        let collapsed = self.query().is_empty() && self.collapsed.contains(&row.target.host);
        let style = if matches!(host.state, State::Failed(_)) {
          WARNING
        } else {
          HEADING
        };
        (host_line(host, collapsed, width), style)
      };
      let y = u16::try_from(header + line).expect("visible row");
      frame.styled_text(
        0,
        y,
        &fit(&text, width),
        if selected { SELECTED } else { style },
      );
    }
    if height > 1 || self.prompt.is_active() && height > 0 {
      match self.mode {
        Mode::Shortcuts(_) => unreachable!("full-screen dialog"),
        Mode::Rename(..) | Mode::Terminate(..) => {}
        Mode::Browse | Mode::Actions(_) | Mode::Saving => {
          let text = self.notice.clone().unwrap_or_else(|| self.hints(hosts));
          frame.text(0, height - 1, &fit(&text, width), true);
        }
        Mode::Search => frame.labeled_prompt(" / Search", &self.prompt),
        Mode::Name(host) => {
          let label = if width >= 50 {
            format!(
              " New on {} (blank for auto)",
              fit(&hosts[host].name, width / 3)
            )
          } else {
            " New".into()
          };
          frame.labeled_prompt(&label, &self.prompt);
        }
      }
    }
    match &self.mode {
      Mode::Actions(actions) => actions.menu.draw(&mut frame, self.size),
      Mode::Rename(host, target) => SessionDialog::Name(
        Some(target),
        &self.prompt,
        self.notice.as_deref(),
      )
      .draw(&mut frame, self.size, &hosts[*host].name),
      Mode::Terminate(host, target) => {
        SessionDialog::Terminate(target).draw(&mut frame, self.size, &hosts[*host].name);
      }
      _ => {}
    }
    frame
  }

  fn header(&self, frame: &mut Frame, hosts: &[Host], rows: &[Row]) {
    let header = self.header_height();
    let width = usize::from(self.size.0);
    if header != 0 {
      let count = hosts
        .iter()
        .map(|host| host.inventory.sessions.len())
        .sum::<usize>();
      let attention = hosts
        .iter()
        .flat_map(|host| host.inventory.sessions.values())
        .filter(|session| session.activity().0.attention())
        .count();
      let title = if width >= 50 {
        " ctmux   Workspace"
      } else {
        " ctmux"
      };
      let mut summary = format!("{count} session{}", if count == 1 { "" } else { "s" });
      if attention > 0 {
        let plural = if attention == 1 { "" } else { "s" };
        summary = format!("{attention} alert{plural}  ! Next   {summary}");
      }
      let pad = width.saturating_sub(title.len() + summary.len() + 1);
      let text = format!("{title}{}{summary}", " ".repeat(pad.max(1)));
      frame.styled_text(0, 0, &fit(&text, width), "\x1b[1m");
    }
    if header > 1 {
      let line = if self.offset > 0 {
        let name = &hosts[rows[self.offset].target.host].name;
        let progress = format!(
          " ↑ {name} · {}–{} / {} ",
          self.offset + 1,
          (self.offset + self.page_size()).min(rows.len()),
          rows.len()
        );
        format!(
          "{progress}{}",
          "─".repeat(width.saturating_sub(progress.width()))
        )
      } else {
        "─".repeat(width)
      };
      frame.styled_text(0, 1, &fit(&line, width), MUTED);
    }
  }

  fn hints(&self, hosts: &[Host]) -> String {
    let action = match &self.selected {
      Some(Target {
        host,
        session: None,
      }) => match hosts[*host].state {
        State::Saved => "Connect",
        State::Failed(_) => "Retry",
        _ if hosts[*host].inventory.sessions.is_empty() => "New",
        _ if self.collapsed.contains(host) => "Expand",
        _ => "Fold",
      },
      _ => "Open",
    };
    // Choose whole hints using the actual action (Connect is longer than New).
    let width = usize::from(self.size.0);
    [
      format!(
        " ↑↓ Move  Tab Host  Enter {action}  Space Actions  / Search  + New  r Refresh  ? Shortcuts  q Quit"
      ),
      format!(" ↑↓ Move  Enter {action}  Space Actions  / Search  + New  ? Shortcuts  q Quit"),
      format!(" ↵ {action}  Space Actions  / Find  + New  ? Help  q Quit"),
      format!(" ↵ {action}  Space Actions  / Find  ? Help"),
      format!(" ↵ {action}  Space Actions  ? Help"),
      format!(" ↵ {action}  Space  ?"),
      format!(" ? Help  ↵ {action}"),
    ]
    .into_iter()
    .find(|text| text.width() <= width)
    .unwrap_or_else(|| " ? Help".into())
  }
}

/// Keep the workspace return key visible even on a narrow terminal. The
/// optional directory uses the remaining space after identity and warnings.
pub(crate) fn focus_line(
  width: u16,
  host: &str,
  name: &str,
  status: &str,
  cwd: &str,
  prefix: &str,
) -> String {
  let width = usize::from(width);
  // Shorten hints before clipping a pane number, zoom or permission state.
  // Reserve a recognizable session label and the end of the project path.
  let identity = (host.width() + name.width() + 4).clamp(12, 24);
  let folder = if cwd.is_empty() {
    0
  } else {
    2 + cwd.width().min(9)
  };
  let budget = width.saturating_sub(identity + status.width() + folder);
  let back = [
    format!(" {prefix} Space Actions   {prefix} ? Shortcuts   {prefix} d Workspace "),
    format!(" {prefix} Space   {prefix} ? Shortcuts   {prefix} d Workspace "),
    format!(" {prefix} Space Actions   {prefix} d Workspace "),
    format!(" {prefix} Space   {prefix} d Workspace "),
    format!(" {prefix} d Workspace "),
  ]
  .into_iter()
  .find(|hint| hint.width() <= budget)
  .unwrap_or_else(|| format!(" {prefix} d "));
  let left = width.saturating_sub(back.width());
  let room = left.saturating_sub(status.width()).max(left.min(12));
  let host = fit(host, room.saturating_sub(name.width() + 4).max(room / 3));
  let label = fit(&format!(" {host} / {name}"), room);
  let mut line = format!("{label}{status}");
  let spare = left.saturating_sub(line.width());
  if !cwd.is_empty() && spare >= 7 {
    line.push_str("  ");
    line.push_str(&directory(cwd, spare - 2));
  }
  fit(&format!("{}{back}", column(&line, left)), width)
}
