use super::*;
use ctmux_proto::{CONTRACT_V1_5_35, OpeningRequest, TerminalHistoryManifest, TerminalHistoryRow};

fn opening(session: &str, rows: u64) -> OpeningRequest {
  OpeningRequest {
    request: ClientMessage::AttachSession {
      session: session.into(),
      resume_from: None,
      terminal_size: TerminalSize::default(),
      request_input_lease: false,
      request_layout_lease: false,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
    client_identity: None,
    history_rows: Some(rows),
  }
}

async fn verify(
  stream: &mut UnixStream,
  manifest: &TerminalHistoryManifest,
) -> TestResult<Vec<u8>> {
  use sha2::{Digest, Sha256};
  acknowledge_output(stream, manifest.sequence).await?;
  let bytes = read_history_bytes(stream, manifest, 4096).await?;
  assert_eq!(hex::encode(Sha256::digest(&bytes)), manifest.content_hash);
  let rows: Vec<TerminalHistoryRow> = serde_json::Deserializer::from_slice(&bytes)
    .into_iter()
    .collect::<Result<_, _>>()?;
  assert_eq!(rows.len() as u64, manifest.total_rows);
  assert!(rows.iter().all(|row| !row.styles.is_empty()));
  write_frame(
    stream,
    &ClientMessage::HistoryReceived {
      snapshot_id: manifest.snapshot_id.clone(),
      content_hash: manifest.content_hash.clone(),
    },
  )
  .await?;
  Ok(bytes)
}

async fn read_growth_delta(
  viewer: &mut UnixStream,
  small: &TerminalHistoryManifest,
  grown: &TerminalHistoryManifest,
  suffix: Vec<u8>,
) -> TestResult<Vec<u8>> {
  let delta = grown.delta.as_ref().ok_or("no incremental transfer")?;
  assert_eq!(delta.baseline_hash, small.content_hash);
  assert_eq!(delta.literal_bytes + small.total_bytes, grown.total_bytes);
  acknowledge_output(viewer, grown.sequence).await?;
  write_frame(
    viewer,
    &ClientMessage::HistoryDeltaRequest {
      snapshot_id: grown.snapshot_id.clone(),
      baseline_hash: small.content_hash.clone(),
      offset: 0,
      max_bytes: ctmux_proto::history_page_bytes(PROTOCOL_VERSION) as u64,
    },
  )
  .await?;
  let ServerMessage::HistoryPage {
    mut data,
    next_offset: None,
    ..
  } = raw_history_page(viewer).await?
  else {
    return Err("expected one delta page".into());
  };
  data.extend(suffix);
  Ok(data)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_viewers_grow_resume_and_exit_without_fetching_older_rows() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon_with_liveness(&socket, 64 * 1024, 4 * 1024, Duration::from_secs(5));
  let (session, mut owner) = create_styled_history(&socket).await?;

  let mut viewer = historical_connection(&socket, PROTOCOL_VERSION).await?;
  write_frame(&mut viewer, &opening(&session, 64)).await?;
  let ServerMessage::Attached {
    attachment_token,
    checkpoint: Some(screen),
    history_manifest: Some(small),
    history: Some(seed),
    input_lease,
    layout_lease,
    history_gap,
    ..
  } = raw_message(&mut viewer).await?
  else {
    return Err("missing window".into());
  };
  assert!(!input_lease.owned_by_client && !layout_lease.owned_by_client);
  assert!(!history_gap && !small.truncated && !seed.truncated);
  assert_eq!(small.total_rows, 64);
  assert_eq!(
    seed.lines.len() as u64 + small.first_line,
    small.total_lines
  );
  assert!(serde_json::to_vec(&seed.lines)?.len() <= 1024);
  assert!(small.deferred_rows > 64);
  let suffix = verify(&mut viewer, &small).await?;
  let (mut other, attached) = attach_raw(&socket, &session, false).await?;
  let ServerMessage::Attached {
    history_manifest: Some(full),
    ..
  } = attached
  else {
    return Err("missing full window".into());
  };
  assert_eq!(full.total_rows, small.total_rows + small.deferred_rows);
  assert_eq!(full.scrollback_limit, small.scrollback_limit);
  assert_eq!(full.deferred_rows, 0);
  let all = verify(&mut other, &full).await?;
  assert!(all.ends_with(&suffix));

  write_frame(
    &mut viewer,
    &ClientMessage::RequestCheckpoint {
      history_rows: Some(128),
    },
  )
  .await?;
  let (new_screen, grown) = raw_checkpoint(&mut viewer).await?;
  assert_eq!(new_screen, screen);
  assert_ne!(grown.snapshot_id, small.snapshot_id);
  assert_eq!(grown.total_rows, 128);
  assert_eq!(grown.deferred_rows + 128, full.total_rows);
  let data = read_growth_delta(&mut viewer, &small, &grown, suffix).await?;
  assert!(all.ends_with(&data));

  write_frame(
    &mut viewer,
    &ClientMessage::RequestCheckpoint { history_rows: None },
  )
  .await?;
  let (_, recovered) = raw_checkpoint(&mut viewer).await?;
  assert_eq!(recovered.total_rows, 128);
  drop(viewer);
  let mut resumed = historical_connection(&socket, PROTOCOL_VERSION).await?;
  write_frame(
    &mut resumed,
    &OpeningRequest {
      history_rows: Some(96),
      client_identity: None,
      request: ClientMessage::ResumeAttachment {
        session: session.clone(),
        attachment_token,
        resume_from: None,
        terminal_size: TerminalSize::default(),
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    },
  )
  .await?;
  let ServerMessage::Attached {
    history_manifest: Some(resumed_manifest),
    ..
  } = raw_message(&mut resumed).await?
  else {
    return Err("missing resume window".into());
  };
  assert_eq!(resumed_manifest.total_rows, 96);
  assert_eq!(resumed_manifest.deferred_rows + 96, full.total_rows);
  assert!(all.ends_with(&verify(&mut resumed, &resumed_manifest).await?));

  for stream in [&mut owner, &mut other] {
    write_frame(stream, &ClientMessage::Detach).await?;
    wait_for_detached(stream).await?;
  }
  kill_shell_session(&socket, &session).await?;
  wait_for_session_end(&mut resumed).await?;
  wait_for_daemon_exit(daemon, "daemon waited on deferred history").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budgets_are_bounded_and_require_negotiation_before_attachment() -> TestResult {
  let _guard = pty_test_lock().await;
  let directory = TestDirectory::new();
  let socket = directory.path.join("ctmux.sock");
  let daemon = spawn_daemon(&socket, 4096, 1024);
  let session = create_shell_session(&socket, "bad-window", "IFS= read -r line").await?;
  for (version, rows) in [
    (CONTRACT_V1_5_35, 64),
    (PROTOCOL_VERSION, 0),
    (PROTOCOL_VERSION, 10_001),
  ] {
    let mut viewer = historical_connection(&socket, version).await?;
    write_frame(&mut viewer, &opening(&session.session_id, rows)).await?;
    assert!(matches!(
      raw_message(&mut viewer).await?,
      ServerMessage::Error {
        code: ErrorCode::InvalidRequest,
        ..
      }
    ));
  }
  kill_shell_session(&socket, &session.session_id).await?;
  wait_for_daemon_exit(daemon, "window validation fixture did not exit").await
}
