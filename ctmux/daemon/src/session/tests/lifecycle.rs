use super::{PtyViewFixture, lock};
use crate::session::{PaneMoveError, SessionControlError, registry_checkpoint::RegistryCheckpoint};
use ctmux_proto::{
  EventScope, EventTopic, FloatBounds, PaneAction, PaneEdit, PaneGuard, PaneSide,
  SubscriptionEvent, TerminalRemoval, ViewInfo, ViewLayout,
};
use std::{sync::Arc, time::Duration};

fn request(id: &str, action: PaneAction) -> PaneEdit {
  PaneEdit {
    terminal_id: id.into(),
    action,
    source: None,
    destination: None,
  }
}

fn guard(view: &ViewInfo, token: &str) -> PaneGuard {
  PaneGuard {
    view_id: view.view_id.clone(),
    expected_revision: view.revision,
    attachment_token: Some(token.into()),
  }
}

fn beside(id: &str) -> PaneAction {
  PaneAction::Move {
    anchor_id: id.into(),
    side: PaneSide::Below,
    percent: 40,
  }
}

fn undo(id: &str, ticket: &str) -> PaneEdit {
  request(
    id,
    PaneAction::Undo {
      ticket: ticket.into(),
    },
  )
}

#[tokio::test]
async fn cross_view_move_checks_both_guards_and_follows_the_same_live_terminal_once() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let [anchor, mover, sibling] = fixture.terminals.as_slice() else {
    unreachable!()
  };
  let dest = manager
    .promote_terminal(&anchor.id, Some("logs".into()))
    .unwrap();
  let initial = manager.view("rollback").unwrap();
  let source_owner = mover.create_attachment(true, true);
  let dest_owner = anchor.create_attachment(false, true);
  let moved_pid = mover.child.pid();
  mover.append_output(b"marker\r\n\x1b]7501;state=blocked:kind=permission:id=tests\x07");
  let mut edit = request(&mover.id, beside(&anchor.id));
  assert!(matches!(
    manager.edit_pane(&edit),
    Err(PaneMoveError::Control(
      SessionControlError::LayoutLeaseRequired
    ))
  ));
  edit.source = Some(guard(&initial, &source_owner.attachment_token));
  edit.destination = edit.source.clone();
  assert!(manager.edit_pane(&edit).is_err());
  edit.destination = Some(guard(&dest, &source_owner.attachment_token));
  assert!(matches!(
    manager.edit_pane(&edit),
    Err(PaneMoveError::Control(
      SessionControlError::LayoutLeaseRequired
    ))
  ));
  edit.destination = Some(guard(&dest, &dest_owner.attachment_token));
  edit.destination.as_mut().unwrap().expected_revision += 1;
  assert!(manager.edit_pane(&edit).is_err());
  edit.destination.as_mut().unwrap().expected_revision -= 1;
  assert_eq!(manager.view("logs").unwrap(), dest);
  assert_eq!(manager.view("rollback").unwrap().revision, initial.revision);

  let mut feed = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: mover.id.clone(),
      },
      vec![EventTopic::Layout, EventTopic::Status],
    )
    .unwrap();
  while !matches!(*feed.next(manager).await, SubscriptionEvent::SnapshotEnd) {}
  let reply = manager.edit_pane(&edit).unwrap();
  assert_eq!(reply.session_id, dest.session_id);
  assert_eq!(reply.revision, dest.revision + 1);
  let source = manager.view("rollback").unwrap();
  assert_eq!(source.revision, initial.revision + 1);
  assert_eq!(source.terminals.len(), 1);
  assert_eq!(source.terminals[0].terminal_id, sibling.id);
  let target = manager.view("logs").unwrap();
  assert_eq!(target.panes[1].terminal_id, mover.id);
  assert_eq!(target.panes[1].top, target.panes[0].rows + 1);
  assert!(target.panes[1].rows < target.panes[0].rows);
  assert_eq!(manager.list().len(), 2);
  let same = manager.resolve(&mover.id).unwrap();
  assert!(Arc::ptr_eq(&same, mover));
  assert_eq!(same.child.pid(), moved_pid);
  assert!(same.owns_input_lease(&source_owner.attachment_id));
  assert!(
    anchor
      .layout_lease_status(&dest_owner.attachment_id)
      .owned_by_client
  );
  assert!(
    !sibling
      .layout_lease_status(&source_owner.attachment_id)
      .owned_by_client
  );
  assert_eq!(
    same
      .shell_state_for_inspection()
      .program_status
      .unwrap()
      .records
      .len(),
    1
  );
  assert!(
    matches!(feed.next(manager).await.as_ref(), SubscriptionEvent::TerminalMoved {session_id, ..} if session_id == &dest.session_id)
  );
  assert!(
    matches!(feed.next(manager).await.as_ref(), SubscriptionEvent::ViewChanged {revision, ..} if *revision == target.revision)
  );
  assert!(manager.edit_pane(&edit).is_err());
}

#[test]
fn failed_late_pty_resize_rolls_back_every_size_and_publishes_neither_view() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let [anchor, mover, sibling] = fixture.terminals.as_slice() else {
    unreachable!()
  };
  let dest = manager
    .promote_terminal(&anchor.id, Some("logs".into()))
    .unwrap();
  let initial = manager.view("rollback").unwrap();
  let source_updates = sibling.subscribe_view();
  let dest_updates = anchor.subscribe_view();
  let master = lock(&mover.master).take();
  let result = manager.edit_pane(&request(&mover.id, beside(&anchor.id)));
  *lock(&mover.master) = master;
  assert!(result.is_err());
  assert_eq!(manager.view("rollback").unwrap(), initial);
  assert_eq!(manager.view("logs").unwrap(), dest);
  assert!(!source_updates.has_changed().unwrap());
  assert!(!dest_updates.has_changed().unwrap());
}

#[test]
fn legacy_swaps_can_update_the_grid_but_cannot_move_overlays_or_change_membership() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let floating_id = &fixture.terminals[0].id;
  manager
    .edit_pane(&request(
      floating_id,
      PaneAction::Float {
        bounds: FloatBounds::default(),
      },
    ))
    .unwrap();
  let view = manager.view("rollback").unwrap();
  let mut layout = view.layout.clone();
  let ViewLayout::Layers {
    tiled: Some(grid), ..
  } = &mut layout
  else {
    unreachable!()
  };
  let ViewLayout::Split { children, .. } = grid.as_mut() else {
    unreachable!()
  };
  children.swap(0, 1);
  let swapped = manager
    .update_view("rollback", view.revision, layout.clone())
    .unwrap();
  assert_eq!(swapped.panes[0].terminal_id, view.panes[1].terminal_id);
  assert_eq!(swapped.panes[2], view.panes[2]);
  let ViewLayout::Layers { floating, .. } = &mut layout else {
    unreachable!()
  };
  floating[0].bounds.left = 1;
  assert!(
    manager
      .update_view("rollback", swapped.revision, layout)
      .is_err()
  );
  assert_eq!(manager.view("rollback").unwrap(), swapped);
}

#[test]
fn layers_preserve_membership_size_and_order_even_when_no_grid_remains() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let [first, second, third] = fixture.terminals.as_slice() else {
    unreachable!()
  };
  let float = PaneAction::Float {
    bounds: FloatBounds::default(),
  };
  let place = |id: &str, action| manager.edit_pane(&request(id, action)).unwrap();
  let initial = manager.view("rollback").unwrap();
  assert!(
    manager
      .edit_pane(&request(&first.id, beside(&first.id)))
      .is_err()
  );
  assert!(
    manager
      .edit_pane(&request(
        &first.id,
        PaneAction::Float {
          bounds: FloatBounds {
            left: 99,
            ..FloatBounds::default()
          }
        }
      ))
      .is_err()
  );
  assert_eq!(manager.view("rollback").unwrap(), initial);
  place(&first.id, float.clone());
  place(&second.id, float.clone());
  place(&first.id, float.clone());
  let view = manager.view("rollback").unwrap();
  assert_eq!(view.panes[0].columns, initial.canvas_size.columns);
  assert_eq!(view.panes[2].terminal_id, first.id);
  assert_eq!(view.revision, initial.revision + 3);
  assert_eq!(place(&first.id, float).revision, view.revision);
  assert!(
    manager
      .edit_pane(&request(&third.id, beside(&first.id)))
      .is_err()
  );
  assert!(
    manager
      .update_view("rollback", view.revision, initial.layout)
      .is_err()
  );
  let first_size = first.info().terminal_size;
  place(&first.id, PaneAction::Detach);
  place(&third.id, PaneAction::Detach);
  let detached = place(&second.id, PaneAction::Detach);
  assert_eq!(
    place(&first.id, PaneAction::Detach).revision,
    detached.revision
  );
  let parked = manager.view("rollback").unwrap();
  assert_eq!(parked.panes, []);
  assert_eq!(parked.visible_panes(), []);
  assert_eq!(parked.terminals.len(), 3);
  assert_eq!(manager.list().len(), 1);
  assert_eq!(first.info().terminal_size, first_size);
  assert!(manager.resolve(&first.id).unwrap().is_running());
  let archive = manager
    .capture_workspace()
    .unwrap()
    .archive_session(&parked.session_id, 0)
    .unwrap();
  assert_eq!(archive.info.layout.as_ref(), Some(&parked.layout));
  assert_eq!(archive.panes.len(), 3);
  RegistryCheckpoint::capture(manager).unwrap();
  place(&third.id, PaneAction::Dock);
  place(&first.id, beside(&third.id));
  let view = manager.view("rollback").unwrap();
  assert_eq!(view.panes.len(), 2);
  assert_eq!(view.layout.detached(), std::slice::from_ref(&second.id));
  place(&second.id, PaneAction::Dock);
  assert_eq!(
    manager.view("rollback").unwrap().layout.detached(),
    &[] as &[String]
  );
}

#[tokio::test]
async fn close_hides_the_process_revokes_old_attachments_and_restores_exactly_once() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[1];
  let pid = pane.child.pid();
  pane.append_output(b"before undo\r\n");
  let initial = manager.view("rollback").unwrap();
  let attachment = pane.create_attachment(true, true);
  let mut close = request(&pane.id, PaneAction::Close);
  close.source = Some(guard(&initial, &attachment.attachment_token));
  let mut feed = manager
    .subscribe_events(
      EventScope::Terminal {
        terminal_id: pane.id.clone(),
      },
      vec![EventTopic::Lifecycle],
    )
    .unwrap();
  while !matches!(*feed.next(manager).await, SubscriptionEvent::SnapshotEnd) {}
  let reply = manager.edit_pane(&close).unwrap();
  let ticket = reply.undo.unwrap().ticket;
  assert!(matches!(
    *feed.next(manager).await,
    SubscriptionEvent::TerminalRemoved {
      reason: TerminalRemoval::Closed,
      exit_code: None,
      ..
    }
  ));
  assert_eq!(*feed.next(manager).await, SubscriptionEvent::ScopeEnded);
  assert!(pane.is_running());
  assert!(manager.resolve(&pane.id).is_err());
  assert!(!pane.owns_input_lease(&attachment.attachment_id));
  assert!(
    pane
      .resume_attachment(&attachment.attachment_token)
      .is_none()
  );
  assert!(
    pane
      .create_peer_attachment(
        true,
        true,
        super::presence::AttachmentPeer::legacy("late", "1")
      )
      .is_none()
  );
  assert!(attachment.superseded.has_changed().is_err());
  assert!(manager.edit_pane(&undo(&pane.id, "other-client")).is_err());
  assert!(RegistryCheckpoint::capture(manager).is_err());
  let saved = manager.capture_workspace().unwrap();
  let json = serde_json::to_string(&saved).unwrap();
  assert!(!json.contains(&ticket));
  assert!(!json.contains(&pane.id));
  assert!(saved.held.contains(&pane.id));
  assert_eq!(manager.view("rollback").unwrap().terminals.len(), 2);
  pane.append_output(b"still running\r\n");
  let restored = manager.edit_pane(&undo(&pane.id, &ticket)).unwrap();
  assert!(restored.undo.is_none());
  for lease in [
    ctmux_proto::LeaseKind::Input,
    ctmux_proto::LeaseKind::Layout,
  ] {
    assert!(
      !pane
        .acquire_lease(&attachment.attachment_id, lease)
        .owned_by_client
    );
  }
  assert_eq!(restored.revision, initial.revision + 2);
  assert_eq!(manager.view("rollback").unwrap().layout, initial.layout);
  assert_eq!(manager.resolve(&pane.id).unwrap().child.pid(), pid);
  assert!(pane.info().next_sequence > initial.terminals[1].next_sequence);
  assert!(manager.edit_pane(&undo(&pane.id, &ticket)).is_err());
}

#[tokio::test]
async fn moving_a_loan_preserves_its_deadline_and_undo_restores_no_owners() {
  use crate::session::InputAction;
  use ctmux_proto::{BorrowTimeout, InputDecision, InputRequest};

  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[1];
  let anchor = &fixture.terminals[0];
  manager
    .promote_terminal(&anchor.id, Some("logs".into()))
    .unwrap();
  let lender = pane.create_attachment(true, false);
  let agent = pane.create_attachment(false, false);
  for viewer in [&lender, &agent] {
    pane.mark_attached(&viewer.attachment_token, viewer.generation);
  }
  let pending = pane
    .input_action(
      &agent.attachment_token,
      agent.generation,
      InputAction::Request {
        request: InputRequest::Borrow {
          timeout: BorrowTimeout::IdleMs(30_000),
        },
        expected_revision: 0,
      },
    )
    .unwrap();
  let request_id = pending.input_control.unwrap().pending.unwrap().request_id;
  pane
    .input_action(
      &lender.attachment_token,
      lender.generation,
      InputAction::Respond {
        request_id,
        decision: InputDecision::Allow,
      },
    )
    .unwrap();
  let deadline = || lock(&pane.leases).loan.as_ref().unwrap().deadline;
  let original = deadline();
  manager
    .edit_pane(&request(&pane.id, beside(&anchor.id)))
    .unwrap();
  manager
    .edit_pane(&request(&pane.id, PaneAction::Detach))
    .unwrap();
  manager.send_pane(&pane.id, b"one-shot\r", false).unwrap();
  assert_eq!(deadline(), original);
  assert!(pane.owns_input_lease(&agent.attachment_id));

  let close = manager
    .edit_pane(&request(&pane.id, PaneAction::Close))
    .unwrap();
  manager
    .edit_pane(&undo(&pane.id, &close.undo.unwrap().ticket))
    .unwrap();
  assert!(lock(&pane.leases).loan.is_none());
  for viewer in [&lender, &agent] {
    assert!(pane.resume_attachment(&viewer.attachment_token).is_none());
  }
  manager.send_pane(&pane.id, b"after undo\r", true).unwrap();
  assert!(
    pane
      .create_attachment(true, false)
      .leases
      .input
      .owned_by_client
  );
}

#[tokio::test]
async fn guarded_send_observes_a_due_loan_before_the_timer_task_runs() {
  use crate::session::{InputAction, SessionManagerError};
  use ctmux_proto::{BorrowTimeout, InputRequest};

  let fixture = PtyViewFixture::new();
  let pane = &fixture.terminals[0];
  let agent = pane.create_attachment(false, false);
  pane.mark_attached(&agent.attachment_token, agent.generation);
  let grant = pane
    .input_action(
      &agent.attachment_token,
      agent.generation,
      InputAction::Request {
        request: InputRequest::Borrow {
          timeout: BorrowTimeout::DurationMs(30_000),
        },
        expected_revision: 0,
      },
    )
    .unwrap();
  assert!(grant.owned_by_client);
  let send = || fixture.manager.send_pane(&pane.id, b"guarded\r", true);
  assert!(matches!(send(), Err(SessionManagerError::InputLeaseHeld)));

  // No lender and no yield to the deadline task. The write itself must
  // finish the due return before evaluating the guard.
  lock(&pane.leases).loan.as_mut().unwrap().deadline = tokio::time::Instant::now();
  send().unwrap();
  assert!(!pane.owns_input_lease(&agent.attachment_id));
}

#[tokio::test]
async fn undo_after_an_intervening_edit_leaves_the_new_grid_intact() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let [first, second, third] = fixture.terminals.as_slice() else {
    unreachable!()
  };
  let ticket = manager
    .edit_pane(&request(&first.id, PaneAction::Close))
    .unwrap()
    .undo
    .unwrap()
    .ticket;
  manager
    .edit_pane(&request(&third.id, beside(&second.id)))
    .unwrap();
  let changed = manager.view("rollback").unwrap();
  manager.edit_pane(&undo(&first.id, &ticket)).unwrap();
  let restored = manager.view("rollback").unwrap();
  assert_eq!(changed.layout.tiled(), restored.layout.tiled());
  assert_eq!(changed.panes, restored.panes);
  assert_eq!(restored.layout.detached(), std::slice::from_ref(&first.id));
}

#[tokio::test]
async fn last_pane_can_return_and_an_earlier_close_timer_cannot_kill_it() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let pane = &fixture.terminals[0];
  let root = manager
    .promote_terminal(&pane.id, Some("single".into()))
    .unwrap();
  let close = request(&pane.id, PaneAction::Close);
  let reply = manager
    .edit_pane_with_timeout(&close, Duration::from_millis(200))
    .unwrap();
  assert!(manager.view("single").is_err());
  assert_eq!(manager.session_count(), 3);
  let first = undo(&pane.id, &reply.undo.unwrap().ticket);
  manager.edit_pane(&first).unwrap();
  let restored = manager.view("single").unwrap();
  assert_eq!(restored.view_id, root.view_id);
  assert_eq!(restored.session_id, root.session_id);
  let reply = manager.edit_pane(&close).unwrap();
  tokio::time::sleep(Duration::from_millis(250)).await;
  assert!(manager.edit_pane(&first).is_err());
  assert!(pane.is_running());
  manager
    .edit_pane(&undo(&pane.id, &reply.undo.unwrap().ticket))
    .unwrap();
  let reply = manager
    .edit_pane_with_timeout(&close, Duration::from_millis(25))
    .unwrap();
  tokio::time::timeout(Duration::from_secs(4), async {
    while manager.session_count() != 2 {
      manager.changed().await;
    }
  })
  .await
  .unwrap();
  assert!(!pane.is_running());
  assert!(
    manager
      .edit_pane(&undo(&pane.id, &reply.undo.unwrap().ticket))
      .is_err()
  );
}

#[tokio::test]
async fn moving_the_last_member_ends_only_the_empty_source_scope() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let mover = &fixture.terminals[1];
  let source = manager
    .promote_terminal(&mover.id, Some("one".into()))
    .unwrap();
  manager
    .edit_pane(&request(&mover.id, PaneAction::Detach))
    .unwrap();
  let mut feed = manager
    .subscribe_events(
      EventScope::Session {
        session: source.session_id.clone(),
      },
      vec![EventTopic::Layout],
    )
    .unwrap();
  while !matches!(*feed.next(manager).await, SubscriptionEvent::SnapshotEnd) {}
  manager
    .edit_pane(&request(&mover.id, beside(&fixture.terminals[0].id)))
    .unwrap();
  assert!(manager.view(&source.session_id).is_err());
  assert_eq!(manager.list().len(), 1);
  assert!(matches!(
    *feed.next(manager).await,
    SubscriptionEvent::TerminalRemoved {
      reason: TerminalRemoval::Moved,
      ..
    }
  ));
  assert_eq!(*feed.next(manager).await, SubscriptionEvent::ScopeEnded);
  assert_eq!(manager.view("rollback").unwrap().terminals.len(), 3);
}

#[tokio::test]
async fn out_of_order_undo_cannot_rewind_a_retired_view_or_revive_a_killed_member() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let [first, second, third] = fixture.terminals.as_slice() else {
    unreachable!()
  };
  let close = |id| manager.edit_pane(&request(id, PaneAction::Close)).unwrap();
  let original = close(&first.id);
  manager.rename("rollback", "renamed".into()).unwrap();
  let next = close(&second.id);
  let last = close(&third.id);
  assert!(manager.view("renamed").is_err());
  let recovered = manager
    .edit_pane(&undo(&first.id, &original.undo.unwrap().ticket))
    .unwrap();
  assert_eq!(recovered.view_id, last.view_id);
  assert!(recovered.revision > last.revision);
  assert_eq!(
    manager.view("renamed").unwrap().terminals[0].terminal_id,
    first.id
  );
  assert!(manager.resolve(&second.id).is_err());
  let killed = manager.resolve_for_kill(&second.id).unwrap();
  assert!(Arc::ptr_eq(&killed, second));
  killed.kill().unwrap();
  assert!(
    manager
      .edit_pane(&undo(&second.id, &next.undo.unwrap().ticket))
      .is_err()
  );
  let recovered = manager
    .edit_pane(&undo(&third.id, &last.undo.unwrap().ticket))
    .unwrap();
  let view = manager.view("renamed").unwrap();
  assert_eq!(view.revision, recovered.revision);
  assert_eq!(view.layout.detached(), std::slice::from_ref(&third.id));
}

#[tokio::test]
async fn failed_workspace_save_returns_a_closed_pane_to_its_live_view() {
  let fixture = PtyViewFixture::new();
  let manager = &fixture.manager;
  let owner = fixture.terminals[0].create_attachment(false, true);
  let pane = &fixture.terminals[1];
  let before = manager.view("rollback").unwrap();
  let mut close = request(&pane.id, PaneAction::Close);
  close.source = Some(guard(&before, &owner.attachment_token));
  let result = manager.edit_pane_and_save(close, || {
    assert!(manager.resolve(&pane.id).is_err());
    Err(std::io::Error::other("simulated save failure"))
  });
  assert!(matches!(
    result,
    Err(PaneMoveError::Control(SessionControlError::Io(_)))
  ));
  let restored = manager.view("rollback").unwrap();
  assert_eq!(restored.layout, before.layout);
  assert!(restored.revision > before.revision);
  assert!(Arc::ptr_eq(&manager.resolve(&pane.id).unwrap(), pane));
  assert!(pane.is_running());
  assert_eq!(lock(&manager.inner.registry).held.len(), 0);
}
