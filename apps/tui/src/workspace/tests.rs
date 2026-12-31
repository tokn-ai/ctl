use super::{
  Action, Host, Overview, State, Target, focus_line,
  model::{Activity, Details, Inventory},
  overview::Mode,
};
use crate::render::fit;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ctmux_proto::{
  CommandLine, ForegroundProcess, ProgramStatus, PromptPhase, ShellProcessState, ShellState,
  StatusRemoval, SubscriptionEvent, TerminalRemoval,
};
use serde_json::json;
use std::sync::Arc;
use unicode_width::UnicodeWidthStr as _;

fn host(name: &str, sessions: &[(&str, &str)]) -> Host {
  let mut host = Host {
    name: name.into(),
    state: State::Live,
    ..Host::default()
  };
  for &(id, name) in sessions {
    host
      .inventory
      .insert(id, name, &format!("{id}-pane"), Arc::default());
  }
  host
}

fn overview() -> Overview {
  Overview {
    size: (96, 12),
    ..Overview::new(crate::input::parse_prefix("Ctrl+b").unwrap())
  }
}

fn key(code: KeyCode) -> Event {
  Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn screen(overview: &mut Overview, hosts: &[Host]) -> String {
  let rows = overview.rows(hosts);
  overview.sync(&rows);
  overview.frame(hosts, &rows).text_rows().join("\n")
}

fn report(records: serde_json::Value) -> Arc<ProgramStatus> {
  Arc::new(ProgramStatus {
    records: serde_json::from_value(records).unwrap(),
    completion_count: 0,
  })
}

#[test]
fn activity_follows_split_panes_across_moves_and_replacements() {
  let mut inventory = Inventory::default();
  inventory.insert(
    "work",
    "backend",
    "one",
    report(json!([{"state":"working","app":"build","progress":23}])),
  );
  inventory.apply(&SubscriptionEvent::TerminalSnapshot {
    session_id: "work".into(),
    session_name: "backend".into(),
    terminal_id: "two".into(),
    program_status: Some(report(json!([
      {"state":"working", "app":"codex"},
      {"id":"tool", "state":"blocked", "kind":"permission", "message":"private task"}
    ]))),
    presence: None,
  });
  let session = &inventory.sessions["work"];
  assert_eq!(session.panes.len(), 2);
  assert_eq!(
    session.activity(),
    (Activity::Blocked, "codex needs approval".into())
  );
  inventory.apply(&SubscriptionEvent::TerminalMoved {
    terminal_id: "two".into(),
    session_id: "other".into(),
    session_name: "review".into(),
  });
  assert_eq!(
    inventory.sessions["work"].activity(),
    (Activity::Working, "build working 23%".into())
  );
  assert!(inventory.sessions["other"].activity().0.attention());
  inventory.apply(&SubscriptionEvent::ProgramStatusRemoved {
    terminal_id: "two".into(),
    ids: vec![Some("tool".into())],
    reason: StatusRemoval::Clear,
  });
  inventory.apply(&SubscriptionEvent::ProgramStatusChanged {
    terminal_id: "two".into(),
    record: serde_json::from_value(json!({"state":"done", "app":"codex"})).unwrap(),
    completion_count: 1,
  });
  assert_eq!(
    inventory.sessions["other"].activity(),
    (Activity::Done, "codex done".into())
  );
  inventory.apply(&SubscriptionEvent::TerminalRemoved {
    terminal_id: "two".into(),
    reason: TerminalRemoval::Exited,
    exit_code: Some(0),
  });
  assert!(!inventory.sessions.contains_key("other"));
  inventory.apply(&SubscriptionEvent::Gap);
  assert!(inventory.sessions.is_empty());
}

#[test]
fn inspection_exposes_only_display_directory_and_safe_activity() {
  let mut source = host("Local", &[("a", "work")]);
  let session = source.inventory.sessions.get_mut("a").unwrap();
  let mut shell = ShellState {
    cwd: Some("/users/sensitive/repo".into()),
    cwd_display: Some("~/repo".into()),
    prompt_phase: PromptPhase::Running,
    running_command: Some("build --token sensitive".into()),
    process: Some(ShellProcessState {
      pid: 1,
      name: Some("bash".into()),
      foreground: ForegroundProcess::Child {
        pid: 2,
        name: Some("build".into()),
      },
    }),
    ..ShellState::default()
  };
  session.details = Details::from_shell(&shell);
  assert_eq!(session.activity(), (Activity::Working, "build".into()));
  assert_eq!(session.details.cwd, "~/repo");
  shell.prompt_phase = PromptPhase::Editing;
  shell.running_command = None;
  shell.current_command_line = Some(CommandLine {
    text: "sensitive".into(),
    cursor_scalar_offset: None,
  });
  session.details = Details::from_shell(&shell);
  let rendered = screen(&mut overview(), &[source]);
  assert!(rendered.contains("~/repo") && rendered.contains("editing"));
  assert!(!rendered.contains("sensitive"));
}

#[test]
fn selection_and_creation_are_scoped_to_a_host_even_when_ids_collide() {
  let mut hosts = [
    host("Local", &[("same", "work")]),
    host("Build", &[("same", "work")]),
  ];
  let mut ui = overview();
  ui.event(&mut hosts, key(KeyCode::End));
  hosts[1]
    .inventory
    .apply(&SubscriptionEvent::SessionRenamed {
      session_id: "same".into(),
      session_name: "renamed".into(),
    });
  hosts[1]
    .inventory
    .insert("other", "first", "two", Arc::default());
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::Open(1, "same".into()))
  );
  ui.event(&mut hosts, key(KeyCode::Char('+')));
  ui.event(&mut hosts, Event::Paste(" 新会话 ".into()));
  hosts[1].inventory.sessions.clear();
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::New(1, Some("新会话".into())))
  );
  screen(&mut ui, &hosts);
  assert_eq!(
    ui.selected,
    Some(Target {
      host: 1,
      session: None
    })
  );
  ui.event(&mut hosts, key(KeyCode::Char('+')));
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::New(1, None))
  );
}

#[test]
fn search_matches_hosts_names_paths_and_status_without_treating_input_as_actions() {
  let mut dev = host("Development", &[("id", "Review")]);
  let session = dev.inventory.sessions.get_mut("id").unwrap();
  session.details.cwd = "~/代码/Query".into();
  session.panes.insert(
    "p".into(),
    report(json!([{"state":"blocked","kind":"permission","app":"codex"}])),
  );
  let mut hosts = [host("Local", &[("id", "another")]), dev];
  for query in ["DEVelop", "Review", "代码/q", "APPROVAL", "codex"] {
    let mut ui = overview();
    ui.collapsed.insert(1);
    ui.event(&mut hosts, key(KeyCode::Char('/')));
    ui.event(&mut hosts, Event::Paste(query.into()));
    let frame = screen(&mut ui, &hosts);
    assert!(
      frame.contains("Review") && !frame.contains("another"),
      "{frame}"
    );
    assert_eq!(
      ui.event(&mut hosts, key(KeyCode::Enter)),
      Some(Action::Open(1, "id".into()))
    );
  }
  let mut ui = overview();
  ui.event(&mut hosts, key(KeyCode::Char('/')));
  for ch in "q+/?".chars() {
    assert_eq!(ui.event(&mut hosts, key(KeyCode::Char(ch))), None);
  }
  assert_eq!(ui.query(), "q+/?");
  assert!(screen(&mut ui, &hosts).contains("No matches"));
  assert_eq!(ui.event(&mut hosts, key(KeyCode::Enter)), None);
  assert_eq!(ui.event(&mut hosts, key(KeyCode::Esc)), None);
  assert!(screen(&mut ui, &hosts).contains("another"));
}

#[test]
fn a_missing_session_does_not_redirect_enter_to_a_new_neighbor() {
  let mut hosts = [host("Build", &[("old", "first"), ("other", "second")])];
  let mut ui = overview();
  screen(&mut ui, &hosts);
  hosts[0].inventory.sessions.remove("old");
  assert_eq!(ui.event(&mut hosts, key(KeyCode::Enter)), None);
  assert_eq!(ui.selected, Some(Target::default()));
  assert!(ui.collapsed.contains(&0));
  hosts[0].failed(&"disconnected".into());
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::Connect(0))
  );
}

#[test]
fn navigation_scrolls_and_resize_preserves_a_visible_cursor() {
  let mut hosts = [host("Local", &[]), host("Remote", &[])];
  for id in 0..32 {
    hosts[0].inventory.insert(
      &id.to_string(),
      &format!("work-{id:02}"),
      "pane",
      Arc::default(),
    );
  }
  let mut ui = overview();
  ui.event(&mut hosts, key(KeyCode::PageDown));
  assert!(ui.selected.as_ref().unwrap().session.is_some());
  ui.event(&mut hosts, key(KeyCode::End));
  ui.event(&mut hosts, key(KeyCode::Up));
  for (w, h) in [(80, 8), (42, 4), (25, 2), (15, 1), (120, 50)] {
    ui.event(&mut hosts, Event::Resize(w, h));
    assert!(screen(&mut ui, &hosts).contains("work-31"));
  }
  ui.event(&mut hosts, key(KeyCode::Home));
  assert_eq!(ui.offset, 0);
  assert_eq!(ui.selected, Some(Target::default()));
  ui.event(&mut hosts, key(KeyCode::Tab));
  assert_eq!(ui.selected.as_ref().unwrap().host, 1);
  let release = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Release);
  assert_eq!(ui.event(&mut hosts, Event::Key(release)), None);
  assert!(matches!(ui.mode, Mode::Browse));
}

#[test]
fn untrusted_text_stays_literal_and_narrow_focus_retains_the_return_key() {
  let mut ui = overview();
  let hosts = [host("Build\n\x1b[2J", &[("id", "远端\x1b]0;title\x07")])];
  let frame = screen(&mut ui, &hosts);
  assert!(!frame.contains(['\x1b', '\x07']));
  assert!(frame.contains("远端") && frame.contains("Build"));
  for columns in 0..100 {
    let text = fit("多字节 mixed text", columns);
    assert!(text.width() <= columns);
    let line = focus_line(
      u16::try_from(columns).unwrap(),
      "工作站",
      "a very long task",
      " | input",
      "Alt+x",
    );
    if columns >= 12 {
      assert!(line.contains("Alt+x d"));
      assert!(line.width() <= columns);
    }
  }
}

#[test]
fn alert_navigation_wraps_across_folded_hosts_and_skips_ordinary_work() {
  let mut hosts = [
    host("Local", &[("active", "active")]),
    host("Development", &[]),
  ];
  hosts[1].inventory.insert(
    "one",
    "one",
    "p",
    report(json!([{"state":"blocked","kind":"question"}])),
  );
  hosts[1]
    .inventory
    .insert("two", "two", "q", report(json!([{"state":"error"}])));
  let mut ui = overview();
  ui.collapsed.insert(1);
  let frame = screen(&mut ui, &hosts);
  assert!(frame.contains("2 alerts") && !frame.contains("question"));
  for id in ["one", "two", "one"] {
    assert_eq!(ui.event(&mut hosts, key(KeyCode::Char('!'))), None);
    assert!(!ui.collapsed.contains(&1));
    assert_eq!(
      ui.selected,
      Some(Target {
        host: 1,
        session: Some(id.into())
      })
    );
  }
}

#[test]
fn long_paths_keep_the_project_and_control_characters_cannot_reorder_rows() {
  let mut ui = overview();
  ui.size = (80, 6);
  let mut source = host("Local", &[("unix", "path\u{202e}"), ("win", "other")]);
  source
    .inventory
    .sessions
    .get_mut("unix")
    .unwrap()
    .details
    .cwd = "/workspace/a/long/path/to/源码/project".into();
  source
    .inventory
    .sessions
    .get_mut("win")
    .unwrap()
    .details
    .cwd = r"C:\projects\some\long\directory\frontend".into();
  let frame = screen(&mut ui, &[source]);
  assert!(
    frame.contains("/源码/project") && frame.contains(r"\frontend"),
    "{frame}"
  );
  assert!(!frame.contains('\u{202e}'));
  let line = focus_line(58, "Remote", &"a".repeat(100), " | view only", "Ctrl+b");
  assert!(line.contains("view only") && line.contains("Ctrl+b d"));
}

#[test]
fn guide_keeps_the_selected_host_and_session_names_accept_a_question_mark() {
  let mut ui = overview();
  let mut hosts = [host("Local", &[("work", "repo")]), host("Saved", &[])];
  hosts[1].state = State::Saved;
  ui.event(&mut hosts, key(KeyCode::Tab));
  let selected = ui.selected.clone();
  for width in [22, 35, 55, 80, 100] {
    ui.event(&mut hosts, Event::Resize(width, 10));
    let view = screen(&mut ui, &hosts);
    let hints = view.lines().next_back().unwrap();
    assert!(hints.contains('?') && !hints.contains('…'), "{hints}");
  }
  for code in [
    KeyCode::Char('?'),
    KeyCode::Tab,
    KeyCode::Enter,
    KeyCode::Char('q'),
  ] {
    assert_eq!(ui.event(&mut hosts, key(code)), None);
  }
  assert_eq!(ui.selected, selected);
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::Connect(1))
  );
  ui.event(&mut hosts, key(KeyCode::Home));
  ui.event(&mut hosts, key(KeyCode::Char('+')));
  ui.event(&mut hosts, key(KeyCode::Char('?')));
  assert_eq!(
    ui.event(&mut hosts, key(KeyCode::Enter)),
    Some(Action::New(0, Some("?".into())))
  );
}
