use super::*;
use crate::{actions::Action, input};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ctmux_proto::{FloatingPane, SplitAxis, TerminalSize, ViewLayout};
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

fn sample(count: usize) -> App<'static> {
  let mut app = App::new(
    PathBuf::new(),
    false,
    input::parse_prefix("Ctrl+a").unwrap(),
  );
  app.size = (90, 16);
  let canvas_size = TerminalSize {
    columns: 160,
    rows: 15,
    ..TerminalSize::default()
  };
  let terminals: Vec<_> = (1..=count)
    .map(|i| TerminalInfo {
      terminal_id: format!("id-{i:02}"),
      name: format!("work-{i:02}"),
      created_at_ms: 0,
      next_sequence: 0,
      terminal_size: TerminalSize::default(),
    })
    .collect();
  let layout = ViewLayout::Split {
    axis: SplitAxis::Horizontal,
    children: terminals
      .iter()
      .map(|t| ViewLayout::Terminal {
        terminal_id: t.terminal_id.clone(),
      })
      .collect(),
    weights: vec![],
  };
  app.view = Some(ViewInfo {
    session_id: "session".into(),
    session_name: "project".into(),
    view_id: "view".into(),
    revision: 1,
    panes: layout.pane_geometry(&canvas_size).unwrap(),
    canvas_size,
    zoomed_terminal_id: None,
    layout,
    terminals,
  });
  app.focused = "id-01".into();
  app
}

fn layered() -> App<'static> {
  let mut app = sample(3);
  let view = app.view.as_mut().unwrap();
  view.layout = ViewLayout::Layers {
    tiled: Some(Box::new(ViewLayout::Terminal {
      terminal_id: "id-01".into(),
    })),
    floating: vec![FloatingPane {
      terminal_id: "id-02".into(),
      bounds: ctmux_proto::FloatBounds::default(),
    }],
    detached: vec!["id-03".into()],
  };
  view.panes = view.layout.pane_geometry(&view.canvas_size).unwrap();
  app
}

fn screen(app: &mut App<'_>) -> String {
  app.frame().text_rows().join("\n")
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cached_reports_filter_by_display_path_and_activity_without_command_text() -> Result<()> {
  use crate::test_daemon::TestDaemon;
  use ctmux_proto::{ProgramStatus, PromptPhase, ShellState};
  use serde_json::json;
  use std::sync::Arc;

  let mut daemon = TestDaemon::start().await?;
  let size = TerminalSize::default();
  let session = daemon
    .create_echo_session("project", "one", size.clone())
    .await?;
  let mut app = App::new(daemon.socket.clone(), false, input::parse_prefix("Ctrl+b")?);
  app.size = (108, 20);
  app.start(Some(session)).await?;
  let first = app.focused.clone();
  let layout = daemon
    .split_echo(&first, SplitAxis::Horizontal, "two", size)
    .await?;
  let second = layout.panes[1].terminal_id.clone();
  app.adopt_view(layout).await?;
  let cache = app.panes[&second].control.state().shell_state_cache();
  let shell = ShellState {
    revision: cache.snapshot().revision + 1,
    cwd: Some("/private/home/dev/東京/Backend".into()),
    cwd_display: Some("~/東京/Backend".into()),
    prompt_phase: PromptPhase::Running,
    running_command: Some("build --private-argument".into()),
    program_status: Some(Arc::new(ProgramStatus {
      records: serde_json::from_value(json!([
        {"app":"build","state":"blocked","kind":"auth","message":"not-for-display"}
      ]))?,
      completion_count: 0,
    })),
    ..ShellState::default()
  };
  assert!(cache.apply_if_newer(shell.clone()));
  app.execute(Action::Panes).await?;
  app.size.0 = 35;
  let compact = screen(&mut app);
  assert!(compact.contains("session-1  ◆"), "{compact}");
  app.size.0 = 80;
  let initial = screen(&mut app);
  assert!(
    initial.contains("◆ build needs auth") && initial.contains("~/東京/Backend"),
    "{initial}"
  );
  assert!(!initial.contains("private") && !initial.contains("not-for-display"));
  for term in ["private-argument", "/private/home", "not-for-display"] {
    keys(&mut app, &[KeyCode::Char('/')]).await?;
    app.event(Event::Paste(term.into())).await?;
    assert!(screen(&mut app).contains("No matching panes"));
    keys(&mut app, &[KeyCode::Esc]).await?;
  }
  keys(&mut app, &[KeyCode::Char('/')]).await?;
  app.event(Event::Paste("東京/backEND AUTH".into())).await?;
  assert_eq!(selected(&app), Some(second.as_str()));
  assert!(cache.apply_if_newer(ShellState {
    revision: shell.revision + 1,
    program_status: None,
    ..shell
  }));
  keys(&mut app, &[KeyCode::Enter]).await?;
  assert_eq!(app.focused, first);
  assert!(screen(&mut app).contains("No matching panes"));
  keys(&mut app, &[KeyCode::Esc]).await?;
  assert!(screen(&mut app).contains("● running"));
  keys(&mut app, &[KeyCode::Esc]).await?;
  app.detach().await;
  daemon.shutdown().await?;
  Ok(())
}

fn selected<'a>(app: &'a App<'_>) -> Option<&'a str> {
  let Overlay::PaneList(list) = &app.overlay else {
    panic!("expected pane list")
  };
  list.picker.selected_id()
}

async fn keys(app: &mut App<'_>, codes: &[KeyCode]) -> Result<()> {
  for &code in codes {
    assert!(!app.event(Event::Key(KeyEvent::from(code))).await?);
  }
  Ok(())
}

#[tokio::test]
async fn custom_prefix_search_and_focus_above_nine_preserve_last_pane() -> Result<()> {
  let mut app = sample(18);
  app.read_only = true;
  app.event(Event::Key(app.prefix.key)).await?;
  keys(&mut app, &[KeyCode::Char('P'), KeyCode::End]).await?;
  assert_eq!(selected(&app), Some("id-18"));
  let before = screen(&mut app);
  assert!(before.contains("Read only") && before.contains("work-18"));
  keys(&mut app, &[KeyCode::Char('/')]).await?;
  app.event(Event::Paste("WORK\n#12\tTILED".into())).await?;
  assert_eq!(selected(&app), Some("id-12"));
  assert_eq!(app.focused, "id-01");
  let result = screen(&mut app);
  assert!(
    result.contains("1 of 18") && result.contains("Search:WORK #12 TILED"),
    "{result}"
  );
  keys(&mut app, &[KeyCode::Esc]).await?;
  assert_eq!(screen(&mut app), before);
  keys(&mut app, &[KeyCode::Char('/')]).await?;
  app.event(Event::Paste("iD-12".into())).await?;
  keys(&mut app, &[KeyCode::Tab, KeyCode::Char(' ')]).await?;
  let menu = screen(&mut app);
  assert!(menu.contains("Focus pane") && menu.contains("View pane details"));
  keys(&mut app, &[KeyCode::Esc]).await?;
  assert_eq!(selected(&app), Some("id-12"));
  keys(&mut app, &[KeyCode::Enter]).await?;
  assert!(matches!(app.overlay, Overlay::None));
  assert_eq!(app.focused, "id-12");
  app.last_pane().await?;
  assert_eq!(app.focused, "id-01");
  assert!(app.panes.is_empty());
  Ok(())
}

#[tokio::test]
async fn a_reorder_follows_identity_and_a_replacement_cannot_receive_the_open_action() -> Result<()>
{
  let mut app = sample(4);
  app.execute(Action::Panes).await?;
  keys(&mut app, &[KeyCode::Down, KeyCode::Char(' ')]).await?;
  let view = app.view.as_mut().unwrap();
  view.terminals.swap(1, 3);
  view.panes.swap(1, 3);
  keys(&mut app, &[KeyCode::Enter]).await?;
  assert_eq!(app.focused, "id-02");
  app.execute(Action::Panes).await?;
  keys(&mut app, &[KeyCode::Home, KeyCode::Char(' ')]).await?;
  let view = app.view.as_mut().unwrap();
  view.terminals[0].terminal_id = "replacement".into();
  view.panes[0].terminal_id = "replacement".into();
  keys(&mut app, &[KeyCode::Enter, KeyCode::Enter]).await?;
  assert!(screen(&mut app).contains("Selected pane unavailable"));
  assert_eq!(app.focused, "id-02");
  assert_eq!(selected(&app), Some("id-01"));
  keys(&mut app, &[KeyCode::Down, KeyCode::Enter]).await?;
  assert_eq!(app.focused, "replacement");
  Ok(())
}

#[tokio::test]
async fn popup_mouse_targets_rows_and_resizing_preserves_paging_and_filter() -> Result<()> {
  let mut app = sample(20);
  app.size = (130, 12);
  app.execute(Action::Panes).await?;
  let click = MouseEventKind::Down(MouseButton::Left);
  let mouse = |kind, column, row| {
    Event::Mouse(MouseEvent {
      kind,
      column,
      row,
      modifiers: KeyModifiers::NONE,
    })
  };
  // 104×8 centered panel with a two-row header and two-row footer.
  for (x, y) in [(12, 5), (117, 5), (14, 3), (14, 8), (14, 9)] {
    app.event(mouse(click, x, y)).await?;
    assert_eq!(selected(&app), Some("id-01"));
  }
  app.event(mouse(click, 14, 6)).await?;
  assert_eq!(selected(&app), Some("id-03"));
  app.event(mouse(MouseEventKind::ScrollDown, 14, 5)).await?;
  assert_eq!(selected(&app), Some("id-04"));
  keys(&mut app, &[KeyCode::PageDown, KeyCode::Char('/')]).await?;
  assert_eq!(selected(&app), Some("id-08"));
  app.event(Event::Paste("#14".into())).await?;
  app.event(Event::Resize(37, 6)).await?;
  assert!(screen(&mut app).contains("work-14"));
  keys(&mut app, &[KeyCode::Esc]).await?;
  assert!(screen(&mut app).contains("work-08"));
  keys(&mut app, &[KeyCode::Esc]).await?;
  assert_eq!(app.focused, "id-01");
  Ok(())
}

#[tokio::test]
async fn read_only_can_inspect_detached_and_focus_floating_without_editing() -> Result<()> {
  let mut app = layered();
  app.read_only = true;
  let before = app.view.clone();
  app.execute(Action::Panes).await?;
  let list = screen(&mut app);
  assert!(list.contains("floating") && list.contains("detached"));
  keys(&mut app, &[KeyCode::End, KeyCode::Enter]).await?;
  let menu = screen(&mut app);
  assert!(menu.contains("View pane details") && !menu.contains("Dock pane"));
  keys(&mut app, &[KeyCode::Enter]).await?;
  let details = screen(&mut app);
  assert!(details.contains("id-03") && details.contains("detached"));
  keys(
    &mut app,
    &[KeyCode::Esc, KeyCode::Esc, KeyCode::Up, KeyCode::Char(' ')],
  )
  .await?;
  assert!(!screen(&mut app).contains("Dock pane"));
  keys(&mut app, &[KeyCode::Enter]).await?;
  assert_eq!(app.focused, "id-02");
  assert_eq!(app.view, before);
  Ok(())
}

#[tokio::test]
async fn an_all_detached_session_is_browsable_without_writing_or_requesting_a_lease() -> Result<()>
{
  let mut app = sample(2);
  app.read_only = true;
  app.focused.clear();
  let view = app.view.as_mut().unwrap();
  view.layout = ViewLayout::Layers {
    tiled: None,
    floating: vec![],
    detached: view
      .terminals
      .iter()
      .map(|t| t.terminal_id.clone())
      .collect(),
  };
  view.panes.clear();
  let empty = screen(&mut app);
  assert!(
    empty.contains("Ctrl+a P") && !empty.contains("dock-pane"),
    "{empty}"
  );
  app.execute(Action::Actions).await?;
  app.event(Event::Paste("browse panes".into())).await?;
  keys(&mut app, &[KeyCode::Enter]).await?;
  assert_eq!(selected(&app), Some("id-01"));
  assert!(app.overlay.picker_draw_due());
  assert!(!app.overlay.picker_draw_due());
  keys(&mut app, &[KeyCode::Down, KeyCode::Enter]).await?;
  assert!(app.overlay.picker_draw_due());
  let menu = screen(&mut app);
  assert!(menu.contains("View pane details") && !menu.contains("Dock pane"));
  assert_eq!(selected(&app), Some("id-02"));
  keys(&mut app, &[KeyCode::Esc, KeyCode::Esc]).await?;
  assert_eq!(screen(&mut app), empty);
  assert!(app.panes.is_empty());
  Ok(())
}

#[tokio::test]
async fn dock_is_explicit_and_refuses_an_outdated_placement() -> Result<()> {
  let mut app = layered();
  app.execute(Action::Panes).await?;
  keys(&mut app, &[KeyCode::End, KeyCode::Enter]).await?;
  assert!(screen(&mut app).contains("Dock pane for everyone"));
  let repeat = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
  app.event(Event::Key(repeat)).await?;
  assert_eq!(selected(&app), Some("id-03"));
  app.view.as_mut().unwrap().layout = sample(3).view.unwrap().layout;
  let error = keys(&mut app, &[KeyCode::Enter]).await.unwrap_err();
  assert!(error.to_string().contains("layout changed"));
  assert_eq!(app.focused, "id-01");
  Ok(())
}

#[tokio::test]
async fn small_terminals_clip_untrusted_labels_and_allow_search_cancellation() -> Result<()> {
  let mut app = layered();
  app.view.as_mut().unwrap().terminals[0].name = "東京\x1b[1m\u{202e}東京".repeat(9);
  app.execute(Action::Panes).await?;
  for width in [0, 1, 2, 8, 16, 25, 26, 31, 32, 40, 53, 70, 90, 130] {
    for height in [0, 1, 2, 3, 4, 5, 6, 9, 10, 20] {
      app.size = (width, height);
      for row in app.frame().text_rows() {
        assert!(row.width() <= usize::from(width));
        assert!(!row.contains(['\x1b', '\u{202e}']));
      }
    }
  }
  keys(
    &mut app,
    &[
      KeyCode::Char('/'),
      KeyCode::Char('q'),
      KeyCode::Char(' '),
      KeyCode::Enter,
    ],
  )
  .await?;
  assert!(screen(&mut app).contains("No matching panes"));
  keys(&mut app, &[KeyCode::Esc, KeyCode::Char('q')]).await?;
  assert!(matches!(app.overlay, Overlay::None));
  Ok(())
}
