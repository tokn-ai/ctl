use super::{PtyViewFixture, SessionManager};
use crate::session::events::Subscription;
use ctmux_proto::{
  EventScope, EventTopic, ProgramState, StatusRemoval, SubscriptionEvent as Event,
  TerminalPresence, TerminalRemoval,
};
use std::time::Duration;

async fn read(feed: &mut Subscription, manager: &SessionManager) -> Event {
  tokio::time::timeout(Duration::from_secs(2), feed.next(manager))
    .await
    .expect("missing event")
    .as_ref()
    .clone()
}

async fn snapshot(feed: &mut Subscription, manager: &SessionManager) -> Vec<Event> {
  assert_eq!(read(feed, manager).await, Event::SnapshotBegin);
  let mut rows = vec![];
  loop {
    match read(feed, manager).await {
      Event::SnapshotEnd => return rows,
      event => rows.push(event),
    }
  }
}

#[tokio::test]
async fn a_burst_during_snapshot_keeps_every_transition_and_skips_unchanged_reports() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[1];
  let scope = EventScope::Terminal {
    terminal_id: pane.id.clone(),
  };
  let mut feed = manager
    .subscribe_events(scope.clone(), vec![EventTopic::Status])
    .unwrap();
  pane.append_output(
    concat!(
      "\x1b]7501;state=working:app=build\x07",
      "\x1b]7501;state=working:app=build\x07",
      "\x1b]7501;state=blocked:kind=permission:id=publish\x07",
      "\x1b]7501;state=clear:id=publish\x07",
      "\x1b]7501;state=done:app=build\x07",
      "\x1b]7501;state=idle:app=build\x07",
    )
    .as_bytes(),
  );
  let initial = snapshot(&mut feed, manager).await;
  assert!(matches!(
    &initial[..],
    [Event::TerminalSnapshot { program_status: Some(s), presence: None, .. }]
      if s.records.is_empty()
  ));
  for expected in [ProgramState::Working, ProgramState::Blocked] {
    assert!(matches!(
      read(&mut feed, manager).await,
      Event::ProgramStatusChanged { record, completion_count: 0, .. }
        if record.state == expected
    ));
  }
  assert!(matches!(
    read(&mut feed, manager).await,
    Event::ProgramStatusRemoved { ids, reason: StatusRemoval::Clear, .. }
      if ids == [Some("publish".into())]
  ));
  for expected in [ProgramState::Done, ProgramState::Idle] {
    assert!(matches!(
      read(&mut feed, manager).await,
      Event::ProgramStatusChanged { record, completion_count: 1, .. }
        if record.state == expected
    ));
  }
  let mut late = manager
    .subscribe_events(scope, vec![EventTopic::Status])
    .unwrap();
  let rows = snapshot(&mut late, manager).await;
  assert!(matches!(
    &rows[..],
    [Event::TerminalSnapshot { program_status: Some(s), .. }]
      if s.records.len() == 1 && s.records[0].state == ProgramState::Idle && s.completion_count == 1
  ));
  pane.append_output(b"\x1b]133;A\x07");
  assert!(matches!(
    read(&mut feed, manager).await,
    Event::ProgramStatusRemoved { ids, reason: StatusRemoval::Expired, .. }
      if ids == [None]
  ));
}

#[tokio::test]
async fn a_move_preserves_terminal_identity_and_replaces_session_membership() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[1];
  let mut session = manager
    .subscribe_events(
      EventScope::Session {
        session: "rollback".into(),
      },
      vec![EventTopic::Status],
    )
    .unwrap();
  let mut terminal = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: pane.id.clone(),
      },
      vec![EventTopic::Status],
    )
    .unwrap();
  assert_eq!(snapshot(&mut session, manager).await.len(), 3);
  assert_eq!(snapshot(&mut terminal, manager).await.len(), 1);
  manager.rename("rollback", "renamed".into()).unwrap();
  for feed in [&mut terminal, &mut session] {
    assert!(matches!(
      read(feed, manager).await,
      Event::SessionRenamed { session_name, .. }
        if session_name == "renamed"
    ));
  }
  let moved = manager
    .promote_terminal(&pane.id, Some("new".into()))
    .unwrap();
  assert!(matches!(
    read(&mut terminal, manager).await,
    Event::TerminalMoved { session_id, .. }
      if session_id == moved.session_id
  ));
  assert!(matches!(
    read(&mut session, manager).await,
    Event::TerminalRemoved { reason: TerminalRemoval::Moved, terminal_id, .. }
      if terminal_id == pane.id
  ));
  pane.append_output(b"\x1b]7501;state=blocked:kind=permission:id=publish\x07");
  assert!(matches!(
    read(&mut terminal, manager).await,
    Event::ProgramStatusChanged { record, .. }
      if record.state == ProgramState::Blocked
  ));
  let mut source = manager
    .subscribe_events(
      EventScope::Session {
        session: "new".into(),
      },
      vec![EventTopic::Lifecycle],
    )
    .unwrap();
  assert_eq!(snapshot(&mut source, manager).await.len(), 1);
  manager.merge_sessions("new", "renamed").unwrap();
  assert!(matches!(
    read(&mut source, manager).await,
    Event::TerminalRemoved {
      reason: TerminalRemoval::Moved,
      ..
    }
  ));
  assert_eq!(read(&mut source, manager).await, Event::ScopeEnded);
  assert!(matches!(
    read(&mut session, manager).await,
    Event::TerminalSnapshot { terminal_id, program_status: Some(s), .. }
      if terminal_id == pane.id && s.records[0].state == ProgramState::Blocked
  ));
  assert!(matches!(
    read(&mut terminal, manager).await,
    Event::TerminalMoved { session_name, .. }
      if session_name == "renamed"
  ));
}

#[tokio::test]
async fn a_slow_reader_resets_to_a_fresh_snapshot_and_filters_before_queueing() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[0];
  let mut host = manager
    .subscribe_events(EventScope::Host, vec![EventTopic::Status])
    .unwrap();
  let mut sibling = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: fixture.terminals[1].id.clone(),
      },
      vec![EventTopic::Status],
    )
    .unwrap();
  let mut views = manager
    .subscribe_events(EventScope::Host, vec![EventTopic::Layout])
    .unwrap();
  assert_eq!(snapshot(&mut host, manager).await.len(), 3);
  assert_eq!(snapshot(&mut sibling, manager).await.len(), 1);
  let initial = snapshot(&mut views, manager).await;
  assert_eq!(initial.len(), 4);
  assert!(initial.iter().all(|e| matches!(
    e,
    Event::TerminalSnapshot {
      program_status: None,
      presence: None,
      ..
    } | Event::ViewChanged { .. }
  )));
  for i in 0..300 {
    pane.append_output(format!("\x1b]7501;state=working:progress={}\x07", i % 100).as_bytes());
  }
  assert_eq!(read(&mut host, manager).await, Event::Gap);
  let refreshed = snapshot(&mut host, manager).await;
  assert!(refreshed.iter().any(|event| matches!(
    event,
    Event::TerminalSnapshot { terminal_id, program_status: Some(status), .. }
      if *terminal_id == pane.id && status.records[0].progress == Some(99)
  )));
  fixture.terminals[1].append_output(b"\x1b]7501;state=done\x07");
  for feed in [&mut host, &mut sibling] {
    assert!(matches!(
      read(feed, manager).await,
      Event::ProgramStatusChanged { record, .. }
        if record.state == ProgramState::Done
    ));
  }
  let owner = pane.create_attachment(false, true);
  let view = pane
    .set_view_zoom(&owner.attachment_id, Some(pane.id.clone()))
    .unwrap();
  assert!(matches!(
    read(&mut views, manager).await,
    Event::ViewChanged { revision, .. }
      if revision == view.revision
  ));
  pane.close_attachment(&owner.attachment_token, 0);
}

#[tokio::test]
async fn presence_tracks_reconnect_grace_without_counting_the_subscription() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[0];
  let mut feed = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: pane.id.clone(),
      },
      vec![EventTopic::Presence],
    )
    .unwrap();
  assert!(matches!(
    &snapshot(&mut feed, manager).await[..],
    [Event::TerminalSnapshot {
      presence: Some(TerminalPresence {
        connected: 0,
        reconnecting: 0
      }),
      program_status: None,
      ..
    }]
  ));
  let owner = pane.create_attachment(false, false);
  pane.suspend_attachment(&owner.attachment_token, 0, Duration::from_secs(30));
  let resumed = pane.resume_attachment(&owner.attachment_token).unwrap();
  pane.close_attachment(&owner.attachment_token, resumed.generation);
  for (connected, reconnecting) in [(1, 0), (0, 1), (1, 0), (0, 0)] {
    assert_eq!(
      read(&mut feed, manager).await,
      Event::PresenceChanged {
        terminal_id: pane.id.clone(),
        presence: TerminalPresence {
          connected,
          reconnecting
        }
      }
    );
  }
}

#[tokio::test]
async fn last_disconnect_releases_the_index_and_resubscription_reads_current_records() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[0];
  let scope = EventScope::Terminal {
    terminal_id: pane.id.clone(),
  };
  let subscribe = || {
    manager
      .subscribe_events(scope.clone(), vec![EventTopic::Status])
      .unwrap()
  };
  let first = subscribe();
  let second = subscribe();
  drop(first);
  assert!(super::lock(&manager.inner.events).upgrade().is_some());
  drop(second);
  assert!(super::lock(&manager.inner.events).upgrade().is_none());
  pane.append_output(b"\x1b]7501;state=blocked:kind=permission:id=publish\x07");
  assert!(super::lock(&manager.inner.events).upgrade().is_none());
  let mut current = subscribe();
  let rows = snapshot(&mut current, manager).await;
  assert!(matches!(
    &rows[..],
    [Event::TerminalSnapshot { program_status: Some(status), .. }]
      if status.primary().unwrap().state == ProgramState::Blocked
  ));
  pane.append_output(b"\x1bc");
  assert!(matches!(
    read(&mut current, manager).await,
    Event::ProgramStatusRemoved { ids, reason: StatusRemoval::Reset, .. }
      if ids == [Some("publish".into())]
  ));
}

#[tokio::test]
async fn a_full_status_list_sends_one_record_then_explicit_evictions_and_subtree_removals() {
  use ctmux_proto::{EventFrame, ProgramStatus, ServerMessage};
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[0];
  for i in 0..ProgramStatus::MAX_RECORDS {
    pane.append_output(format!("\x1b]7501;state=working:id=job{i:02}:progress=20\x07").as_bytes());
  }
  let mut feed = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: pane.id.clone(),
      },
      vec![EventTopic::Status],
    )
    .unwrap();
  let rows = snapshot(&mut feed, manager).await;
  assert!(matches!(
    &rows[..],
    [Event::TerminalSnapshot { program_status: Some(status), .. }]
      if status.records.len() == ProgramStatus::MAX_RECORDS
  ));
  pane.append_output(
    concat!(
      "\x1b]7501;state=working:id=job00:progress=21\x07",
      "\x1b]7501;state=working:id=job00:progress=21\x07",
      "\x1b]7501;state=blocked:id=job00/child:kind=permission\x07",
      "\x1b]7501;state=clear:id=job00\x07",
    )
    .as_bytes(),
  );
  let update = read(&mut feed, manager).await;
  assert!(matches!(
    &update,
    Event::ProgramStatusChanged { record, .. }
      if record.id.as_deref() == Some("job00") && record.progress == Some(21)
  ));
  // Reproduce the single-record update in docs/rex-wire.md, including the prefix.
  let frame = ServerMessage::Event {
    frame: EventFrame {
      seq: 4,
      event: update.into(),
    },
  };
  assert_eq!(serde_json::to_vec(&frame).unwrap().len() + 4, 191);
  assert_eq!(
    read(&mut feed, manager).await,
    Event::ProgramStatusRemoved {
      terminal_id: pane.id.clone(),
      ids: vec![Some("job01".into())],
      reason: StatusRemoval::Evicted,
    }
  );
  assert!(matches!(
    read(&mut feed, manager).await,
    Event::ProgramStatusChanged { record, .. }
      if record.id.as_deref() == Some("job00/child")
  ));
  assert_eq!(
    read(&mut feed, manager).await,
    Event::ProgramStatusRemoved {
      terminal_id: pane.id.clone(),
      ids: vec![Some("job00".into()), Some("job00/child".into())],
      reason: StatusRemoval::Clear,
    }
  );
}
