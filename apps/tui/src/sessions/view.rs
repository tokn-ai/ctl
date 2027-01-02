use super::{App, NameEntry, NoticeKind, Overlay, Prompt, Target, age, short_id};
use crate::app::picker::Page;
use crate::render::{Frame, column, fit};
use ctmux_proto::SessionInfo;
use tokio::time::Instant;
use unicode_width::UnicodeWidthStr;

const TITLE: &str = "\x1b[1;36m";
const MUTED: &str = "\x1b[2m";
const SELECTED: &str = "\x1b[7m";
const WARNING: &str = "\x1b[1;33m";

/// Use the same column boundaries for every row. On a narrow terminal the
/// name and the current-session marker have priority over optional metadata.
struct Columns {
  name: usize,
  size: usize,
  id: usize,
  created: usize,
}

impl Columns {
  fn new(width: usize) -> Self {
    let size = if width >= 72 { 13 } else { 0 };
    let id = if width >= 34 { 11 } else { 0 };
    let created = if width >= 50 { 10 } else { 0 };
    Self {
      name: width.saturating_sub(size + id + created),
      size,
      id,
      created,
    }
  }

  fn line(&self, name: &str, size: &str, id: &str, created: &str) -> String {
    column(name, self.name)
      + &column(size, self.size)
      + &column(id, self.id)
      + &column(created, self.created)
  }

  fn row(&self, session: &SessionInfo, selected: bool, current: bool) -> String {
    let marker = if selected { " > " } else { "   " };
    let badge = if !current {
      ""
    } else if self.name >= 21 {
      " [current]"
    } else {
      " *"
    };
    let name = fit(
      &session.name,
      self.name.saturating_sub(marker.len() + badge.len() + 1),
    );
    let size = &session.terminal_size;
    self.line(
      &format!("{marker}{name}{badge}"),
      &format!("{}×{}", size.columns, size.rows),
      short_id(&session.session_id),
      &format!("{} ago", age(session.created_at_ms)),
    )
  }
}

fn title(
  host: &str,
  page: &Page<'_, SessionInfo>,
  total: usize,
  search: &Prompt,
  read_only: bool,
  width: usize,
) -> String {
  let count = page.matches.len();
  let query = search.text().trim();
  let position = if count > page.capacity {
    format!(
      "{}–{} / {count}",
      page.offset + 1,
      page.offset + page.capacity
    )
  } else if query.is_empty() {
    format!("{total} running")
  } else {
    format!("{count} of {total}")
  };
  let status = if read_only && width < position.width() + 24 {
    "Read only".into()
  } else if read_only {
    format!("Read only   {position}")
  } else {
    position
  };
  let retained = !search.is_active() && !query.is_empty();
  let label = if retained && width < status.width() + 24 {
    format!(" / {query}")
  } else if retained {
    format!(" Sessions   / {query}   ·   {host}")
  } else if width < status.width() + 18 {
    " Sessions".into()
  } else {
    format!(" Sessions — {host}")
  };
  if status.width() + 12 > width {
    return fit(if read_only { " Read only" } else { &label }, width);
  }
  let left = width - status.width() - 3;
  format!("{}  {status}", column(&label, left))
}

impl Page<'_, SessionInfo> {
  fn hints(&self, width: usize, read_only: bool, attached: bool, filtered: bool) -> String {
    let back = if filtered {
      "Clear"
    } else if attached {
      "Back"
    } else {
      "Quit"
    };
    if self.matches.is_empty() {
      let new = if read_only {
        ""
      } else {
        "  n New  Space Actions"
      };
      return fit(&format!(" Esc {back}{new}"), width);
    }
    let actions = if read_only {
      ""
    } else {
      "  n New  r Rename  x Terminate"
    };
    [
      format!(" ↑↓ Move  PgUp/PgDn Page  Home/End Jump  Enter Open  Space Actions  / Search{actions}  Esc {back}"),
      format!(" ↑↓ Move  Enter Open  Space Actions  / Search{actions}  Esc {back}"),
      format!(" Enter Open  Space Actions  / Search{actions}  Esc {back}"),
      format!(" Enter Open  Space Actions  / Search  Esc {back}"),
      format!(" ↵ Open  Space Actions  / Find  Esc {back}"),
      format!(" ↑↓ Move  Enter Open  / Search  Esc {back}"),
      format!(" ↵ Open  / Find  Esc {back}"),
      " ↵ Open  / Find  Esc".into(),
      " ↵ Open  / Find".into(),
    ]
    .into_iter()
    .find(|line| line.width() <= width)
    .unwrap_or_else(|| " / Find".into())
  }

  fn draw(&self, frame: &mut Frame, width: usize, active: Option<&str>, muted: bool) {
    let layout = Columns::new(width);
    if self.header > 1 {
      let labels = layout.line("   session", "terminal", "id", "created");
      frame.styled_text(0, 1, &labels, MUTED);
    }
    for (line, session) in self
      .matches
      .iter()
      .skip(self.offset)
      .take(self.capacity)
      .enumerate()
    {
      let selected = !muted && self.index == Some(self.offset + line);
      let current = active == Some(session.session_id.as_str());
      let style = if muted {
        MUTED
      } else if selected {
        SELECTED
      } else if current {
        TITLE
      } else {
        ""
      };
      let y = u16::try_from(self.header + line).expect("visible row");
      frame.styled_text(0, y, &layout.row(session, selected, current), style);
    }
  }
}

fn target_title(action: &str, target: &Target, width: usize) -> String {
  let id = short_id(&target.id);
  let suffix = format!(" ({id})");
  let space = width.saturating_sub(action.width() + suffix.width() + 3);
  if space < 2 {
    return format!(" {action} {id}");
  }
  let name = fit(&target.name, space);
  format!(" {action} {name}{suffix}")
}

fn confirm(frame: &mut Frame, target: &Target, width: usize, height: u16) {
  let action = if width >= 43 {
    "Terminate session"
  } else {
    "End"
  };
  let title = target_title(action, target, width);
  frame.styled_text(0, 0, &fit(&format!("{title}?"), width), WARNING);
  if height > 2 {
    let warning = if width >= 60 {
      " This stops ALL panes and disconnects every attached client."
    } else if width >= 30 {
      " Stops ALL panes for everyone."
    } else {
      " Stops ALL panes."
    };
    frame.styled_text(0, 1, &fit(warning, width), WARNING);
  }
  if height > 1 {
    let hint = if width >= 46 {
      " y Confirm termination   Any other key cancels"
    } else if width >= 24 {
      " y Terminate  Esc Cancel"
    } else {
      " y End  Esc Back"
    };
    frame.text(0, height - 1, &fit(hint, width), true);
  }
}

fn secondary(frame: &mut Frame, width: usize, row: u16, hint: &str, warning: Option<&str>) {
  let style = if warning.is_some() { WARNING } else { MUTED };
  let text = format!(" {}", warning.unwrap_or(hint));
  frame.styled_text(0, row, &fit(&text, width), style);
}

fn search_hint(width: usize) -> &'static str {
  [
    "↑↓ Move   Enter Open   Tab Keep results   Esc Clear",
    "Enter Open  Tab Keep  Esc Clear",
    "↵ Open  Tab Keep  Esc",
    "↵ Open  Tab Keep",
  ]
  .into_iter()
  .find(|hint| hint.width() < width)
  .unwrap_or("Tab Keep  Esc")
}

pub(crate) enum SessionDialog<'a> {
  Name(Option<&'a Target>, &'a Prompt, Option<&'a str>),
  Terminate(&'a Target),
}

impl SessionDialog<'_> {
  pub(crate) fn draw(&self, frame: &mut Frame, (columns, rows): (u16, u16), host: &str) {
    let columns = if columns >= 26 && rows >= 8 {
      (columns - 2).min(62)
    } else {
      columns
    };
    let height = rows.min(4);
    let width = usize::from(columns);
    let mut panel = Frame::new(columns, height);
    match self {
      Self::Name(target, input, notice) => {
        let title = target.map_or_else(
          || " New session name (blank = automatic)".into(),
          |target| target_title("Rename", target, width),
        );
        panel.styled_text(0, 0, &fit(&title, width), TITLE);
        if height >= 3 {
          secondary(
            &mut panel,
            width,
            height - 2,
            "Enter Save   Esc Cancel",
            *notice,
          );
        }
        panel.labeled_prompt(" Name", input);
      }
      Self::Terminate(target) => confirm(&mut panel, target, width, height),
    }
    if height == 4 {
      let row = if matches!(self, Self::Name(..)) { 1 } else { 2 };
      panel.text(0, row, &fit(&format!(" Host   {host}"), width), false);
    }
    frame.popup(&panel);
  }
}

impl NameEntry {
  fn frame(
    &mut self,
    (columns, height): (u16, u16),
    sessions: &[SessionInfo],
    active: Option<&str>,
    notice: Option<&str>,
  ) -> Frame {
    let width = usize::from(columns);
    let mut frame = Frame::new(columns, height);
    if height >= 5
      && let Some(picker) = &mut self.picker
    {
      picker
        .page(sessions, height)
        .draw(&mut frame, width, active, true);
    }
    let title = self.target.as_ref().map_or_else(
      || " New session name (blank = automatic)".into(),
      |target| target_title("Rename", target, width),
    );
    frame.styled_text(0, 0, &fit(&title, width), TITLE);
    if height > 2 || notice.is_some() {
      let hint = if width >= 24 {
        "Enter Save   Esc Cancel"
      } else {
        "↵ Save  Esc Back"
      };
      secondary(&mut frame, width, u16::from(height > 2), hint, notice);
    }
    frame.command_prompt(&self.input);
    frame
  }
}

impl App<'_> {
  pub(in crate::app) fn draw_session_dialog(&self, frame: &mut Frame) {
    let dialog = match &self.overlay {
      Overlay::SessionName(entry) if entry.picker.is_none() => {
        let notice = (self.notice_kind == NoticeKind::Action
          && Instant::now() < self.message_until)
          .then_some(self.message.as_str());
        SessionDialog::Name(entry.target.as_ref(), &entry.input, notice)
      }
      Overlay::KillSession {
        target,
        picker: None,
      } => SessionDialog::Terminate(target),
      _ => return,
    };
    dialog.draw(frame, self.size, self.host_label());
  }

  pub(in crate::app) fn session_frame(&mut self) -> Option<Frame> {
    let (columns, height) = self.size;
    let width = usize::from(columns);
    let active = self.view.as_ref().map(|view| view.session_id.as_str());
    let notice = (self.notice_kind == NoticeKind::Action && Instant::now() < self.message_until)
      .then_some(self.message.as_str());
    let picker = match &mut self.overlay {
      Overlay::Sessions(picker) => picker,
      Overlay::KillSession {
        target,
        picker: Some(_),
      } => {
        let mut frame = Frame::new(columns, height);
        confirm(&mut frame, target, width, height);
        return Some(frame);
      }
      Overlay::SessionName(entry) if entry.picker.is_some() => {
        return Some(entry.frame(self.size, &self.sessions, active, notice));
      }
      _ => return None,
    };
    let mut frame = Frame::new(columns, height);
    let host = self
      .workspace_host
      .as_deref()
      .unwrap_or_else(|| self.transport.map_or("local", crate::Transport::label));
    let page = picker.page(&self.sessions, height);
    let editing = picker.search.is_active();
    let filtered = !picker.search.text().is_empty();
    if page.header > 0 {
      let label = title(
        host,
        &page,
        self.sessions.len(),
        &picker.search,
        self.read_only,
        width,
      );
      frame.styled_text(0, 0, &label, TITLE);
    }
    page.draw(&mut frame, width, active, false);
    if page.matches.is_empty() {
      let empty = if !self.sessions.is_empty() {
        " No matches. Esc clears the search."
      } else if self.read_only || editing {
        " No running sessions."
      } else {
        " No running sessions. Press n to create one."
      };
      let y = u16::try_from(page.header).expect("bounded header");
      frame.styled_text(0, y, &fit(empty, width), MUTED);
    }
    let warning = notice.or_else(|| {
      (!page.matches.is_empty() && page.index.is_none())
        .then_some("Selected session unavailable — arrows choose another")
    });
    if editing {
      if page.header > 0 {
        secondary(
          &mut frame,
          width,
          u16::from(height >= 5),
          search_hint(width),
          warning,
        );
      }
      let label = if width < 24 { " Find" } else { " / Search" };
      frame.labeled_prompt(label, &picker.search);
    } else if height > 1 {
      let line = warning.map_or_else(
        || {
          page.hints(
            width,
            self.read_only,
            active.is_some() && self.ended.is_none(),
            filtered,
          )
        },
        |warning| fit(&format!(" {warning}"), width),
      );
      frame.text(0, height - 1, &line, true);
    }
    Some(frame)
  }
}
