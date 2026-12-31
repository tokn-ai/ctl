use super::*;
use ctmux_proto::{CONTRACT_V1_4_26, write_sized_server_frame};

const REDRAW: &[u8] = b"\r\x1b[2Kprogress";

fn screen_delta() -> ServerMessage {
  ServerMessage::ScreenDelta {
    sequence_start: 0,
    sequence_end: 64,
    data: REDRAW.to_vec(),
  }
}

async fn request_mode(
  control: &AttachmentControl,
  daemon: &mut tokio::io::DuplexStream,
  mode: DeliveryMode,
) {
  control.set_delivery_mode(mode).await.unwrap();
  assert_eq!(
    next_client_message(daemon).await,
    ClientMessage::SetDeliveryMode { mode }
  );
}

#[tokio::test]
async fn invalid_replacement_coverage_cannot_advance_or_invalidate_the_applied_cursor() {
  let (client, mut daemon) = tokio::io::duplex(4096);
  let attached = attached_session(5, None, ShellState::default());
  let (controller, _control, mut events) =
    AttachmentController::new(client, &attached, controller_options()).unwrap();
  let state = controller.state();
  let runner = tokio::spawn(controller.run());
  let (mut manifest, checkpoint, history, _) = history_sync::tests::fixture(
    10,
    "malformed",
    &[TerminalHistoryRow {
      text: "row".into(),
      wrapped: false,
      styles: vec![],
    }],
  );
  manifest.deferred_rows = manifest.scrollback_limit;
  write_frame(
    &mut daemon,
    &ServerMessage::Checkpoint {
      checkpoint,
      history: Box::new(history),
      history_manifest: Some(Box::new(manifest)),
      history_gap: false,
    },
  )
  .await
  .unwrap();
  assert!(matches!(
    runner.await.unwrap(),
    Err(ClientError::InvalidHistorySnapshot(_))
  ));
  assert_eq!(events.recv().await, None);
  assert_eq!(state.received_sequence(), 5);
  assert_eq!(state.resume_sequence(), Some(5));
}

#[tokio::test]
async fn window_requests_are_bounded_and_negotiated_independently_of_repair() {
  for version in [ctmux_proto::CONTRACT_V1_5_35, PROTOCOL_VERSION] {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.handshake_info.protocol_version = version;
    let (controller, control, _events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let runner = tokio::spawn(controller.run());
    for rows in [0, ctmux_proto::MAX_HISTORY_ROWS + 1] {
      assert!(matches!(
        control.request_history_rows(rows).await,
        Err(AttachmentCommandError::InvalidHistoryWindow)
      ));
      assert!(!control.try_request_history_rows(rows));
    }
    if version == PROTOCOL_VERSION {
      control.request_history_rows(256).await.unwrap();
      assert_eq!(
        next_client_message(&mut daemon).await,
        ClientMessage::RequestCheckpoint {
          history_rows: Some(256)
        }
      );
    } else {
      assert!(matches!(
        control.request_history_rows(256).await,
        Err(AttachmentCommandError::InvalidHistoryWindow)
      ));
      assert!(!control.try_request_history_rows(256));
    }
    control.request_checkpoint().await.unwrap();
    assert_eq!(
      next_client_message(&mut daemon).await,
      ClientMessage::RequestCheckpoint { history_rows: None }
    );
    drop(daemon);
    runner.await.unwrap().unwrap();
  }
}

#[tokio::test]
async fn a_delta_in_flight_after_returning_to_stream_advances_only_on_application() {
  let (client, mut daemon) = tokio::io::duplex(4096);
  let attached = attached_session(0, None, ShellState::default());
  let (controller, control, mut events) =
    AttachmentController::new(client, &attached, controller_options()).unwrap();
  let state = controller.state();
  let runner = tokio::spawn(controller.run());
  request_mode(&control, &mut daemon, DeliveryMode::State).await;
  request_mode(&control, &mut daemon, DeliveryMode::Stream).await;

  let wire_bytes = write_sized_server_frame(&mut daemon, &screen_delta(), PROTOCOL_VERSION)
    .await
    .unwrap();
  assert_eq!(
    next_attachment_event(&mut events).await,
    AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Repaint,
      sequence_start: 0,
      sequence_end: 64,
      data: REDRAW.to_vec(),
    }
  );
  assert_eq!(state.received_sequence(), 64);
  assert_eq!(state.resume_sequence(), Some(0));
  assert_eq!(state.statistics().pending_events, 1);
  assert_eq!(state.statistics().downloaded_bytes, wire_bytes as u64);

  write_sized_server_frame(
    &mut daemon,
    &ServerMessage::Output {
      sequence_start: 64,
      sequence_end: 65,
      data: vec![b'!'],
    },
    PROTOCOL_VERSION,
  )
  .await
  .unwrap();
  assert!(matches!(
    next_attachment_event(&mut events).await,
    AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Raw,
      sequence_end: 65,
      ..
    }
  ));
  assert_eq!(state.received_sequence(), 65);
  assert_eq!(state.statistics().pending_events, 2);
  for (sequence, pending) in [(64, 1), (65, 0)] {
    control.acknowledge_output(sequence).await.unwrap();
    assert_eq!(state.resume_sequence(), Some(sequence));
    assert_eq!(state.statistics().pending_events, pending);
    assert_eq!(
      next_client_message(&mut daemon).await,
      ClientMessage::PresentationApplied { sequence }
    );
  }
  drop(daemon);
  assert_eq!(runner.await.unwrap().unwrap().next_sequence, Some(65));
}

#[tokio::test]
async fn an_unrequested_delta_is_rejected_and_old_contracts_never_send_mode_changes() {
  for version in [PROTOCOL_VERSION, CONTRACT_V1_4_26] {
    let (client, mut daemon) = tokio::io::duplex(4096);
    let mut attached = attached_session(0, None, ShellState::default());
    attached.handshake_info.protocol_version = version;
    let (controller, control, mut events) =
      AttachmentController::new(client, &attached, controller_options()).unwrap();
    let state = controller.state();
    let runner = tokio::spawn(controller.run());
    if version == CONTRACT_V1_4_26 {
      control
        .set_delivery_mode(DeliveryMode::State)
        .await
        .unwrap();
      control
        .set_delivery_mode(DeliveryMode::Stream)
        .await
        .unwrap();
      control.request_checkpoint().await.unwrap();
      assert_eq!(
        next_client_message(&mut daemon).await,
        ClientMessage::RequestCheckpoint { history_rows: None }
      );
    }
    write_sized_server_frame(&mut daemon, &screen_delta(), PROTOCOL_VERSION)
      .await
      .unwrap();
    let error = runner.await.unwrap().unwrap_err();
    assert!(
      matches!(error, ClientError::UnexpectedResponse { .. })
        || (version == CONTRACT_V1_4_26 && matches!(error, ClientError::Codec(_)))
    );
    assert_eq!(events.recv().await, None);
    assert_eq!(state.received_sequence(), 0);
    assert_eq!(state.resume_sequence(), Some(0));
    assert_eq!(state.statistics().pending_events, 0);
  }
}

#[tokio::test]
async fn the_replacement_length_is_never_an_acknowledgement_boundary() {
  let (client, mut daemon) = tokio::io::duplex(4096);
  let attached = attached_session(0, None, ShellState::default());
  let (controller, control, mut events) =
    AttachmentController::new(client, &attached, controller_options()).unwrap();
  let state = controller.state();
  let runner = tokio::spawn(controller.run());
  request_mode(&control, &mut daemon, DeliveryMode::State).await;
  write_sized_server_frame(&mut daemon, &screen_delta(), PROTOCOL_VERSION)
    .await
    .unwrap();
  assert!(matches!(
    next_attachment_event(&mut events).await,
    AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Repaint,
      ..
    }
  ));
  assert!(matches!(
    control.acknowledge_output(REDRAW.len() as u64).await,
    Err(AttachmentAcknowledgementError::Rejected { .. })
  ));
  assert!(matches!(
    runner.await.unwrap(),
    Err(ClientError::UnexpectedPresentationAcknowledgement { .. })
  ));
  assert_eq!(state.resume_sequence(), Some(0));
}

#[tokio::test]
async fn a_delta_cannot_make_an_incompatible_renderer_resumable() {
  let (client, mut daemon) = tokio::io::duplex(4096);
  let attached = attached_session(0, None, ShellState::default());
  let options = AttachmentControllerOptions {
    renderer_starts_compatible: false,
    ..controller_options()
  };
  let (controller, control, mut events) =
    AttachmentController::new(client, &attached, options).unwrap();
  let state = controller.state();
  let runner = tokio::spawn(controller.run());
  request_mode(&control, &mut daemon, DeliveryMode::State).await;
  write_sized_server_frame(&mut daemon, &screen_delta(), PROTOCOL_VERSION)
    .await
    .unwrap();
  assert!(matches!(
    next_attachment_event(&mut events).await,
    AttachmentEvent::Advance {
      kind: crate::AdvanceKind::Repaint,
      sequence_end: 64,
      ..
    }
  ));
  control.acknowledge_output(64).await.unwrap();
  assert_eq!(
    next_client_message(&mut daemon).await,
    ClientMessage::PresentationApplied { sequence: 64 }
  );
  assert_eq!(state.resume_sequence(), None);
  drop(daemon);
  assert_eq!(runner.await.unwrap().unwrap().next_sequence, None);
}

#[test]
fn deltas_require_contiguous_bounded_replacements_and_raw_output_stays_exact() {
  let (client, _daemon) = tokio::io::duplex(4096);
  let attached = attached_session(0, None, ShellState::default());
  let (controller, _control, _events) =
    AttachmentController::new(client, &attached, controller_options()).unwrap();
  for (start, end, data) in [
    (1, 65, REDRAW),
    (0, 0, REDRAW),
    (0, REDRAW.len() as u64, REDRAW),
    (0, 65_537, REDRAW),
    (0, 64, &[][..]),
    (0, 64, &b"\r\x1b[2Kprogress\n"[..]),
    (0, 64, &b"\x1b[65535;1Htext"[..]),
    (0, 64, &b"\x1b[1;65534Hx"[..]),
  ] {
    assert!(matches!(
      controller.accept_screen_delta(start, end, data),
      Err(ClientError::InvalidScreenDelta { .. })
    ));
    assert_eq!(controller.state.received_sequence(), 0);
  }
  assert!(matches!(
    controller.accept_output(0, 64, REDRAW),
    Err(ClientError::InvalidOutputSequence { .. })
  ));
  controller.accept_screen_delta(0, 64, REDRAW).unwrap();
  assert!(matches!(
    controller.accept_screen_delta(0, 64, REDRAW),
    Err(ClientError::InvalidScreenDelta { .. })
  ));
  assert_eq!(controller.state.received_sequence(), 64);
}
