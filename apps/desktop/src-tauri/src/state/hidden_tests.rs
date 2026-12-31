//! Exercise both acknowledgement paths across the real controller and IPC bridge.

use super::tests::buffered_test_attachment;
use super::*;
use crate::dto::ActivityRegion;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use ctmux_client::{AttachmentController, AttachmentControllerOptions};
use ctmux_proto::{
  ClientMessage, DeliveryMode, PROTOCOL_VERSION, ServerMessage, TerminalCheckpoint,
  TerminalHistoryManifest, TerminalHistorySnapshot, read_frame, write_server_frame,
};
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, DuplexStream};

const DEADLINE: Duration = Duration::from_secs(2);

struct Pane {
  state: AppState,
  peer: DuplexStream,
  actor: Arc<AttachmentActor>,
  renderer: tokio::sync::mpsc::UnboundedReceiver<Value>,
  bridge: tokio::task::JoinHandle<()>,
}

impl Pane {
  async fn hidden() -> Self {
    let (client, peer, mut attached) = buffered_test_attachment().await;
    attached.checkpoint = Some(TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 0,
      terminal_size: attached.session.terminal_size.clone(),
      payload: b"ready\r\n".to_vec(),
      input_prefix: Vec::new(),
    });
    attached.history = Some(TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
      sequence: 0,
      generation: 0,
      revision: 0,
      retained_bytes: 0,
      truncated: false,
      lines: Vec::new(),
    });
    let (controller, control, events) =
      AttachmentController::new(client, &attached, AttachmentControllerOptions::default()).unwrap();
    let actor = Arc::new(AttachmentActor::new(
      "owner".into(),
      "main".into(),
      ConnectionTargetDto::Local,
      control,
    ));
    let (sender, renderer) = tokio::sync::mpsc::unbounded_channel();
    let channel = Channel::new(move |body| {
      let event = body.deserialize::<Value>().unwrap();
      if event["event_type"] != "attachment_statistics" && event["event_type"] != "session_observed"
      {
        sender.send(event).unwrap();
      }
      Ok(())
    });
    let state = AppState::default();
    state.reserve_window("main", "owner").unwrap();
    state
      .activate("main", "owner", Arc::clone(&actor), None)
      .unwrap();
    let bridge = tokio::spawn(forward_attachment_events(
      state.clone(),
      Arc::clone(&actor),
      events,
      channel,
      controller.run(),
    ));
    let mut pane = Self {
      state,
      peer,
      actor,
      renderer,
      bridge,
    };
    let checkpoint = pane.event("replace").await;
    pane.acknowledge(&checkpoint).await;
    pane.applied(0).await;
    pane
      .actor
      .set_delivery_mode(DeliveryMode::State, Some(ActivityRegion::Header))
      .await
      .unwrap();
    pane
      .command(ClientMessage::SetDeliveryMode {
        mode: DeliveryMode::State,
      })
      .await;
    pane
  }

  async fn command(&mut self, expected: ClientMessage) {
    let command = timeout(DEADLINE, read_frame::<_, ClientMessage>(&mut self.peer))
      .await
      .unwrap()
      .unwrap();
    assert_eq!(command, Some(expected));
  }

  async fn applied(&mut self, sequence: u64) {
    self
      .command(ClientMessage::PresentationApplied { sequence })
      .await;
    assert_eq!(self.actor.control.state().resume_sequence(), Some(sequence));
  }

  async fn event(&mut self, kind: &str) -> Value {
    let event = timeout(DEADLINE, self.renderer.recv())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(event["event_type"], kind, "{event}");
    event
  }

  async fn acknowledge(&self, event: &Value) {
    timeout(
      DEADLINE,
      self.actor.acknowledge(event["event_id"].as_str().unwrap()),
    )
    .await
    .unwrap()
    .unwrap();
  }

  async fn output(&mut self, start: u64, data: &[u8]) -> u64 {
    let end = start + data.len() as u64;
    write_server_frame(
      &mut self.peer,
      &ServerMessage::Output {
        sequence_start: start,
        sequence_end: end,
        data: data.to_vec(),
      },
      PROTOCOL_VERSION,
    )
    .await
    .unwrap();
    end
  }

  async fn finish(mut self, sequence: u64) {
    let exit = self.event("attachment_exited").await;
    assert_eq!(exit["reason"], "connection_closed");
    assert_eq!(exit["received_sequence"], sequence.to_string());
    assert_eq!(exit["next_sequence"], sequence.to_string());
    timeout(DEADLINE, self.bridge).await.unwrap().unwrap();
    assert!(!self.actor.has_pending_presentation().await);
  }
}

#[tokio::test]
async fn verified_history_waits_for_hidden_replay_without_releasing_credit_twice() {
  verify_replay(false).await;
}

#[tokio::test]
async fn find_keeps_verified_rows_local_across_the_controller_and_renderer_bridge() {
  verify_replay(true).await;
}

fn history_checkpoint(
  snapshot_id: &str,
  hash: &str,
  bytes: usize,
  total: u64,
  deferred: u64,
) -> ServerMessage {
  ServerMessage::Checkpoint {
    checkpoint: TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence: 0,
      terminal_size: ctmux_proto::TerminalSize::default(),
      payload: b"live\r\n".to_vec(),
      input_prefix: Vec::new(),
    },
    history: Box::new(TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
      sequence: 0,
      generation: 1,
      revision: 1,
      retained_bytes: 6 * total,
      truncated: false,
      lines: Vec::new(),
    }),
    history_manifest: Some(Box::new(TerminalHistoryManifest {
      snapshot_id: snapshot_id.to_owned(),
      sequence: 0,
      generation: 1,
      revision: 1,
      total_rows: total,
      deferred_rows: deferred,
      total_bytes: bytes as u64,
      total_lines: total,
      first_line: total,
      truncated: false,
      content_hash: hash.to_owned(),
      scrollback_limit: total + deferred,
      delta: None,
    })),
    history_gap: false,
  }
}

async fn verify_replay(find: bool) {
  use sha2::{Digest, Sha256};
  let mut pane = Pane::hidden().await;
  let (total, deferred) = if find { (257, 0) } else { (1, 99) };
  if find {
    pane.actor.history_find.request(total, Some(7));
    pane
      .actor
      .control
      .request_history_rows(total)
      .await
      .unwrap();
    pane
      .command(ClientMessage::RequestCheckpoint {
        history_rows: Some(total),
      })
      .await;
  }
  let rows = b"{\"text\":\"older\",\"wrapped\":false}\n".repeat(usize::try_from(total).unwrap());
  let hash = hex::encode(Sha256::digest(&rows));
  let snapshot_id = "page".to_owned();
  write_server_frame(
    &mut pane.peer,
    &history_checkpoint(&snapshot_id, &hash, rows.len(), total, deferred),
    PROTOCOL_VERSION,
  )
  .await
  .unwrap();
  let replacement = pane.event("replace").await;
  assert_eq!(
    replacement["history_manifest"]["deferred_rows"],
    deferred.to_string()
  );
  pane.acknowledge(&replacement).await;
  pane.applied(0).await;
  pane
    .command(ClientMessage::HistoryRequest {
      snapshot_id: snapshot_id.clone(),
      offset: 0,
      max_bytes: ctmux_proto::history_page_bytes(PROTOCOL_VERSION) as u64,
    })
    .await;
  let end = pane.output(0, b"new").await;
  pane.applied(end).await;
  pane.event("hidden_activity").await;
  write_server_frame(
    &mut pane.peer,
    &ServerMessage::HistoryPage {
      snapshot_id: snapshot_id.clone(),
      offset: 0,
      data: rows,
      next_offset: None,
    },
    PROTOCOL_VERSION,
  )
  .await
  .unwrap();
  pane
    .command(ClientMessage::HistoryReceived {
      snapshot_id,
      content_hash: hash,
    })
    .await;
  let replay = pane.event("renderer_catch_up").await;
  assert_eq!(replay["sequence_end"], end.to_string());
  assert!(pane.renderer.is_empty());
  pane.acknowledge(&replay).await;
  let ready = pane.event("history_ready").await;
  assert_eq!(ready["snapshot_id"], "page");
  if find {
    assert_eq!(ready["rows"].as_array().unwrap().len(), 256);
    assert_eq!(ready["find_prefix"], serde_json::json!({"id":7, "rows":1}));
    check_find_queries(&pane.state).await;
  } else {
    assert!(ready.get("find_prefix").is_none());
  }
  assert_eq!(ready["rows"][0]["text"], "older");
  assert!(ready.get("checkpoint").is_none());
  assert!(ready.get("event_id").is_none());
  assert!(!pane.actor.has_pending_presentation().await);
  let last = pane.output(end, b"!").await;
  pane.applied(last).await;
  pane.event("hidden_activity").await;
  pane.peer.shutdown().await.unwrap();
  let replay = pane.event("renderer_catch_up").await;
  pane.acknowledge(&replay).await;
  pane.finish(last).await;
}

async fn check_find_queries(state: &AppState) {
  use crate::commands::history_find::dispatch;
  use serde_json::{json, to_value};
  let request = |action| {
    serde_json::from_value(json!({
      "attachment_id":"owner", "find_id":7, "action":action,
    }))
    .unwrap()
  };
  let page = || request(json!({"kind":"page","snapshot_id":"page","first":0,"count":1}));
  assert!(dispatch(state, "other", page()).await.is_err());
  let hit = request(json!({
    "kind":"search","snapshot_id":"page","term":"OLDER","case_sensitive":false,"whole_word":true,
  }));
  let hits = dispatch(state, "main", hit).await.unwrap();
  assert_eq!(to_value(hits).unwrap(), json!({"ranges":[-80,-75]}));
  let rows = dispatch(state, "main", page()).await.unwrap();
  assert_eq!(to_value(rows).unwrap()["rows"][0]["text"], "older");
  dispatch(state, "main", request(json!({"kind":"release"})))
    .await
    .unwrap();
  assert!(dispatch(state, "main", page()).await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn quiet_pane_resamples_locally_and_reveals_the_whole_acknowledged_range_once() {
  let mut pane = Pane::hidden().await;
  let delta = b"\x1b[12;1H\x1b[32mCPU 42%\x1b[0m";
  write_server_frame(
    &mut pane.peer,
    &ServerMessage::ScreenDelta {
      sequence_start: 0,
      sequence_end: 512,
      data: delta.to_vec(),
    },
    PROTOCOL_VERSION,
  )
  .await
  .unwrap();
  // No renderer acknowledgement is needed for native presentation.
  pane.applied(512).await;
  let header = pane.event("hidden_activity").await;
  assert_eq!(header["region"], "header");
  assert_eq!(header["sequence_end"], "512");
  assert_eq!(header["lines"][0], "ready");
  assert_eq!(header["lines"][11], "CPU 42%");
  assert!(header.get("event_id").is_none());
  assert!(!pane.actor.has_pending_presentation().await);

  let end = pane.output(512, b"!").await;
  pane.applied(end).await;
  pane
    .actor
    .set_delivery_mode(DeliveryMode::State, Some(ActivityRegion::Cursor))
    .await
    .unwrap();
  let cursor = pane.event("hidden_activity").await;
  assert_eq!(cursor["region"], "cursor");
  assert_eq!(cursor["sequence_end"], end.to_string());
  assert_eq!(cursor["lines"][5], "CPU 42%!");

  // Changing regions while hidden must not send a second State command.
  pane
    .actor
    .set_delivery_mode(DeliveryMode::Stream, None)
    .await
    .unwrap();
  pane
    .command(ClientMessage::SetDeliveryMode {
      mode: DeliveryMode::Stream,
    })
    .await;
  let replay = pane.event("renderer_catch_up").await;
  assert_eq!(replay["sequence_start"], "0");
  assert_eq!(replay["sequence_end"], end.to_string());
  assert_eq!(
    replay["data_base64"],
    BASE64_STANDARD.encode([delta.as_slice(), b"!"].concat())
  );
  pane.acknowledge(&replay).await;

  // A second controller acknowledgement for the replay would fail the
  // transport or precede the next real presentation on the wire.
  let live_end = pane.output(end, b" live").await;
  let live = pane.event("advance").await;
  assert_eq!(live["sequence_start"], end.to_string());
  assert_eq!(pane.actor.control.state().resume_sequence(), Some(end));
  pane.acknowledge(&live).await;
  pane.applied(live_end).await;
  pane.peer.shutdown().await.unwrap();
  pane.finish(live_end).await;
}

#[tokio::test(start_paused = true)]
async fn quiet_pane_publishes_the_trailing_sample_without_another_write() {
  let mut pane = Pane::hidden().await;
  let first = pane.output(0, b"CPU 10%").await;
  pane.applied(first).await;
  assert_eq!(pane.event("hidden_activity").await["lines"][1], "CPU 10%");
  let end = pane.output(first, b"\rCPU 42%").await;
  pane.applied(end).await;
  assert!(pane.renderer.is_empty());
  tokio::time::advance(Duration::from_secs(1)).await;
  let sample = pane.event("hidden_activity").await;
  assert_eq!(sample["lines"][0], 0);
  assert_eq!(sample["lines"][1], "CPU 42%");
  assert_eq!(sample["sequence_end"], end.to_string());
  pane.peer.shutdown().await.unwrap();
  let replay = pane.event("renderer_catch_up").await;
  pane.acknowledge(&replay).await;
  pane.finish(end).await;
}

#[tokio::test(start_paused = true)]
async fn a_full_replay_flushes_once_and_the_next_hidden_write_starts_a_new_batch() {
  let mut pane = Pane::hidden().await;
  let data = b"123456\r\n".repeat(8192);
  let end = pane.output(0, &data).await;
  pane.applied(end).await;
  pane.event("hidden_activity").await;
  let batch = pane.event("renderer_catch_up").await;
  assert_eq!(batch["data_base64"], BASE64_STANDARD.encode(&data));
  assert_eq!(batch["sequence_end"], end.to_string());
  pane.acknowledge(&batch).await;

  let tail = pane.output(end, b"more").await;
  pane.applied(tail).await;
  pane.event("hidden_activity").await;
  pane.peer.shutdown().await.unwrap();
  let batch = pane.event("renderer_catch_up").await;
  assert_eq!(batch["data_base64"], BASE64_STANDARD.encode(b"more"));
  assert_eq!(batch["sequence_start"], end.to_string());
  pane.acknowledge(&batch).await;
  pane.finish(tail).await;
}

#[tokio::test(start_paused = true)]
async fn osc_waits_for_the_renderer_to_apply_earlier_hidden_bytes() {
  let mut pane = Pane::hidden().await;
  let end = pane.output(0, b"building\r\n").await;
  pane.applied(end).await;
  pane.event("hidden_activity").await;
  let osc = b"\x1b]0;finished\x07";
  let osc_end = pane.output(end, osc).await;
  let replay = pane.event("renderer_catch_up").await;
  assert_eq!(
    replay["data_base64"],
    BASE64_STANDARD.encode(b"building\r\n")
  );
  assert!(
    timeout(Duration::from_millis(10), pane.renderer.recv())
      .await
      .is_err()
  );
  pane.acknowledge(&replay).await;
  let title = pane.event("advance").await;
  assert_eq!(title["data_base64"], BASE64_STANDARD.encode(osc));
  assert_eq!(pane.actor.control.state().resume_sequence(), Some(end));
  pane.acknowledge(&title).await;
  pane.applied(osc_end).await;
  pane.peer.shutdown().await.unwrap();
  pane.finish(osc_end).await;
}

#[tokio::test(start_paused = true)]
async fn explicit_detach_needs_no_replay_ack_from_a_closed_tab() {
  let mut pane = Pane::hidden().await;
  let end = pane.output(0, b"hidden").await;
  pane.applied(end).await;
  pane.event("hidden_activity").await;
  let state = pane.state.clone();
  let detach = tokio::spawn(async move { state.detach_attachment("main", "owner").await });
  pane.command(ClientMessage::Detach).await;
  write_server_frame(&mut pane.peer, &ServerMessage::Detached, PROTOCOL_VERSION)
    .await
    .unwrap();
  timeout(DEADLINE, detach).await.unwrap().unwrap().unwrap();
  pane.bridge.await.unwrap();
  assert!(pane.renderer.is_empty());
  assert!(pane.state.registry.lock().unwrap().by_window.is_empty());
}

#[tokio::test(start_paused = true)]
async fn disconnect_replays_a_quiet_pane_before_publishing_its_resume_cursor() {
  let mut pane = Pane::hidden().await;
  let end = pane.output(0, b"final").await;
  pane.applied(end).await;
  pane.event("hidden_activity").await;
  pane.peer.shutdown().await.unwrap();
  let replay = pane.event("renderer_catch_up").await;
  assert_eq!(replay["data_base64"], BASE64_STANDARD.encode(b"final"));
  assert!(
    timeout(Duration::from_millis(10), pane.renderer.recv())
      .await
      .is_err()
  );
  pane.acknowledge(&replay).await;
  pane.finish(end).await;
}
