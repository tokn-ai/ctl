use super::{App, Overlay, Picker};
use crate::{input, maintenance::Snapshot};
use crossterm::event::{
  Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ctmux_proto::{SessionInfo, SessionStatus, TerminalSize};
use std::{path::PathBuf, time::Duration};
use unicode_width::UnicodeWidthStr;

fn manager(count: usize) -> App<'static> {
  let mut app = App::new(
    PathBuf::new(),
    false,
    input::parse_prefix("Ctrl+b").unwrap(),
  );
  app.size = (80, 7);
  app.sessions = (1..=count)
    .map(|n| SessionInfo {
      session_id: format!("{n:08x}-abcd-{n:04}"),
      name: format!("build-{n:02}"),
      view_id: format!("view-{n}"),
      terminal_id: format!("pane-{n}"),
      status: SessionStatus::Running,
      created_at_ms: 0,
      next_sequence: 0,
      terminal_size: TerminalSize {
        columns: 120,
        rows: 24,
        ..Default::default()
      },
    })
    .collect();
  app.open_sessions();
  app
}

fn picker<'a>(app: &'a App<'_>) -> &'a Picker {
  let Overlay::Sessions(picker) = &app.overlay else {
    panic!("expected session manager")
  };
  picker
}

fn screen(app: &mut App<'_>) -> String {
  app.frame().text_rows().join("\n")
}

async fn press(app: &mut App<'_>, code: KeyCode) {
  let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
  assert!(!app.event(event).await.unwrap());
}

async fn mouse(app: &mut App<'_>, kind: MouseEventKind, row: u16) {
  let event = Event::Mouse(MouseEvent {
    kind,
    row,
    column: 2,
    modifiers: KeyModifiers::NONE,
  });
  assert!(!app.event(event).await.unwrap());
}

#[tokio::test]
async fn space_in_search_is_text_then_actions_preserve_the_filter_and_pinned_target() {
  let mut app = manager(10);
  app.size = (90, 18);
  press(&mut app, KeyCode::Char('/')).await;
  for ch in "build 03".chars() {
    press(&mut app, KeyCode::Char(ch)).await;
  }
  assert_eq!(picker(&app).search.text(), "build 03");
  press(&mut app, KeyCode::Tab).await;
  let before = screen(&mut app);
  assert!(before.contains("Space Actions") && before.contains("> build-03"));
  press(&mut app, KeyCode::Char(' ')).await;
  assert!(screen(&mut app).contains("Rename session"));
  app.event(Event::Paste("rename".into())).await.unwrap();
  press(&mut app, KeyCode::Enter).await;
  assert!(screen(&mut app).contains("Rename build-03 (00000003)"));
  press(&mut app, KeyCode::Esc).await;
  assert_eq!(screen(&mut app), before);
  press(&mut app, KeyCode::Char(' ')).await;
  app.sessions.remove(2);
  app.sessions[3].name = "build-03".into();
  app.event(Event::Paste("term".into())).await.unwrap();
  press(&mut app, KeyCode::Enter).await;
  let confirmation = screen(&mut app);
  assert!(confirmation.contains("00000003") && !confirmation.contains("00000005"));
  press(&mut app, KeyCode::Esc).await;
  assert!(screen(&mut app).contains("Selected session unavailable"));
}

#[tokio::test]
async fn read_only_actions_only_offer_open_and_session_details() {
  let mut app = manager(2);
  app.read_only = true;
  app.size = (80, 18);
  let before = screen(&mut app);
  press(&mut app, KeyCode::Char(' ')).await;
  let menu = screen(&mut app);
  assert!(menu.contains("Open session") && menu.contains("View session details"));
  for forbidden in ["New session", "Rename", "Terminate"] {
    assert!(!menu.contains(forbidden));
  }
  press(&mut app, KeyCode::Esc).await;
  assert_eq!(screen(&mut app), before);
}

#[tokio::test]
async fn search_keeps_editing_local_and_escape_restores_the_previous_page() {
  let mut app = manager(12);
  app.sessions[2].name = "MÜNCHEN 東京".into();
  press(&mut app, KeyCode::End).await;
  let before = screen(&mut app);
  assert!(before.contains("> build-12") && before.contains("9–12 / 12"));
  press(&mut app, KeyCode::Char('/')).await;
  app
    .event(Event::Paste("mün\n東京\tABCD-0003".into()))
    .await
    .unwrap();
  let filtered = screen(&mut app);
  assert!(filtered.contains("> MÜNCHEN 東京") && filtered.contains("1 of 12"));
  assert!(!filtered.contains("build-"));
  press(&mut app, KeyCode::Home).await;
  for ch in "rnxq+".chars() {
    press(&mut app, KeyCode::Char(ch)).await;
  }
  assert_eq!(picker(&app).search.text(), "rnxq+mün 東京 ABCD-0003");
  press(&mut app, KeyCode::Enter).await;
  assert!(screen(&mut app).contains("No matches"));
  assert!(picker(&app).search.is_active());
  press(&mut app, KeyCode::Esc).await;
  assert_eq!(screen(&mut app), before);
}

#[tokio::test(start_paused = true)]
async fn idle_frames_wait_for_the_clock_but_input_and_new_snapshots_draw_immediately() {
  let mut app = manager(3);
  assert!(app.overlay.session_draw_due());
  assert!(!app.overlay.session_draw_due());
  tokio::time::advance(Duration::from_secs(1)).await;
  assert!(app.overlay.session_draw_due());
  press(&mut app, KeyCode::Char('/')).await;
  assert!(app.overlay.session_draw_due());
  app.event(Event::Paste("build".into())).await.unwrap();
  assert!(app.overlay.session_draw_due());
  mouse(&mut app, MouseEventKind::ScrollDown, 1).await;
  assert!(app.overlay.session_draw_due());
  app.event(Event::Resize(37, 8)).await.unwrap();
  assert!(app.overlay.session_draw_due());
  assert!(!app.overlay.session_draw_due());
  let snapshot = Snapshot {
    sessions: app.sessions[1..].to_vec(),
    view: None,
  };
  app.adopt_snapshot(snapshot).await.unwrap();
  assert!(app.overlay.session_draw_due());
  assert!(!app.overlay.session_draw_due());
  app.notice("Test notice".into());
  assert!(app.overlay.session_draw_due());
}

#[tokio::test]
async fn paging_mouse_and_resize_keep_selection_visible() {
  let mut app = manager(12);
  for (key, expected) in [
    (KeyCode::PageDown, 5),
    (KeyCode::PageDown, 9),
    (KeyCode::PageDown, 12),
    (KeyCode::Down, 12),
    (KeyCode::PageUp, 8),
    (KeyCode::Home, 1),
    (KeyCode::Up, 1),
    (KeyCode::End, 12),
  ] {
    press(&mut app, key).await;
    assert!(screen(&mut app).contains(&format!("> build-{expected:02}")));
  }
  let click = MouseEventKind::Down(MouseButton::Left);
  for row in [0, 1, 6, 7] {
    mouse(&mut app, click, row).await;
    assert!(screen(&mut app).contains("> build-12"));
  }
  mouse(&mut app, click, 2).await;
  assert!(screen(&mut app).contains("> build-09"));
  mouse(&mut app, MouseEventKind::ScrollUp, 3).await;
  assert!(screen(&mut app).contains("> build-08"));
  mouse(&mut app, MouseEventKind::ScrollDown, 3).await;
  for height in [0, 1, 2, 3, 4, 5, 8, 18] {
    app.size = (17, height);
    let rows = app.frame().text_rows();
    assert_eq!(rows.len(), usize::from(height));
    if height > 0 {
      assert!(
        rows.iter().any(|line| line.contains("> build-09")),
        "{rows:?}"
      );
    }
  }
}

#[tokio::test]
async fn refresh_does_not_retarget_a_filtered_selection_by_name_or_row() {
  let mut app = manager(4);
  press(&mut app, KeyCode::Char('/')).await;
  app.event(Event::Paste("build-0".into())).await.unwrap();
  mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 4).await;
  press(&mut app, KeyCode::Tab).await;
  let selected = app.sessions[2].session_id.clone();
  app.sessions.remove(0);
  assert!(screen(&mut app).contains("> build-03"));
  app.sessions[1].session_id = "replacement".into();
  assert!(screen(&mut app).contains("unavailable"));
  for key in [KeyCode::Enter, KeyCode::Char('r'), KeyCode::Char('x')] {
    press(&mut app, key).await;
    assert_eq!(picker(&app).selected_id(), Some(selected.as_str()));
  }
  press(&mut app, KeyCode::Down).await;
  assert!(screen(&mut app).contains("> build-02"));
  app.sessions[0].name = "other".into();
  press(&mut app, KeyCode::Char('x')).await;
  assert!(screen(&mut app).contains("unavailable"));
  press(&mut app, KeyCode::Up).await;
  assert!(screen(&mut app).contains("> build-04"));
  press(&mut app, KeyCode::Char('/')).await;
  assert_eq!(picker(&app).search.text(), "build-0");
  let cancel = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
  assert!(!app.event(Event::Key(cancel)).await.unwrap());
  assert_eq!(picker(&app).search.text(), "");
  assert_eq!(picker(&app).selected_id(), Some("00000001-abcd-0001"));
}

#[tokio::test]
async fn narrow_read_only_rows_clip_names_and_drop_metadata_in_order() {
  let mut app = manager(2);
  app.read_only = true;
  app.sessions[0].name = "東京\x1b[1m\u{202e}東京".repeat(9);
  for width in [0, 1, 16, 24, 33, 34, 49, 50, 71, 72, 80, 120] {
    app.size.0 = width;
    let rows = app.frame().text_rows();
    if width == 0 {
      continue;
    }
    let row = &rows[2];
    assert!(row.width() <= usize::from(width));
    assert!(!row.contains(['\x1b', '\u{202e}']));
    assert_eq!(row.contains("00000001"), width >= 34, "{row:?}");
    assert_eq!(row.contains("ago"), width >= 50, "{row:?}");
    assert_eq!(row.contains("120×24"), width >= 72, "{row:?}");
    if width >= 16 {
      assert!(row.starts_with(" > 東京") && row.contains('…'), "{row:?}");
    }
    if width >= 24 {
      assert!(rows[0].contains("Read only"), "{rows:?}");
    }
    let footer = rows.last().unwrap();
    for action in ["New", "Rename", "Terminate"] {
      assert!(!footer.contains(action));
    }
  }
  for ch in "n+rx".chars() {
    press(&mut app, KeyCode::Char(ch)).await;
    assert!(screen(&mut app).contains("read only"));
    assert_eq!(
      picker(&app).selected_id(),
      Some(app.sessions[0].session_id.as_str())
    );
  }
  press(&mut app, KeyCode::Down).await;
  assert!(screen(&mut app).contains("/ Search"));
  assert!(
    app
      .event(Event::Key(KeyEvent::new(
        KeyCode::Char('q'),
        KeyModifiers::NONE
      )))
      .await
      .unwrap()
  );
}

#[tokio::test]
async fn compact_dialogs_show_the_pinned_id_and_restore_the_filter_on_cancel() {
  let mut app = manager(4);
  app.size = (17, 3);
  press(&mut app, KeyCode::Char('/')).await;
  app.event(Event::Paste("build-03".into())).await.unwrap();
  assert!(screen(&mut app).contains("Find:build-03"));
  press(&mut app, KeyCode::Tab).await;
  let results = screen(&mut app);
  assert!(results.contains("/ build-03") && results.contains("> build-03"));
  press(&mut app, KeyCode::Char('r')).await;
  let edit = app.frame().text_rows();
  assert!(edit[0].contains("Rename 00000003"));
  assert!(edit[2].starts_with(":build-03"));
  press(&mut app, KeyCode::Esc).await;
  assert_eq!(screen(&mut app), results);
  press(&mut app, KeyCode::Char('x')).await;
  let confirmation = screen(&mut app);
  assert!(confirmation.contains("00000003") && confirmation.contains("ALL panes"));
  let modified = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
  assert!(!app.event(Event::Key(modified)).await.unwrap());
  assert_eq!(screen(&mut app), results);
  press(&mut app, KeyCode::Char('+')).await;
  app.event(Event::Paste("test\nname".into())).await.unwrap();
  assert!(screen(&mut app).contains(":test name"));
  press(&mut app, KeyCode::Esc).await;
  assert_eq!(screen(&mut app), results);
  press(&mut app, KeyCode::Esc).await;
  assert!(screen(&mut app).contains("> build-01"));
}
