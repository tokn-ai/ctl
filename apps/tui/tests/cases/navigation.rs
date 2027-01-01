use crate::support::{Result, Screen, TestDaemon, Tui};
use ctmux_proto::{
  ClientMessage, PaneGeometry, ServerMessage, SessionInfo, SessionStatus, SplitAxis, TerminalSize,
  ViewInfo,
};
use std::time::Duration;
use tokio::time::{Instant, sleep};

const COLUMNS: u16 = 120;
const ROWS: u16 = 25;

fn canvas() -> TerminalSize {
  TerminalSize {
    columns: COLUMNS,
    rows: ROWS - 1,
    ..TerminalSize::default()
  }
}

fn footer(screen: &Screen) -> &str {
  screen.rows.last().map_or("", String::as_str).trim_end()
}

async fn view(daemon: &TestDaemon, session: &str) -> Result<ViewInfo> {
  match daemon
    .request(ClientMessage::GetView {
      session: session.into(),
    })
    .await?
  {
    ServerMessage::ViewSnapshot { view } => Ok(view),
    response => Err(format!("expected navigation view, received {response:?}").into()),
  }
}

async fn split_session(daemon: &TestDaemon, name: &str) -> Result<(String, ViewInfo)> {
  let session = daemon.create_echo_session(name, "first", canvas()).await?;
  let first = view(daemon, &session).await?.terminals[0]
    .terminal_id
    .clone();
  let split = daemon
    .split_echo(&first, SplitAxis::Horizontal, "second", canvas())
    .await?;
  Ok((session, split))
}

async fn prefix(tui: &mut Tui, key: &[u8]) -> Result<()> {
  tui.send(b"\x02")?;
  tui
    .wait_screen("navigation prefix table is active", |screen| {
      footer(screen).contains("PREFIX")
    })
    .await?;
  tui.send(key)
}

async fn command(tui: &mut Tui, text: &str) -> Result<()> {
  tui.send(format!("\x02:{text}").as_bytes())?;
  let prompt = format!(":{text}");
  tui
    .wait_screen("navigation command is ready to submit", |screen| {
      footer(screen) == prompt
    })
    .await?;
  tui.send(b"\r")
}

async fn input(tui: &mut Tui, tag: &str, marker: &str) -> Result<()> {
  let ready = format!("{tag}:ready");
  tui
    .wait_screen("selected navigation shell owns live input", |screen| {
      screen.contains(&ready)
        && footer(screen).starts_with(" connected |")
        && footer(screen).contains(" | input |")
    })
    .await?;
  input_response(tui, tag, marker).await
}

async fn input_response(tui: &mut Tui, tag: &str, marker: &str) -> Result<()> {
  tui.send(format!("{marker}\r").as_bytes())?;
  let expected = format!("{tag}:{marker}");
  tui
    .wait_screen("navigation routes input to the selected shell", |screen| {
      screen.contains(&expected)
    })
    .await?;
  Ok(())
}

async fn detach(tui: &mut Tui) -> Result<()> {
  command(tui, "detach-client").await?;
  assert!(tui.wait_exit().await?.success());
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_actions_filter_locally_and_rename_without_switching_panes() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let id = daemon
    .create_echo_session("work", "first", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &id, COLUMNS, ROWS).await?;
  input(&mut tui, "first", "spaces still work").await?;
  let before = view(&daemon, &id).await?;
  tui.send(b"\x02")?;
  tui
    .wait_screen("prefix advertises actions", |s| {
      footer(s).contains("Space Actions") && footer(s).contains("s Sessions")
    })
    .await?;
  tui.send(b" ")?;
  tui
    .wait_screen("terminal menu shows configured bindings", |s| {
      s.contains("Rename session") && s.contains("Ctrl+b %") && s.contains("Type to filter")
    })
    .await?;
  tui.send(b"\x1b[200~ReNaMe\n\x1b[201~")?;
  tui
    .wait_screen("pasted newline only filters", |s| {
      s.cursor_visible && s.contains("Filter:ReNaMe") && !s.contains("Split right")
    })
    .await?;
  tui.resize(44, 9)?;
  tui
    .wait_screen("compact menu retains the action and status", |s| {
      s.columns == 44 && s.contains("› Rename session") && footer(s).contains("connected")
    })
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen(
      "rename is prefilled and pinned to the active session",
      |s| s.contains("Name:work") && s.contains(&id[..8]),
    )
    .await?;
  tui.send(b"\x15after-menu\r")?;
  tui
    .wait_screen("rename returns to the same terminal", |s| {
      footer(s).contains("after-menu") && !s.contains("Enter Save")
    })
    .await?;
  tui.resize(COLUMNS, ROWS)?;
  input(&mut tui, "first", "after-menu").await?;
  let after = view(&daemon, &id).await?;
  assert_eq!(after.session_name, "after-menu");
  assert_eq!(after.session_id, before.session_id);
  assert_eq!(
    after.terminals[0].terminal_id,
    before.terminals[0].terminal_id
  );
  tui.send(b"\x02 terminate session\r")?;
  tui
    .wait_screen("session termination needs explicit confirmation", |s| {
      s.contains("Terminate session after-menu") && s.contains("ALL panes")
    })
    .await?;
  tui.send(b"\x1b[200~y\n\x1b[201~\x1b")?;
  tui
    .wait_screen("escape cancels the action", |s| !s.contains("ALL panes"))
    .await?;
  input(&mut tui, "first", "still-running").await?;
  assert!(!tui.screen().contains("first:ReNaMe"));
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

fn pane_rows(screen: &Screen, pane: &PaneGeometry) -> Vec<String> {
  screen.rows[usize::from(pane.top)..usize::from(pane.top + pane.rows)]
    .iter()
    .map(|row| {
      row
        .chars()
        .skip(usize::from(pane.left))
        .take(usize::from(pane.columns))
        .collect()
    })
    .collect()
}

fn labels_visible(screen: &Screen, snapshot: &ViewInfo) -> bool {
  snapshot.panes.iter().enumerate().all(|(index, pane)| {
    let label = (index + 1).to_string();
    pane_rows(screen, pane)
      .iter()
      .any(|row| row.contains(&label))
  })
}

async fn remove_session(daemon: &TestDaemon, session: &str) -> Result<()> {
  let terminal_id = view(daemon, session).await?.terminals[0]
    .terminal_id
    .clone();
  assert!(matches!(
    daemon
      .request(ClientMessage::KillTerminal { terminal_id })
      .await?,
    ServerMessage::Success
  ));
  let deadline = Instant::now() + Duration::from_secs(5);
  loop {
    let ServerMessage::SessionList { sessions } =
      daemon.request(ClientMessage::ListSessions).await?
    else {
      return Err("expected navigation session list".into());
    };
    if !sessions
      .iter()
      .any(|info| info.session_id == session && info.status == SessionStatus::Running)
    {
      return Ok(());
    }
    if Instant::now() >= deadline {
      return Err(format!("removed navigation session remains live: {sessions:?}").into());
    }
    sleep(Duration::from_millis(10)).await;
  }
}

async fn ordered_sessions(daemon: &TestDaemon) -> Result<Vec<SessionInfo>> {
  let ServerMessage::SessionList { mut sessions } =
    daemon.request(ClientMessage::ListSessions).await?
  else {
    return Err("expected navigation session list".into());
  };
  sessions.sort_by_key(|session| (session.created_at_ms, session.session_id.clone()));
  Ok(sessions)
}

async fn wait_session_removed(daemon: &TestDaemon, session_id: &str) -> Result<Vec<SessionInfo>> {
  let deadline = Instant::now() + Duration::from_secs(5);
  loop {
    let sessions = ordered_sessions(daemon).await?;
    if !sessions
      .iter()
      .any(|session| session.session_id == session_id)
    {
      return Ok(sessions);
    }
    if Instant::now() >= deadline {
      return Err(format!("terminated navigation session remains registered: {sessions:?}").into());
    }
    sleep(Duration::from_millis(10)).await;
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pane_numbers_and_last_pane_preserve_frozen_copy_and_input_identity() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let (session, split) = split_session(&daemon, "nav-panes").await?;
  let second = split.panes[1].terminal_id.clone();
  let snapshot = daemon
    .split_echo(&second, SplitAxis::Horizontal, "third", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &session, COLUMNS, ROWS).await?;
  tui
    .wait_screen("all navigation shells are ready", |screen| {
      screen.contains("first:ready")
        && screen.contains("second:ready")
        && screen.contains("third:ready")
    })
    .await?;
  tui.send(b"\x02[gvll")?;
  let selected = tui
    .wait_screen("first pane has a frozen copy selection", |screen| {
      footer(screen).contains("COPY") && screen.cursor == (2, 0)
    })
    .await?;
  let frozen = pane_rows(&selected, &snapshot.panes[0]);
  prefix(&mut tui, b"q").await?;
  tui
    .wait_screen("pane numbers appear within their actual slots", |screen| {
      labels_visible(screen, &snapshot)
    })
    .await?;
  tui.send(b"3digit-route\r")?;
  tui
    .wait_screen("label digit is consumed before shell input", |screen| {
      screen.contains("third:digit-route") && !labels_visible(screen, &snapshot)
    })
    .await?;
  assert!(!tui.screen().contains("third:3digit-route"));
  prefix(&mut tui, b";").await?;
  let returned = tui
    .wait_screen("last-pane restores the frozen selection", |screen| {
      footer(screen).contains("COPY") && screen.cursor == (2, 0)
    })
    .await?;
  assert_eq!(pane_rows(&returned, &snapshot.panes[0]), frozen);
  command(&mut tui, "select-pane -l").await?;
  input(&mut tui, "third", "select-last").await?;
  command(&mut tui, "select-pane -t 2").await?;
  input(&mut tui, "second", "number-target").await?;
  command(&mut tui, "last-pane").await?;
  input(&mut tui, "third", "command-last").await?;
  command(&mut tui, "select-pane -t 1").await?;
  tui
    .wait_screen("direct selection retains first pane copy", |screen| {
      footer(screen).contains("COPY") && screen.cursor == (2, 0)
    })
    .await?;
  tui.send(b"y")?;
  tui
    .wait_screen("retained selection reaches the copy buffer", |screen| {
      footer(screen).contains("Copied to ctmux buffer") && footer(screen).contains("COPY")
    })
    .await?;
  tui.send(b"q")?;
  command(&mut tui, "paste-buffer").await?;
  tui.send(b"\r")?;
  tui
    .wait_screen("copy belongs to its original shell", |screen| {
      screen.contains("first:fir")
    })
    .await?;
  command(&mut tui, "display-panes").await?;
  tui
    .wait_screen("display-panes prompt opens labels", |screen| {
      labels_visible(screen, &snapshot)
    })
    .await?;
  tui.send(b"\x1b")?;
  input(&mut tui, "first", "cancelled-labels").await?;
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pane_switcher_filters_locally_and_only_changes_zoom_on_selection() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let (session, snapshot) = split_session(&daemon, "project").await?;
  let first = &snapshot.panes[0].terminal_id;
  let second = &snapshot.panes[1].terminal_id;
  let mut tui = Tui::start(&daemon, &session, COLUMNS, ROWS).await?;
  input(&mut tui, "first", "before-switch").await?;
  prefix(&mut tui, b"z").await?;
  tui
    .wait_screen("zoom before choosing a hidden pane", |s| {
      footer(s).contains("ZOOM")
    })
    .await?;
  tui.send(b"\x02[gvll")?;
  tui
    .wait_screen("copy selection in the zoomed pane", |s| {
      footer(s).contains("COPY") && s.cursor == (2, 0)
    })
    .await?;
  prefix(&mut tui, b"P").await?;
  tui
    .wait_screen("pane switcher identifies the focused pane", |s| {
      s.contains("Panes   project")
        && s.contains("2 panes")
        && s.contains("zoomed")
        && s.contains(first)
    })
    .await?;
  tui.send(b"/\x1b[200~#2\n\x1b[201~")?;
  tui
    .wait_screen(
      "pasted search selects the hidden pane without opening it",
      |s| s.cursor_visible && s.contains("Search:#2") && s.contains("1 of 2") && s.contains(second),
    )
    .await?;
  assert_eq!(
    view(&daemon, &session).await?.zoomed_terminal_id.as_ref(),
    Some(first)
  );
  tui.send(b"\r")?;
  tui
    .wait_screen(
      "selection clears shared zoom and focuses the matching terminal",
      |s| {
        footer(s).contains("pane 2")
          && !footer(s).contains("ZOOM")
          && !s.contains("Panes   project")
      },
    )
    .await?;
  assert!(view(&daemon, &session).await?.zoomed_terminal_id.is_none());
  input(&mut tui, "second", "after-switch").await?;
  prefix(&mut tui, b";").await?;
  tui
    .wait_screen("switching back restores the original copy selection", |s| {
      footer(s).contains("COPY") && s.cursor == (2, 0)
    })
    .await?;
  tui.send(b"y")?;
  tui
    .wait_screen("selection can still be copied", |s| {
      footer(s).contains("Copied to ctmux buffer")
    })
    .await?;
  tui.send(b"q")?;
  input(&mut tui, "first", "back-again").await?;
  assert!(!tui.screen().contains("first:#2"));
  tui.send(b"\x02 browse panes\r")?;
  tui
    .wait_screen("Actions opens the same switcher", |s| {
      s.contains("Panes   project") && s.contains(first) && s.contains("Space Actions")
    })
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("escape returns to the current shell", |s| {
      !s.contains("Panes   project")
    })
    .await?;
  input(&mut tui, "first", "still-here").await?;
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pane_switcher_docks_the_selected_live_terminal_explicitly() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let (session, snapshot) = split_session(&daemon, "restore").await?;
  let first = &snapshot.panes[0].terminal_id;
  let mut tui = Tui::start(&daemon, &session, COLUMNS, ROWS).await?;
  input(&mut tui, "first", "before-dock").await?;
  command(&mut tui, "detach-pane").await?;
  tui
    .wait_screen("sibling remains after detaching the first pane", |s| {
      s.contains("second:ready") && !s.contains("first:before-dock")
    })
    .await?;
  command(&mut tui, "list-panes").await?;
  tui
    .wait_screen("command lists detached members", |s| {
      s.contains("Panes   restore") && s.contains("detached")
    })
    .await?;
  tui.send(b"/detached\r")?;
  tui
    .wait_screen(
      "opening a detached row requires an explicit dock action",
      |s| s.contains("Dock pane for everyone"),
    )
    .await?;
  assert_eq!(
    view(&daemon, &session).await?.layout.detached(),
    std::slice::from_ref(first)
  );
  tui.send(b"\r")?;
  tui
    .wait_screen(
      "docking restores the original shell and dismisses the list",
      |s| {
        s.contains("first:before-dock")
          && !s.contains("Dock pane for everyone")
          && !s.contains("Panes   restore")
      },
    )
    .await?;
  input(&mut tui, "first", "after-dock").await?;
  let restored = view(&daemon, &session).await?;
  assert_eq!(restored.layout.detached(), &[] as &[String]);
  assert!(restored.panes.iter().any(|p| p.terminal_id == *first));
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn last_session_restores_its_focused_pane_and_survives_a_removed_target() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let (alpha, _) = split_session(&daemon, "nav-alpha").await?;
  let beta = daemon
    .create_echo_session("nav-beta", "beta", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &alpha, COLUMNS, ROWS).await?;
  tui
    .wait_screen("initial session panes are ready", |screen| {
      screen.contains("first:ready") && screen.contains("second:ready")
    })
    .await?;
  command(&mut tui, "select-pane -t 2").await?;
  input(&mut tui, "second", "remembered-focus").await?;
  command(&mut tui, "switch-client -t nav-beta").await?;
  input(&mut tui, "beta", "second-session").await?;
  prefix(&mut tui, b"L").await?;
  input(&mut tui, "second", "uppercase-last-session").await?;
  prefix(&mut tui, b"l").await?;
  input(&mut tui, "beta", "lowercase-last-session").await?;
  command(&mut tui, "switch-client -l").await?;
  input(&mut tui, "second", "command-last-session").await?;
  remove_session(&daemon, &beta).await?;
  prefix(&mut tui, b"L").await?;
  tui
    .wait_screen("removed last session is rejected locally", |screen| {
      footer(screen).contains("Session not found:")
        && screen.contains("first:ready")
        && screen.contains("second:ready")
    })
    .await?;
  input_response(&mut tui, "second", "removed-target-keeps-current").await?;
  assert!(tui.screen().contains("first:ready"));
  assert!(!tui.screen().contains("beta:ready"));
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_picker_preserves_selected_identity_when_an_earlier_row_disappears() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  daemon
    .create_echo_session("pick-alpha", "alpha", canvas())
    .await?;
  daemon
    .create_echo_session("pick-beta", "beta", canvas())
    .await?;
  daemon
    .create_echo_session("pick-gamma", "gamma", canvas())
    .await?;
  let sessions = ordered_sessions(&daemon).await?;
  assert_eq!(sessions.len(), 3);
  let [earlier, selected, active] = [&sessions[0], &sessions[1], &sessions[2]];
  let active_ready = format!("{}:ready", active.name.trim_start_matches("pick-"));
  let highlight = format!("> {}", selected.name);
  let mut tui = Tui::start(&daemon, &active.session_id, COLUMNS, ROWS).await?;
  tui
    .wait_screen(
      "picker starts from the surviving active session",
      |screen| screen.contains(&active_ready),
    )
    .await?;
  prefix(&mut tui, b"s").await?;
  tui
    .wait_screen(
      "picker initially highlights the current session",
      |screen| screen.contains(&format!("> {}", active.name)),
    )
    .await?;
  tui.send(b"\x1b[A")?;
  tui
    .wait_screen(
      "picker highlights its middle session by identity",
      |screen| screen.contains(&highlight) && screen.contains(&earlier.name),
    )
    .await?;
  remove_session(&daemon, &earlier.session_id).await?;
  tui
    .wait_screen(
      "picker refresh retains the same highlighted session",
      |screen| {
        screen.contains(&highlight)
          && screen.contains(&active.name)
          && !screen.contains(&earlier.name)
      },
    )
    .await?;
  tui.send(b"\r")?;
  input(
    &mut tui,
    selected.name.trim_start_matches("pick-"),
    "picker-identity",
  )
  .await?;
  assert!(!tui.screen().contains(&active_ready));
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_picker_filters_locally_and_keeps_the_selected_identity_across_edits() -> Result<()>
{
  let mut daemon = TestDaemon::start().await?;
  let alpha = daemon
    .create_echo_session("filter-alpha", "alpha", canvas())
    .await?;
  let beta = daemon
    .create_echo_session("filter-beta", "beta", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &alpha, COLUMNS, ROWS).await?;
  input(&mut tui, "alpha", "before-search").await?;
  prefix(&mut tui, b"w").await?;
  tui.send(b"\x1b[200~rxy\n\x1b[201~/\x1b[200~BeTA\x1b[201~")?;
  tui
    .wait_screen("pasted filter selects the only result", |s| {
      s.cursor_visible
        && footer(s) == " / Search:BeTA"
        && s.contains("> filter-beta")
        && s.contains("1 of 2")
        && !s.contains("filter-alpha")
        && !s.contains("alpha:ready")
    })
    .await?;
  tui.resize(42, 6)?;
  tui
    .wait_screen("compact list keeps the result and its ID", |s| {
      s.contains("> filter-beta")
        && s.contains(&beta[..8])
        && !s.contains("created")
        && footer(s) == " / Search:BeTA"
    })
    .await?;
  tui.send(b"\tx")?;
  tui
    .wait_screen("terminate names the filtered session", |s| {
      s.contains("filter-beta") && s.contains(&beta[..8]) && s.contains("ALL panes")
    })
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("cancel restores the same results", |s| {
      s.contains("/ BeTA")
        && s.contains("> filter-beta")
        && !s.contains("filter-alpha")
        && !s.cursor_visible
    })
    .await?;
  tui.resize(COLUMNS, ROWS)?;
  tui.send(b"r")?;
  tui
    .wait_screen("rename is prefilled with the filtered result", |s| {
      s.contains("Rename filter-beta") && footer(s) == ":filter-beta"
    })
    .await?;
  tui.send(b"\x15filter-delta\r")?;
  tui
    .wait_screen(
      "rename outside the filter keeps the same session highlighted",
      |s| {
        s.contains("filter-alpha [current]")
          && s.contains("> filter-delta")
          && s.contains(&beta[..8])
          && !s.contains("/ BeTA")
      },
    )
    .await?;
  tui.send(format!("/{}\r", &beta[beta.len() - 12..]).as_bytes())?;
  input(&mut tui, "beta", "found-by-id").await?;
  prefix(&mut tui, b"l").await?;
  input(&mut tui, "alpha", "after-search").await?;
  assert!(!tui.screen().contains("alpha:rxy"));
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_manager_names_new_work_confirms_termination_and_resumes_existing_work()
-> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let alpha = daemon
    .create_echo_session("manager-alpha", "alpha", canvas())
    .await?;
  daemon
    .create_echo_session("manager-beta", "beta", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &alpha, COLUMNS, ROWS).await?;
  prefix(&mut tui, b"s").await?;
  tui
    .wait_screen("manager displays identity and current session", |screen| {
      screen.contains("Sessions — local")
        && screen.contains("manager-alpha [current]")
        && screen.contains("created")
        && screen.contains(&alpha[..8])
    })
    .await?;
  tui.send(b"n")?;
  tui
    .wait_screen("new session uses literal name entry", |screen| {
      screen.contains("New session name")
    })
    .await?;
  tui.send(b"manager-created\r")?;
  tui
    .wait_screen("named new session is attached", |screen| {
      footer(screen).contains("ctmux [manager-created]")
    })
    .await?;
  let created = ordered_sessions(&daemon)
    .await?
    .into_iter()
    .find(|session| session.name == "manager-created")
    .ok_or("missing created session")?;
  prefix(&mut tui, b"s").await?;
  tui.send(b"r")?;
  tui
    .wait_screen("rename prefills the existing literal name", |screen| {
      screen.contains("Rename manager-created") && footer(screen) == ":manager-created"
    })
    .await?;
  tui.send(b"\x15manager-renamed\r")?;
  tui
    .wait_screen("rename preserves the selected current session", |screen| {
      screen.contains("> manager-renamed [current]") && screen.contains(&created.session_id[..8])
    })
    .await?;
  let renamed = ordered_sessions(&daemon)
    .await?
    .into_iter()
    .find(|session| session.name == "manager-renamed")
    .ok_or("missing renamed session")?;
  assert_eq!(renamed.session_id, created.session_id);
  assert_eq!(renamed.terminal_id, created.terminal_id);
  tui.send(b"x")?;
  tui
    .wait_screen(
      "termination names its target and warns about all clients",
      |screen| {
        screen.contains("Terminate session manager-renamed")
          && screen.contains("ALL panes")
          && screen.contains("every attached client")
      },
    )
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("cancel returns to the same selected session", |screen| {
      screen.contains("Sessions — local") && screen.contains("> manager-renamed [current]")
    })
    .await?;
  assert_eq!(ordered_sessions(&daemon).await?.len(), 3);
  tui.send(b"x")?;
  tui
    .wait_screen("second termination confirmation", |screen| {
      screen.contains("Terminate session manager-renamed")
    })
    .await?;
  tui.send(b"y")?;
  tui
    .wait_screen(
      "active termination returns to manager without creating",
      |screen| {
        screen.contains("Sessions — local")
          && screen.contains("manager-alpha")
          && screen.contains("manager-beta")
          && !screen.contains("> manager-renamed")
      },
    )
    .await?;
  // Termination acknowledges the kill request before the waiter reaps the
  // process and removes its registry entry. The picker updates optimistically.
  let remaining = wait_session_removed(&daemon, &created.session_id).await?;
  assert_eq!(remaining.len(), 2);
  tui.send(b"\r")?;
  input(&mut tui, "alpha", "existing-work-preserved").await?;
  targeted_session_commands(&mut tui, &daemon).await?;
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}

async fn targeted_session_commands(tui: &mut Tui, daemon: &TestDaemon) -> Result<()> {
  command(tui, "rename-session -t manager-beta beta-renamed").await?;
  command(tui, "kill-session -t beta-renamed").await?;
  tui
    .wait_screen(
      "command termination remains distinct from pane kill",
      |screen| screen.contains("Terminate session beta-renamed") && screen.contains("ALL panes"),
    )
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen(
      "targeted termination cancellation returns to attached shell",
      |screen| {
        !screen.contains("Terminate session beta-renamed")
          && footer(screen).contains("ctmux [manager-alpha]")
      },
    )
    .await?;
  input_response(tui, "alpha", "targeted-kill-cancelled").await?;
  assert_eq!(ordered_sessions(daemon).await?.len(), 2);
  Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_manager_blank_name_creates_an_automatically_named_session() -> Result<()> {
  let mut daemon = TestDaemon::start().await?;
  let existing = daemon
    .create_echo_session("automatic-seed", "seed", canvas())
    .await?;
  let mut tui = Tui::start(&daemon, &existing, COLUMNS, ROWS).await?;
  prefix(&mut tui, b"s").await?;
  tui.send(b"n")?;
  tui
    .wait_screen("new session advertises optional name", |screen| {
      screen.contains("blank = automatic") && footer(screen) == ":"
    })
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen("blank name attaches a generated session", |screen| {
      footer(screen).contains("ctmux [") && !footer(screen).contains("ctmux [automatic-seed]")
    })
    .await?;
  let sessions = ordered_sessions(&daemon).await?;
  assert_eq!(sessions.len(), 2);
  let generated = sessions
    .iter()
    .find(|session| session.session_id != existing)
    .ok_or("missing automatically named session")?;
  assert_ne!(generated.name.trim(), "");
  prefix(&mut tui, b"s").await?;
  tui.send(b"r")?;
  tui
    .wait_screen("rename starts from the generated name", |screen| {
      screen.contains(&format!("Rename {}", generated.name))
    })
    .await?;
  tui.send(b"\x15\r")?;
  tui
    .wait_screen(
      "blank rename rejects without creating another session",
      |screen| screen.contains("Session name cannot be empty") && footer(screen) == ":",
    )
    .await?;
  assert_eq!(ordered_sessions(&daemon).await?.len(), 2);
  tui.send(b"\x1b")?;
  tui
    .wait_screen("rename cancel returns to the manager", |screen| {
      screen.contains("Sessions — local")
    })
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("manager returns to generated attachment", |screen| {
      !screen.contains("Sessions — local") && footer(screen).starts_with(" connected |")
    })
    .await?;
  detach(&mut tui).await?;
  drop(tui);
  daemon.shutdown().await?;
  Ok(())
}
