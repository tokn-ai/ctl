use super::*;
use ctmux_proto::{BorrowTimeout, InputDecision, InputOutcome, InputRequest};

async fn request(
  stream: &mut UnixStream,
  mode: InputRequest,
  revision: u64,
) -> TestResult<LeaseStatus> {
  write_frame(
    stream,
    &ClientMessage::RequestInput {
      request: mode,
      expected_revision: revision,
    },
  )
  .await?;
  lease_status_response(stream, LeaseKind::Input).await
}

async fn decide(
  stream: &mut UnixStream,
  id: u64,
  decision: InputDecision,
) -> TestResult<LeaseStatus> {
  write_frame(
    stream,
    &ClientMessage::RespondInput {
      request_id: id,
      decision,
    },
  )
  .await?;
  lease_status_response(stream, LeaseKind::Input).await
}

async fn notification(stream: &mut UnixStream) -> TestResult<LeaseStatus> {
  // A quiet pane can legitimately have no other traffic for the full veto window.
  timeout(Duration::from_secs(8), async {
    loop {
      match read_server_frame(stream, PROTOCOL_VERSION)
        .await?
        .ok_or("unexpected disconnect")?
      {
        ServerMessage::LeaseStatus {
          lease: LeaseKind::Input,
          status,
          notification,
        } => {
          assert!(notification, "duplicate direct input reply");
          return Ok(status);
        }
        ServerMessage::Output { sequence_end, .. } => {
          acknowledge_output(stream, sequence_end).await?;
        }
        ServerMessage::Checkpoint { checkpoint, .. } => {
          acknowledge_output(stream, checkpoint.sequence).await?;
        }
        ServerMessage::Error { message, .. } => return Err(message.into()),
        _ => {}
      }
    }
  })
  .await?
}

fn proposal(status: &LeaseStatus, by_client: bool) -> u64 {
  let pending = status
    .input_control
    .as_ref()
    .unwrap()
    .pending
    .as_ref()
    .unwrap();
  assert_eq!(pending.by_client, by_client);
  assert!(pending.remaining_ms > 0 && pending.remaining_ms <= ctmux_proto::INPUT_VETO_MS);
  pending.request_id
}

async fn type_line(stream: &mut UnixStream, revision: u64, data: &[u8]) -> TestResult {
  write_frame(
    stream,
    &ClientMessage::InputForLease {
      revision,
      terminal_reply: false,
      data: data.into(),
    },
  )
  .await?;
  Ok(())
}

async fn legacy_input(stream: &mut UnixStream, data: &[u8]) -> TestResult {
  write_frame(stream, &ClientMessage::Input { data: data.into() }).await?;
  Ok(())
}

// The first input status on this connection must be the direct reply. Legacy
// writers never see an unsolicited proposal or the new input_control fields.
async fn check_legacy_input(stream: &mut UnixStream, owned: bool) -> TestResult {
  write_frame(
    stream,
    &ClientMessage::AcquireLease {
      lease: LeaseKind::Input,
    },
  )
  .await?;
  loop {
    if let ServerMessage::LeaseStatus {
      lease: LeaseKind::Input,
      status,
      notification,
    } = presented_message(stream).await?
    {
      assert!(!notification);
      assert!(status.input_control.is_none());
      assert_lease_status(&status, true, owned);
      return Ok(());
    }
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_writers_can_veto_by_typing_or_yield_to_a_quiet_acquisition() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(
    &socket,
    "legacy-writer",
    r#"while IFS= read -r line; do printf 'received:%s\n' "$line"; done"#,
  )
  .await?;
  let mut old = attach_legacy_delivery_viewer(
    &socket,
    &session.session_id,
    0,
    ctmux_proto::CONTRACT_V1_5_31,
  )
  .await?;
  check_legacy_input(&mut old, true).await?;
  let (mut agent, _) = attach_session(&socket, &session.session_id, None, false, false).await?;
  let first = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  check_legacy_input(&mut old, true).await?;
  for frame in [
    ClientMessage::RequestInput {
      request: InputRequest::Acquire,
      expected_revision: 0,
    },
    ClientMessage::RespondInput {
      request_id: first,
      decision: InputDecision::Allow,
    },
    ClientMessage::InputForLease {
      revision: 0,
      data: vec![1],
      terminal_reply: true,
    },
  ] {
    write_frame(&mut old, &frame).await?;
    expect_error(&mut old, ErrorCode::InvalidRequest).await?;
  }
  legacy_input(&mut old, b"typing\n").await?;
  let veto = notification(&mut agent).await?;
  assert_eq!(
    veto.input_control.unwrap().outcome,
    Some(InputOutcome::OwnerActive)
  );
  read_output_until(&mut old, b"received:typing").await?;

  let started = Instant::now();
  let second = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  assert_ne!(first, second);
  legacy_input(&mut old, b"").await?;
  heartbeat(&mut old, 1).await?;
  let granted = notification(&mut agent).await?;
  assert!(started.elapsed() >= Duration::from_millis(u64::from(ctmux_proto::INPUT_VETO_MS)));
  assert_lease_status(&granted, true, true);
  check_legacy_input(&mut old, false).await?;
  legacy_input(&mut old, b"blocked-").await?;
  expect_error(&mut old, ErrorCode::InputLeaseRequired).await?;
  type_line(&mut agent, granted.input_revision(), b"agent\n").await?;
  read_output_until(&mut old, b"received:agent").await?;
  assert!(!release_lease(&mut agent, LeaseKind::Input).await?.held);
  check_legacy_input(&mut old, true).await?;
  let released = release_lease(&mut old, LeaseKind::Input).await?;
  assert!(!released.held && released.input_control.is_none());
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "legacy input daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_lenders_can_veto_a_borrow_but_typing_does_not_reclaim_an_active_loan() -> TestResult
{
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(
    &socket,
    "legacy-lender",
    r#"while IFS= read -r line; do printf 'received:%s\n' "$line"; done"#,
  )
  .await?;
  let mut old = attach_legacy_delivery_viewer(
    &socket,
    &session.session_id,
    0,
    ctmux_proto::CONTRACT_V1_4_26,
  )
  .await?;
  check_legacy_input(&mut old, true).await?;
  let (mut agent, _) = attach_session(&socket, &session.session_id, None, false, false).await?;
  let borrow = InputRequest::Borrow {
    timeout: BorrowTimeout::IdleMs(10_000),
  };
  proposal(&request(&mut agent, borrow, 0).await?, true);
  legacy_input(&mut old, b"keep\n").await?;
  let veto = notification(&mut agent).await?;
  assert_eq!(
    veto.input_control.unwrap().outcome,
    Some(InputOutcome::OwnerActive)
  );
  read_output_until(&mut old, b"received:keep").await?;

  proposal(&request(&mut agent, borrow, 0).await?, true);
  let granted = notification(&mut agent).await?;
  assert!(granted.owned_by_client && granted.input_control.as_ref().unwrap().borrowed.is_some());
  check_legacy_input(&mut old, false).await?;
  legacy_input(&mut old, b"blocked-").await?;
  expect_error(&mut old, ErrorCode::InputLeaseRequired).await?;
  type_line(&mut agent, granted.input_revision(), b"borrowed\n").await?;
  read_output_until(&mut old, b"received:borrowed").await?;
  let returned = release_lease(&mut agent, LeaseKind::Input).await?;
  assert_lease_status(&returned, true, false);
  legacy_input(&mut old, b"returned\n").await?;
  read_output_until(&mut old, b"received:returned").await?;
  check_legacy_input(&mut old, true).await?;

  // A disconnected writer cannot veto by typing, even on a legacy contract.
  let revision = returned.input_revision();
  proposal(&request(&mut agent, borrow, revision).await?, true);
  drop(old);
  let cancelled = notification(&mut agent).await?;
  assert_eq!(
    cancelled.input_control.unwrap().outcome,
    Some(InputOutcome::Cancelled)
  );
  let unavailable = request(&mut agent, borrow, revision).await?;
  assert_eq!(
    unavailable.input_control.unwrap().outcome,
    Some(InputOutcome::Unavailable)
  );
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "legacy loan daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_shot_sends_from_1_5_34_do_not_veto_or_claim_an_input_handoff() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(
    &socket,
    "send-during-handoff",
    r#"while IFS= read -r line; do printf 'received:%s\n' "$line"; done"#,
  )
  .await?;
  let (mut owner, _) = attach_session(&socket, &session.session_id, None, true, false).await?;
  let (mut agent, _) = attach_session(&socket, &session.session_id, None, false, false).await?;
  let borrow = InputRequest::Borrow {
    timeout: BorrowTimeout::IdleMs(30_000),
  };
  let id = proposal(&request(&mut agent, borrow, 0).await?, true);
  let send = |if_idle| {
    historical_view_request(
      &socket,
      ctmux_proto::CONTRACT_V1_5_34,
      ClientMessage::SendPane {
        terminal_id: session.terminal_id.clone(),
        data: ctmux_proto::PaneInput("one-shot\r".into()),
        if_idle,
      },
    )
  };
  assert!(matches!(send(false).await?, ServerMessage::PaneSent { .. }));
  read_output_until(&mut owner, b"received:one-shot").await?;
  let lent = decide(&mut owner, id, InputDecision::Allow).await?;
  assert!(lent.input_control.unwrap().borrowed.unwrap().lent_by_client);
  let grant = notification(&mut agent).await?;
  assert!(grant.owned_by_client);
  assert!(matches!(
    send(true).await?,
    ServerMessage::Error {
      code: ErrorCode::InputLeaseHeld,
      ..
    }
  ));
  type_line(&mut agent, grant.input_revision(), b"borrowed\n").await?;
  read_output_until(&mut owner, b"received:borrowed").await?;
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "pane input daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnected_requesters_cancel_and_disconnected_borrowers_keep_their_deadline()
-> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(&socket, "disconnected-agent", "IFS= read -r line").await?;
  let (mut owner, _) = attach_session(&socket, &session.session_id, None, true, false).await?;
  let (mut agent, attached) =
    attach_session(&socket, &session.session_id, None, false, false).await?;
  let ServerMessage::Attached {
    attachment_token, ..
  } = attached
  else {
    panic!("expected attachment")
  };
  write_frame(
    &mut agent,
    &ClientMessage::RequestInput {
      request: InputRequest::Borrow {
        timeout: BorrowTimeout::IdleMs(0),
      },
      expected_revision: 0,
    },
  )
  .await?;
  expect_error(&mut agent, ErrorCode::InvalidRequest).await?;
  let first = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  assert_eq!(proposal(&notification(&mut owner).await?, false), first);
  drop(agent);
  let cancelled = notification(&mut owner).await?;
  assert!(cancelled.owned_by_client && cancelled.input_control.is_none());
  let (mut agent, _) =
    resume_attachment(&socket, &session.session_id, &attachment_token, None).await?;
  let mode = InputRequest::Borrow {
    timeout: BorrowTimeout::DurationMs(500),
  };
  let id = proposal(&request(&mut agent, mode, 0).await?, true);
  let start = Instant::now();
  decide(&mut owner, id, InputDecision::Allow).await?;
  assert!(notification(&mut agent).await?.owned_by_client);
  drop(agent);
  let returned = notification(&mut owner).await?;
  assert!(start.elapsed() >= Duration::from_millis(500));
  assert!(returned.owned_by_client);
  let (_agent, info) =
    resume_attachment(&socket, &session.session_id, &attachment_token, None).await?;
  let ServerMessage::Attached { input_lease, .. } = info else {
    panic!("expected attachment")
  };
  assert!(!input_lease.owned_by_client);
  assert_eq!(
    input_lease.input_control.unwrap().outcome,
    Some(InputOutcome::TimedOut)
  );
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "disconnected input daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_negotiation_broadcasts_a_single_vetoable_request_and_keeps_shell_input() -> TestResult
{
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(
    &socket,
    "typing-veto",
    r#"while IFS= read -r line; do printf 'received:%s\n' "$line"; done"#,
  )
  .await?;
  let (mut owner, _) = attach_session(&socket, &session.session_id, None, true, true).await?;
  let (mut agent, _) = attach_session(&socket, &session.session_id, None, false, false).await?;
  let (mut observer, _) = attach_session(&socket, &session.session_id, None, true, false).await?;
  let pending = request(&mut agent, InputRequest::Acquire, 0).await?;
  assert_lease_status(&pending, true, false);
  let first = proposal(&pending, true);
  let announced = notification(&mut owner).await?;
  assert_lease_status(&announced, true, true);
  assert_eq!(proposal(&announced, false), first);
  assert_eq!(proposal(&notification(&mut observer).await?, false), first);
  let busy = request(&mut observer, InputRequest::Acquire, 0).await?;
  assert_eq!(
    busy.input_control.unwrap().outcome,
    Some(InputOutcome::Busy)
  );
  let refused = decide(&mut observer, first, InputDecision::Allow).await?;
  assert_eq!(
    refused.input_control.unwrap().outcome,
    Some(InputOutcome::Unavailable)
  );
  write_frame(
    &mut owner,
    &ClientMessage::InputForLease {
      revision: 0,
      data: b"reply-".to_vec(),
      terminal_reply: true,
    },
  )
  .await?;
  heartbeat(&mut owner, 1).await?;
  write_frame(
    &mut owner,
    &ClientMessage::Input {
      data: b"typing\n".to_vec(),
    },
  )
  .await?;
  let veto = notification(&mut agent).await?;
  assert_eq!(
    veto.input_control.unwrap().outcome,
    Some(InputOutcome::OwnerActive)
  );
  read_output_until(&mut owner, b"received:reply-typing").await?;

  // An unrelated request must not replay this agent's earlier refusal.
  let other = proposal(
    &request(&mut observer, InputRequest::Acquire, 0).await?,
    true,
  );
  let update = notification(&mut agent).await?;
  assert_eq!(proposal(&update, false), other);
  assert_eq!(update.input_control.unwrap().outcome, None);
  decide(&mut observer, other, InputDecision::Cancel).await?;
  assert!(notification(&mut agent).await?.input_control.is_none());

  let second = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  assert_ne!(first, second);
  let declined = decide(&mut owner, second, InputDecision::Decline).await?;
  assert_lease_status(&declined, true, true);
  assert_eq!(
    notification(&mut agent)
      .await?
      .input_control
      .unwrap()
      .outcome,
    Some(InputOutcome::Declined)
  );
  let third = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  let cancelled = decide(&mut agent, third, InputDecision::Cancel).await?;
  assert_eq!(
    cancelled.input_control.unwrap().outcome,
    Some(InputOutcome::Cancelled)
  );
  let fourth = proposal(&request(&mut agent, InputRequest::Acquire, 0).await?, true);
  let allowed = decide(&mut owner, fourth, InputDecision::Allow).await?;
  assert_lease_status(&allowed, true, false);
  let granted = notification(&mut agent).await?;
  assert_lease_status(&granted, true, true);
  assert!(granted.input_control.as_ref().unwrap().borrowed.is_none());
  type_line(&mut agent, granted.input_revision(), b"agent\n").await?;
  read_output_until(&mut owner, b"received:agent").await?;
  assert!(
    acquire_lease(&mut owner, LeaseKind::Layout)
      .await?
      .owned_by_client
  );
  assert!(!release_lease(&mut agent, LeaseKind::Input).await?.held);
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "input negotiation daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_input_borrow_expires_without_polling_and_fences_old_keystrokes() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(
    &socket,
    "silent-borrow",
    "IFS= read -r line; printf 'received:%s\\n' \"$line\"",
  )
  .await?;
  let (mut owner, _) = attach_session(&socket, &session.session_id, None, true, true).await?;
  let (mut agent, _) = attach_session(&socket, &session.session_id, None, false, false).await?;
  let start = Instant::now();
  let timeout = BorrowTimeout::DurationMs(500);
  let id = proposal(
    &request(&mut agent, InputRequest::Borrow { timeout }, 0).await?,
    true,
  );
  assert_eq!(proposal(&notification(&mut owner).await?, false), id);
  let grant = notification(&mut agent).await?;
  assert!(start.elapsed() >= Duration::from_millis(u64::from(ctmux_proto::INPUT_VETO_MS)));
  assert_lease_status(&grant, true, true);
  let lent = notification(&mut owner).await?;
  assert!(lent.input_control.unwrap().borrowed.unwrap().lent_by_client);
  write_frame(
    &mut owner,
    &ClientMessage::Input {
      data: b"blocked".to_vec(),
    },
  )
  .await?;
  expect_error(&mut owner, ErrorCode::InputLeaseRequired).await?;
  let expired = notification(&mut agent).await?;
  assert_eq!(
    expired.input_control.unwrap().outcome,
    Some(InputOutcome::TimedOut)
  );
  let returned = notification(&mut owner).await?;
  assert_lease_status(&returned, true, true);
  write_frame(
    &mut owner,
    &ClientMessage::Input {
      data: b"old".to_vec(),
    },
  )
  .await?;
  expect_error(&mut owner, ErrorCode::InvalidRequest).await?;
  type_line(&mut owner, returned.input_revision(), b"fresh\n").await?;
  let output = wait_for_session_end(&mut owner).await?;
  assert!(contains_bytes(&output, b"received:fresh"));
  wait_for_daemon_exit(daemon, "input timer daemon did not exit").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_borrow_resumes_and_can_be_reclaimed_or_returned() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 64 * 1024, 4 * 1024);
  let session = create_shell_session(&socket, "borrow-resume", "IFS= read -r line").await?;
  let (mut owner, _) = attach_session(&socket, &session.session_id, None, true, true).await?;
  let (mut agent, attached) =
    attach_session(&socket, &session.session_id, None, false, false).await?;
  let ServerMessage::Attached {
    attachment_token, ..
  } = attached
  else {
    panic!("expected attachment")
  };
  let mode = InputRequest::Borrow {
    timeout: BorrowTimeout::IdleMs(10_000),
  };
  let id = proposal(&request(&mut agent, mode, 0).await?, true);
  let lent = decide(&mut owner, id, InputDecision::Allow).await?;
  let grant = notification(&mut agent).await?;
  drop(agent);
  let (mut resumed, info) =
    resume_attachment(&socket, &session.session_id, &attachment_token, None).await?;
  let ServerMessage::Attached { input_lease, .. } = info else {
    panic!("expected resumed attachment")
  };
  assert_eq!(input_lease.input_revision(), grant.input_revision());
  assert!(input_lease.input_control.unwrap().borrowed.is_some());
  let owner_status = request(&mut owner, InputRequest::Acquire, lent.input_revision()).await?;
  assert_lease_status(&owner_status, true, true);
  assert_eq!(
    notification(&mut resumed)
      .await?
      .input_control
      .unwrap()
      .outcome,
    Some(InputOutcome::Reclaimed)
  );
  let id = proposal(
    &request(&mut resumed, mode, owner_status.input_revision()).await?,
    true,
  );
  decide(&mut owner, id, InputDecision::Allow).await?;
  let second = notification(&mut resumed).await?;
  assert_ne!(second.input_revision(), grant.input_revision());
  type_line(&mut resumed, grant.input_revision(), b"old").await?;
  expect_error(&mut resumed, ErrorCode::InvalidRequest).await?;
  assert_lease_status(
    &release_lease(&mut resumed, LeaseKind::Input).await?,
    true,
    false,
  );
  assert_lease_status(&notification(&mut owner).await?, true, true);
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "input resume daemon did not exit").await
}
