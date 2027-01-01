//! The guide describes existing controls. It never dispatches the actions it lists.
pub(super) struct Page {
  pub name: &'static str,
  pub hint: String,
  pub tip: &'static str,
  pub scope: String,
  pub columns: [Vec<Group>; 2],
}

pub(super) struct Group {
  pub title: &'static str,
  pub entries: Vec<(&'static str, &'static str)>,
}

fn group<const N: usize>(title: &'static str, entries: [(&'static str, &'static str); N]) -> Group {
  Group {
    title,
    entries: entries.into(),
  }
}

pub(super) fn workspace(prefix: &str) -> Page {
  Page {
    name: "Workspace",
    hint: format!("{prefix} d returns here"),
    tip: "Use these keys directly in the overview",
    scope: "Workspace".into(),
    columns: [
      vec![
        group(
          "Navigate",
          [
            ("↑ ↓", "Move between rows"),
            ("Tab", "Next host"),
            ("Shift+Tab", "Previous host"),
            ("PgUp / PgDn", "Move one page"),
            ("Home / End", "First or last row"),
            ("!", "Jump to the next alert"),
            ("Click", "Select a row"),
            ("Wheel", "Scroll through rows"),
          ],
        ),
        group(
          "Find a session",
          [
            ("/", "Search hosts and sessions"),
            ("↑ ↓", "Choose a match"),
            ("Enter", "Open the match"),
            ("Esc", "Clear search"),
          ],
        ),
      ],
      vec![
        group(
          "Sessions",
          [
            ("Enter", "Open selected session"),
            ("Space", "Host or session actions"),
            ("+", "New session on this host"),
            ("?", "Show shortcuts"),
            ("q / Esc", "Quit, keep sessions running"),
          ],
        ),
        group(
          "Hosts",
          [
            ("Enter", "Connect or retry a host"),
            ("Enter", "Fold or expand an open host"),
            ("r", "Refresh host details"),
          ],
        ),
        group(
          "Actions",
          [
            ("Type", "Filter by action name"),
            ("↑ ↓", "Select an action"),
            ("Enter", "Run selected action"),
            ("Esc", "Back"),
          ],
        ),
        group(
          "New session",
          [
            ("Enter", "Create with typed name"),
            ("Empty + Enter", "Use automatic name"),
            ("Esc", "Cancel"),
          ],
        ),
      ],
    ],
  }
}

pub(super) fn terminal(prefix: &str, in_workspace: bool) -> Page {
  let detach = if in_workspace {
    "Return to workspace"
  } else {
    "Detach and keep running"
  };
  Page {
    name: "Terminal",
    hint: format!("Commands after {prefix}"),
    tip: "Focus and resize arrows repeat for 500 ms",
    scope: format!("After {prefix}"),
    columns: [
      vec![
        group(
          "Sessions",
          [
            ("Space", "Pane and session actions"),
            ("s / w", "Browse sessions"),
            ("c", "New session"),
            ("n / p", "Next / previous session"),
            ("l / L", "Last session"),
            ("d", detach),
          ],
        ),
        group(
          "History",
          [
            ("[", "Open copy mode"),
            ("PgUp", "Open history one page back"),
            ("]", "Paste copied text"),
            ("A", "Browse archives"),
          ],
        ),
        group(
          "Session list · after s or w",
          [
            ("↑ ↓ / Enter", "Select / open session"),
            ("Space", "Session actions"),
            ("/", "Search by name or ID"),
            ("Tab / Esc", "Keep / clear search"),
            ("n / +", "Create session"),
            ("r", "Rename session"),
            ("x then y", "Terminate session"),
            ("Esc / q", "Leave session list"),
          ],
        ),
      ],
      vec![
        group(
          "Panes",
          [
            ("%", "Split right"),
            ("\"", "Split below"),
            ("← ↑ ↓ →", "Focus adjacent pane"),
            ("o / ;", "Next / last pane"),
            ("q then 1–9", "Pick a numbered pane"),
            ("P", "Browse and search panes"),
            ("z", "Toggle zoom"),
            ("{ / }", "Swap previous / next"),
            ("!", "Move to a new session"),
            ("Ctrl+Arrow", "Resize by one cell"),
            ("Alt+Arrow", "Resize by five cells"),
            ("x then y", "Terminate pane"),
          ],
        ),
        group(
          "Controls",
          [
            ("I", "Take or release input"),
            ("R", "Toggle resize control"),
            (":", "Open command prompt"),
            ("r", "Redraw screen"),
            ("?", "Show shortcuts"),
            ("Prefix again", "Send prefix to pane"),
            ("Esc", "Cancel prefix"),
          ],
        ),
      ],
    ],
  }
}

pub(super) fn copy_mode(prefix: &str) -> Page {
  Page {
    name: "Copy mode",
    hint: format!("Open with {prefix} ["),
    tip: "Use keys directly  ·  The prefix takes priority",
    scope: "Copy mode".into(),
    columns: [
      vec![
        group(
          "Move through history",
          [
            ("← ↑ ↓ →", "Move cursor"),
            ("h j k l", "Left, down, up, right"),
            ("PgUp / PgDn", "Move one page"),
            ("g / G", "First / last line"),
            ("Home / End", "Start / end of line"),
            ("0 / $", "Start / end of line"),
            ("Space", "Page down"),
            ("Alt+v / Ctrl+v", "Page up / down"),
            ("Alt+< / Alt+>", "First / last line"),
            ("Esc / q / Ctrl+c", "Leave copy mode"),
          ],
        ),
        group(
          "Select and copy",
          [
            ("v / Ctrl+Space", "Start selection"),
            ("Ctrl+g", "Clear selection"),
            ("y / Enter", "Copy selection"),
            ("Alt+w / Ctrl+w", "Copy selection"),
          ],
        ),
      ],
      vec![
        group(
          "Search history",
          [
            ("/", "Search forward"),
            ("?", "Search backward"),
            ("Ctrl+r / Ctrl+s", "Backward / forward"),
            ("Enter", "Find exact text"),
            ("n / N", "Repeat / reverse"),
            ("Esc", "Cancel search"),
          ],
        ),
        group(
          "Direct controls · no prefix",
          [
            ("Shift+PgUp", "Open history a page back"),
            ("Wheel", "Scroll history"),
            ("Shift+wheel", "Bypass app scrolling"),
            ("Drag text", "Select text"),
            ("Click", "Clear selection"),
            ("Drag divider", "Resize live panes"),
            ("Esc", "Stop resizing"),
          ],
        ),
      ],
    ],
  }
}

pub(super) fn commands(prefix: &str) -> Page {
  Page {
    name: "Commands",
    hint: format!("Type after {prefix} :"),
    tip: "Tab completes  ·  Enter runs  ·  Esc cancels",
    scope: format!("Type after {prefix} :"),
    columns: [
      vec![
        group(
          "Pane layout",
          [
            ("split-window", "-h right, -v below"),
            ("select-pane", "-L|-R|-U|-D or -t N"),
            ("last-pane", "Focus last pane"),
            ("display-panes", "Show pane numbers"),
            ("resize-pane", "-L|-R|-U|-D [N] or -Z"),
            ("swap-pane", "-U|-D [-d]"),
            ("move-pane", "-L|-R|-U|-D [SESSION:]N"),
            ("break-pane", "Move [-d] [-n NAME]"),
            ("list-panes", "Browse panes, folders and IDs"),
            ("float-pane", "[LEFT TOP W H] in %"),
            ("detach-pane", "Hide a running pane"),
            ("dock-pane", "Restore [PANE] to grid"),
            ("close-pane", "Close with undo"),
            ("undo-close", "Restore within 60s"),
            ("kill-pane", "Confirm termination"),
          ],
        ),
        group(
          "History",
          [
            ("copy-mode", "Open history [-u]"),
            ("paste-buffer", "Paste copied text"),
          ],
        ),
      ],
      vec![
        group(
          "Sessions",
          [
            ("new-session", "Create [-s NAME]"),
            ("switch-client", "-n|-p|-l or -t NAME"),
            ("list-sessions", "Browse sessions"),
            ("rename-session", "[-t SESSION] NAME"),
            ("kill-session", "Confirm [-t SESSION]"),
          ],
        ),
        group(
          "Sharing",
          [
            ("take-input", "Request or reclaim"),
            ("release-input", "Give up input"),
            ("allow-input", "Grant a request"),
            ("decline-input", "Refuse a request"),
            ("cancel-input", "Withdraw your request"),
            ("take-resize", "Take resize control"),
            ("release-resize", "Yield resize control"),
          ],
        ),
        group(
          "Client",
          [
            ("refresh-client", "Redraw screen"),
            ("detach-client", "Leave session running"),
            ("list-keys", "Show shortcuts"),
          ],
        ),
      ],
    ],
  }
}
