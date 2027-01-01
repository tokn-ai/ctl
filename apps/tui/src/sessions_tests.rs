use super::*;
use crate::{input, test_daemon::TestDaemon};
use crossterm::event::{Event, KeyModifiers};
use ctmux_proto::{ClientMessage, ServerMessage, SplitAxis, TerminalSize};
use std::time::Duration;

fn app(daemon: &TestDaemon, read_only: bool) -> App<'static> {
  let mut app = App::new(
    daemon.socket.clone(),
    read_only,
    input::parse_prefix("Ctrl+b").unwrap(),
  );
  app.size = (120, 25);
  app
}

fn key(code: KeyCode) -> KeyEvent {
  KeyEvent::new(code, KeyModifiers::NONE)
}

async fn create(daemon: &TestDaemon, name: &str) -> Result<String> {
  daemon
    .create_echo_session(
      name,
      name,
      TerminalSize {
        columns: 120,
        rows: 24,
        ..Default::default()
      },
    )
    .await
}

#[tokio::test]
async fn workspace_edits_leave_detached_sessions_without_viewers() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let id = create(&daemon, "before").await?;
  let mut editor = app(&daemon, false);
  let before = editor.session_view_by_id(&id).await?;
  let target = Target {
    id,
    name: before.session_name.clone(),
  };
  editor
    .edit_workspace_session(&target, &SessionEdit::Rename("after".into()))
    .await?;
  assert!(editor.view.is_none() && editor.panes.is_empty());
  let after = editor.session_view_by_id(&target.id).await?;
  assert_eq!(after.session_name, "after");
  assert_eq!(after.view_id, before.view_id);
  assert_eq!(after.layout, before.layout);
  let ServerMessage::SessionClients { sessions } =
    daemon.request(ClientMessage::ListSessionClients).await?
  else {
    panic!("expected client listing")
  };
  assert_eq!(sessions.len(), 1);
  assert_eq!(sessions[0].session.session_id, target.id);
  assert_eq!(sessions[0].unused(), Some(true));
  // Reuse the old name. This also keeps the test daemon alive after the
  // termination so the list can be checked without starting a new daemon.
  let sibling = create(&daemon, "before").await?;
  editor
    .edit_workspace_session(&target, &SessionEdit::Terminate)
    .await?;
  assert!(editor.view.is_none() && editor.panes.is_empty());
  wait_for_removal(&mut editor, &target.id).await?;
  assert_eq!(editor.sessions.len(), 1);
  assert_eq!(editor.sessions[0].session_id, sibling);
  // Embedded daemons have no durable transcript. With no attached panes
  // there is no local fallback to publish under this ID either.
  assert!(editor.local_archives()?.is_empty());
  Ok(())
}

#[tokio::test]
async fn read_only_actions_and_prefix_hints_follow_the_configured_prefix() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let id = create(&daemon, "observing").await?;
  let mut viewer = app(&daemon, true);
  viewer.prefix = input::parse_prefix("Alt+x")?;
  viewer.start(Some(id)).await?;
  viewer.event(Event::Key(viewer.prefix.key)).await?;
  let status = viewer.status();
  assert!(
    status.contains("Space Actions") && status.contains("d Detach"),
    "{status}"
  );
  assert!(!status.contains("Split") && !status.contains("New") && !status.contains("Zoom"));
  viewer.event(Event::Key(key(KeyCode::Char(' ')))).await?;
  let frame = viewer.frame().text_rows().join("\n");
  assert!(
    frame.contains("Browse sessions") && frame.contains("Alt+x s"),
    "{frame}"
  );
  assert!(!frame.contains("Rename") && !frame.contains("Terminate") && !frame.contains("Split"));
  viewer.event(Event::Paste("terminate".into())).await?;
  viewer.event(Event::Key(key(KeyCode::Enter))).await?;
  assert!(
    viewer
      .frame()
      .text_rows()
      .join("\n")
      .contains("No matching actions")
  );
  viewer
    .event(Event::Key(KeyEvent::new(
      KeyCode::Char('c'),
      KeyModifiers::CONTROL,
    )))
    .await?;
  assert!(viewer.action_menu.is_none() && matches!(viewer.overlay, Overlay::None));
  viewer.detach().await;
  Ok(())
}

#[tokio::test]
async fn focus_changes_invalidate_pending_pane_actions_and_refresh_the_status_directory()
-> Result<()> {
  let daemon = TestDaemon::start().await?;
  let id = create(&daemon, "dev").await?;
  let mut owner = app(&daemon, false);
  owner.start(Some(id)).await?;
  let first = owner.focused.clone();
  owner.split(SplitAxis::Horizontal).await?;
  assert_ne!(owner.focused, first);
  let cache = owner.panes[&first].control.state().shell_state_cache();
  let mut state = cache.snapshot();
  state.revision += 1;
  state.cwd = Some("C:\\raw".into());
  state.cwd_display = Some("/mnt/c/项目".into());
  assert!(cache.apply_if_newer(state));
  owner.size = (80, 18);
  assert!(!owner.session_status().contains("项目"));
  owner.event(Event::Key(owner.prefix.key)).await?;
  owner.event(Event::Key(key(KeyCode::Char(' ')))).await?;
  owner.event(Event::Paste("split below".into())).await?;
  owner.focus_pane(first);
  let error = owner
    .event(Event::Key(key(KeyCode::Enter)))
    .await
    .unwrap_err();
  assert!(
    error.to_string().contains("focused pane changed"),
    "{error}"
  );
  assert!(owner.action_menu.is_none());
  assert_eq!(owner.panes.len(), 2);
  let status = owner.session_status();
  assert!(
    status.contains("connected") && status.contains("pane 1") && status.contains("项目"),
    "{status}"
  );
  assert!(!status.contains("raw"));
  owner.detach().await;
  Ok(())
}

#[tokio::test]
async fn pane_confirmation_rejects_repeats_and_a_change_of_focus() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let id = create(&daemon, "dev").await?;
  let mut owner = app(&daemon, false);
  owner.start(Some(id)).await?;
  let first = owner.focused.clone();
  owner.split(SplitAxis::Horizontal).await?;
  owner.event(Event::Key(owner.prefix.key)).await?;
  owner.event(Event::Key(key(KeyCode::Char(' ')))).await?;
  owner.event(Event::Paste("terminate pane".into())).await?;
  owner.event(Event::Key(key(KeyCode::Enter))).await?;
  let mut confirm = key(KeyCode::Char('y'));
  confirm.kind = KeyEventKind::Repeat;
  owner.event(Event::Key(confirm)).await?;
  assert!(matches!(owner.overlay, Overlay::Kill(_)));
  owner.focus_pane(first);
  let error = owner
    .event(Event::Key(key(KeyCode::Char('y'))))
    .await
    .unwrap_err();
  assert!(
    error.to_string().contains("Termination cancelled"),
    "{error}"
  );
  assert!(matches!(owner.overlay, Overlay::None));
  assert_eq!(owner.panes.len(), 2);
  owner.detach().await;
  Ok(())
}

#[tokio::test]
async fn resume_lists_existing_work_without_attachment_and_empty_resume_creates_once() -> Result<()>
{
  let daemon = TestDaemon::start().await?;
  let existing = create(&daemon, "existing").await?;
  let mut manager = app(&daemon, false);
  manager.start_resume().await?;
  assert!(manager.view.is_none());
  assert!(manager.panes.is_empty());
  assert_eq!(manager.sessions.len(), 1);
  assert!(
    matches!(&manager.overlay, Overlay::Sessions(picker) if picker.selected_id() == Some(existing.as_str()))
  );
  assert!(
    manager
      .session_overlay_key(key(KeyCode::Esc))
      .await?
      .unwrap()
  );
  let empty_daemon = TestDaemon::start().await?;
  let mut empty = app(&empty_daemon, false);
  empty.start_resume().await?;
  assert!(empty.view.is_some());
  assert_eq!(empty.sessions.len(), 1);
  empty.detach().await;
  Ok(())
}

#[tokio::test]
async fn blank_creation_uses_daemon_names_while_blank_rename_keeps_the_existing_name() -> Result<()>
{
  let daemon = TestDaemon::start().await?;
  let existing = create(&daemon, "existing").await?;
  let mut manager = app(&daemon, false);
  manager.start_resume().await?;
  manager.session_overlay_key(key(KeyCode::Char('n'))).await?;
  assert!(manager.frame().text_rows()[0].contains("blank = automatic"));
  manager.session_overlay_key(key(KeyCode::Enter)).await?;
  let generated = manager.view.as_ref().unwrap().clone();
  assert_ne!(generated.session_id, existing);
  assert_ne!(generated.session_name.trim(), "");
  manager.open_sessions();
  manager.session_overlay_key(key(KeyCode::Char('r'))).await?;
  manager
    .session_overlay_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL))
    .await?;
  manager.session_overlay_key(key(KeyCode::Enter)).await?;
  assert!(matches!(manager.overlay, Overlay::SessionName(_)));
  assert!(manager.message.contains("Session name cannot be empty"));
  assert_eq!(
    manager.view.as_ref().unwrap().session_name,
    generated.session_name
  );
  manager.session_overlay_key(key(KeyCode::Esc)).await?;
  manager.session_overlay_key(key(KeyCode::Esc)).await?;
  for command in ["new-session -s ''", "new-session -s '   '"] {
    manager
      .execute_command(crate::prompt::parse(command)?)
      .await?;
    let current = manager.view.as_ref().unwrap();
    assert_ne!(current.session_name.trim(), "");
    assert_ne!(current.session_name, generated.session_name);
    assert_ne!(current.session_id, generated.session_id);
  }
  assert_eq!(manager.sessions.len(), 4);
  manager.detach().await;
  Ok(())
}

async fn kill_and_wait(daemon: &TestDaemon, manager: &mut App<'_>, existing: &str) -> Result<()> {
  daemon
    .request(ClientMessage::KillSession {
      session: existing.to_owned(),
    })
    .await?;
  wait_for_removal(manager, existing).await
}

// The daemon acknowledges termination before the last child process exits.
async fn wait_for_removal(manager: &mut App<'_>, existing: &str) -> Result<()> {
  tokio::time::timeout(Duration::from_secs(3), async {
    loop {
      manager.list().await?;
      if manager
        .sessions
        .iter()
        .all(|session| session.session_id != existing)
      {
        return Ok::<_, crate::Error>(());
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  })
  .await??;
  Ok(())
}

#[tokio::test]
async fn a_session_named_after_an_expired_id_cannot_receive_a_stale_picker_action() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let id = create(&daemon, "original").await?;
  let mut manager = app(&daemon, false);
  manager.start_resume().await?;
  // Changes arrive between list refreshes. GetView now resolves the old ID as a name.
  let replacement = create(&daemon, &id).await?;
  let mut other = app(&daemon, false);
  kill_and_wait(&daemon, &mut other, &id).await?;
  assert_eq!(manager.get_view(&id).await?.session_id, replacement);

  let error = manager
    .session_overlay_key(key(KeyCode::Enter))
    .await
    .unwrap_err();
  assert!(error.to_string().contains("no longer exists"));
  assert!(manager.view.is_none());
  manager.session_overlay_key(key(KeyCode::Char('r'))).await?;
  manager.session_overlay_key(key(KeyCode::Char('2'))).await?;
  manager.session_overlay_key(key(KeyCode::Enter)).await?;
  assert!(matches!(manager.overlay, Overlay::SessionName(_)));
  assert!(manager.message.contains("no longer exists"));
  manager.session_overlay_key(key(KeyCode::Esc)).await?;
  manager.session_overlay_key(key(KeyCode::Char('x'))).await?;
  manager
    .session_overlay_key(key(KeyCode::Char('y')))
    .await
    .unwrap_err();

  other.list().await?;
  assert_eq!(other.sessions.len(), 1);
  assert_eq!(other.sessions[0].session_id, replacement);
  assert_eq!(other.sessions[0].name, id);
  Ok(())
}

#[tokio::test]
async fn manager_rejects_read_only_mutations_and_pins_disappeared_targets() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let existing = create(&daemon, "reused-name").await?;
  create(&daemon, "keeper").await?;
  let mut observer = app(&daemon, true);
  observer.start_resume().await?;
  for code in ['n', 'r', 'x'] {
    observer
      .session_overlay_key(key(KeyCode::Char(code)))
      .await?;
    assert!(
      matches!(&observer.overlay, Overlay::Sessions(picker) if picker.selected_id() == Some(existing.as_str()))
    );
    assert!(observer.message.contains("read only"));
  }
  let mut manager = app(&daemon, false);
  manager.start_resume().await?;
  manager.session_overlay_key(key(KeyCode::Char('x'))).await?;
  kill_and_wait(&daemon, &mut manager, &existing).await?;
  let replacement = create(&daemon, "reused-name").await?;
  manager.list().await?;
  let error = manager
    .session_overlay_key(key(KeyCode::Char('y')))
    .await
    .unwrap_err();
  assert!(super::super::session_not_found(&error));
  assert!(
    matches!(&manager.overlay, Overlay::Sessions(picker) if picker.selected_id() == Some(existing.as_str()))
  );
  assert!(
    manager
      .sessions
      .iter()
      .any(|session| session.session_id == replacement)
  );
  manager.session_overlay_key(key(KeyCode::Enter)).await?;
  assert!(manager.view.is_none());
  assert!(manager.ended.is_none());
  Ok(())
}

#[tokio::test]
async fn rename_preserves_identity_layout_and_names_in_other_attached_clients() -> Result<()> {
  let daemon = TestDaemon::start().await?;
  let session = create(&daemon, "before").await?;
  let mut owner = app(&daemon, false);
  owner.start(Some(session.clone())).await?;
  owner.split(SplitAxis::Horizontal).await?;
  let original = owner.view.clone().unwrap();
  let mut viewer = app(&daemon, true);
  viewer.start(Some(session.clone())).await?;
  let target = owner.resolve_session_target(None).await?;
  owner
    .maintenance
    .refresh(None, daemon.socket.clone(), Some(session.clone()));
  owner.rename_session(&target, "after".into()).await?;
  assert!(owner.maintenance.poll().await.snapshot.is_none());
  let renamed = owner.view.as_ref().unwrap();
  assert_eq!(renamed.session_name, "after");
  assert_eq!(renamed.session_id, original.session_id);
  assert_eq!(renamed.revision, original.revision + 1);
  assert_eq!(renamed.layout, original.layout);
  tokio::time::timeout(Duration::from_secs(3), async {
    while viewer.view.as_ref().unwrap().session_name != "after" {
      viewer.drain().await;
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  })
  .await?;
  // An exact ID wins over another session with that ID as its display name.
  create(&daemon, &session).await?;
  assert_eq!(
    owner.resolve_session_target(Some(&session)).await?.id,
    session
  );
  owner.detach().await;
  viewer.detach().await;
  Ok(())
}

#[tokio::test]
async fn cancelling_termination_preserves_panes_and_confirming_active_returns_empty_manager()
-> Result<()> {
  let daemon = TestDaemon::start().await?;
  let session = create(&daemon, "all-panes").await?;
  let mut owner = app(&daemon, false);
  owner.start(Some(session.clone())).await?;
  owner.split(SplitAxis::Horizontal).await?;
  owner.open_sessions();
  owner.session_overlay_key(key(KeyCode::Char('x'))).await?;
  assert!(
    owner
      .frame()
      .text_rows()
      .iter()
      .any(|line| line.contains("ALL panes"))
  );
  owner.session_overlay_key(key(KeyCode::Esc)).await?;
  assert_eq!(owner.view.as_ref().unwrap().terminals.len(), 2);
  owner.session_overlay_key(key(KeyCode::Char('x'))).await?;
  // Archive failure must not prevent returning from a successfully terminated session.
  let blocked = daemon.directory.join("archive-file");
  std::fs::write(&blocked, "not a directory")?;
  owner.archive_directory = Some(blocked);
  owner.session_overlay_key(key(KeyCode::Char('y'))).await?;
  assert!(owner.view.is_none());
  assert!(owner.panes.is_empty());
  assert_eq!(owner.sessions, []);
  assert!(matches!(owner.overlay, Overlay::Sessions(ref picker) if picker.selected_id().is_none()));
  assert!(owner.message.contains("could not save archive"));
  assert!(owner.session_overlay_key(key(KeyCode::Esc)).await?.unwrap());
  Ok(())
}
