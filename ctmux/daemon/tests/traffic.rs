#![cfg(unix)]

mod support;

use ctmux_ipc::{FrameCount, FrameStatistics, request_frame_statistics};
use ctmux_proto::{
  ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, ErrorCode, FrameReader,
  HistoryCompression, MAX_FRAME_SIZE, PROTOCOL_VERSION, PaneInput, ServerMessage,
  TerminalHistoryManifest, TerminalSize, protocol_offer, write_frame,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use support::TestDirectory;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::time::{Instant, sleep, timeout};

const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const TERMINAL_TEXT: &str = "mock-private-traffic-canary";
const NEXT_PROMPT: &str = "mock-changed-traffic-canary";
const REQUEST_COMPLETE: &[u8] = b"mock-response-done\r\n";
const MOCK_COMMAND: &str = r#"
while IFS= read -r prompt; do
  for step in 1 2 3 4 5 6 7 8 9 10; do
    printf 'mock response %s: %s\n' "$step" "$prompt"
  done
  printf 'mock-response-done\n'
done
"#;
const INCREMENTAL_COMMAND: &str = r#"
while IFS= read -r prompt; do
  if [ "$prompt" = exit ]; then exit 0; fi
  count=12
  if [ "$prompt" = seed ]; then count=1800; fi
  index=0
  while [ "$index" -lt "$count" ]; do
    printf '\033[32m%04d %s mock command output with stable styled scrollback\033[0m\n' "$index" "$prompt"
    index=$((index + 1))
  done
  printf 'mock-response-done\n'
done
"#;
type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Counts = BTreeMap<String, FrameCount>;

struct Daemon {
  child: Child,
  _directory: TestDirectory,
  socket: PathBuf,
}

impl Daemon {
  async fn start() -> TestResult<Self> {
    let directory = TestDirectory::new();
    let socket = directory.path.join("s");
    let child = Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
      .args(["--startup-idle-seconds", "30", "--socket"])
      .arg(&socket)
      .env("CTL_DATA_DIR", &directory.path)
      .env("CTL_LOG_LEVEL", "error")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .spawn()?;
    let mut daemon = Self {
      child,
      _directory: directory,
      socket,
    };
    let deadline = Instant::now() + TEST_TIMEOUT;
    while UnixStream::connect(&daemon.socket).await.is_err() {
      if let Some(status) = daemon.child.try_wait()? {
        return Err(format!("ctmuxd exited before becoming ready: {status}").into());
      }
      if Instant::now() >= deadline {
        return Err("ctmuxd did not become ready".into());
      }
      sleep(Duration::from_millis(10)).await;
    }
    Ok(daemon)
  }
}

impl Drop for Daemon {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

#[derive(Default)]
struct Wire {
  history_compression: HistoryCompression,
  received: Counts,
  sent: Counts,
}

impl Wire {
  async fn connect(&mut self, socket: &Path) -> TestResult<UnixStream> {
    let mut stream = UnixStream::connect(socket).await?;
    self
      .send(
        &mut stream,
        ClientMessage::Handshake {
          client_name: "traffic-test".into(),
          client_version: "test".into(),
          protocol: protocol_offer(),
        },
      )
      .await?;
    assert!(matches!(
      self.receive(&mut stream).await?,
      ServerMessage::HandshakeAccepted {
        protocol_version: PROTOCOL_VERSION,
        ..
      }
    ));
    Ok(stream)
  }

  async fn send(&mut self, stream: &mut UnixStream, frame: ClientMessage) -> TestResult {
    if matches!(frame, ClientMessage::HistoryZstdRequest { .. }) {
      self.history_compression = HistoryCompression::Zstd;
    }
    let bytes = serde_json::to_vec(&frame)?.len() + 4;
    write_frame(stream, &frame).await?;
    count(&mut self.received, frame.frame_type().name(), bytes);
    Ok(())
  }

  async fn acknowledge(&mut self, stream: &mut UnixStream, sequence: u64) -> TestResult {
    self
      .send(stream, ClientMessage::PresentationApplied { sequence })
      .await
  }

  async fn detach(&mut self, stream: &mut UnixStream) -> TestResult {
    self.send(stream, ClientMessage::Detach).await?;
    while !matches!(self.receive(stream).await?, ServerMessage::Detached) {}
    let mut tail = [0; 1];
    assert_eq!(timeout(TEST_TIMEOUT, stream.read(&mut tail)).await??, 0);
    Ok(())
  }

  async fn checkpoint(&mut self, stream: &mut UnixStream) -> TestResult<TerminalHistoryManifest> {
    self.checkpoint_depth(stream, None).await
  }

  async fn checkpoint_depth(
    &mut self,
    stream: &mut UnixStream,
    history_rows: Option<u64>,
  ) -> TestResult<TerminalHistoryManifest> {
    self
      .send(stream, ClientMessage::RequestCheckpoint { history_rows })
      .await?;
    loop {
      if let ServerMessage::Checkpoint {
        checkpoint,
        history: recent,
        history_manifest: Some(history),
        ..
      } = self.receive(stream).await?
      {
        if history.delta.is_some() {
          assert_eq!(recent.lines, Vec::<String>::new());
          assert_eq!(history.first_line, history.total_lines);
        }
        self.acknowledge(stream, checkpoint.sequence).await?;
        return Ok(*history);
      }
    }
  }

  async fn receive(&mut self, stream: &mut UnixStream) -> TestResult<ServerMessage> {
    let (frame, bytes) = timeout(TEST_TIMEOUT, async {
      let mut prefix = [0; 4];
      stream.read_exact(&mut prefix).await?;
      let length = u32::from_be_bytes(prefix) as usize;
      assert!((1..=MAX_FRAME_SIZE).contains(&length));
      let mut data = prefix.to_vec();
      data.resize(length + 4, 0);
      stream.read_exact(&mut data[4..]).await?;
      let frame = FrameReader::new(data.as_slice())
        .read_server_frame_with_compression(PROTOCOL_VERSION, self.history_compression)
        .await?
        .ok_or("server returned no message")?;
      Ok::<_, Box<dyn Error + Send + Sync>>((frame, data.len()))
    })
    .await??;
    if matches!(frame, ServerMessage::HistoryPage { .. }) {
      self.history_compression = HistoryCompression::None;
    }
    count(&mut self.sent, frame.frame_type().name(), bytes);
    Ok(frame)
  }
}

fn count(totals: &mut Counts, name: &str, bytes: usize) {
  let total = totals.entry(name.to_owned()).or_default();
  total.frames += 1;
  total.bytes += bytes as u64;
}

async fn download_checkpoint_history(
  wire: &mut Wire,
  attachment: &mut UnixStream,
  prompt: &str,
) -> TestResult<TerminalHistoryManifest> {
  let history = wire.checkpoint(attachment).await?;
  wire
    .send(
      attachment,
      ClientMessage::HistoryRequest {
        snapshot_id: history.snapshot_id.clone(),
        offset: 0,
        max_bytes: ctmux_proto::history_page_bytes(PROTOCOL_VERSION) as u64,
      },
    )
    .await?;
  loop {
    if let ServerMessage::HistoryPage {
      data,
      snapshot_id,
      offset: 0,
      next_offset: None,
    } = wire.receive(attachment).await?
    {
      assert_eq!(snapshot_id, history.snapshot_id);
      assert_eq!(data.len() as u64, history.total_bytes);
      assert!(std::str::from_utf8(&data)?.contains(prompt));
      return Ok(history);
    }
  }
}

async fn run_mock_prompt(wire: &mut Wire, stream: &mut UnixStream, prompt: &str) -> TestResult {
  wire
    .send(
      stream,
      ClientMessage::Input {
        data: format!("{prompt}\n").into_bytes(),
      },
    )
    .await?;
  read_mock_response(wire, stream).await?;
  Ok(())
}

async fn read_mock_response(wire: &mut Wire, stream: &mut UnixStream) -> TestResult<Vec<u8>> {
  let mut rendered = Vec::new();
  while !rendered.ends_with(REQUEST_COMPLETE) {
    if let ServerMessage::Output {
      data, sequence_end, ..
    } = wire.receive(stream).await?
    {
      rendered.extend_from_slice(&data);
      wire.acknowledge(stream, sequence_end).await?;
    }
  }
  Ok(rendered)
}

fn assert_cli_statistics(
  socket: &Path,
  stats: FrameStatistics,
  private_values: &[&str],
) -> TestResult {
  let reported = Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
    .args(["--frame-statistics", "--socket"])
    .arg(socket)
    .output()?;
  assert!(reported.status.success(), "{:?}", reported.stderr);
  let output = std::str::from_utf8(&reported.stdout)?;
  for &value in private_values {
    assert!(!output.contains(value));
  }
  let cli_report: FrameStatistics = serde_json::from_str(output)?;
  assert!(cli_report.uptime_ms >= stats.uptime_ms);
  assert_eq!(
    cli_report,
    FrameStatistics {
      uptime_ms: cli_report.uptime_ms,
      ..stats
    }
  );
  Ok(())
}

async fn attach_mock(
  daemon: &Daemon,
  wire: &mut Wire,
  command: &str,
) -> TestResult<(String, UnixStream, TerminalHistoryManifest)> {
  let mut create = wire.connect(&daemon.socket).await?;
  let terminal_size = TerminalSize {
    rows: 4,
    ..TerminalSize::default()
  };
  wire
    .send(
      &mut create,
      ClientMessage::CreateSession {
        name: Some(TERMINAL_TEXT.into()),
        command: Some(CommandSpec {
          program: "/bin/sh".into(),
          arguments: vec!["-c".into(), command.into()],
        }),
        working_directory: None,
        terminal_size: terminal_size.clone(),
      },
    )
    .await?;
  let ServerMessage::SessionCreated { session } = wire.receive(&mut create).await? else {
    return Err("mock session was not created".into());
  };
  drop(create);

  let mut attachment = wire.connect(&daemon.socket).await?;
  wire
    .send(
      &mut attachment,
      ClientMessage::AttachSession {
        session: session.session_id.clone(),
        resume_from: None,
        terminal_size,
        request_input_lease: true,
        request_layout_lease: false,
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await?;
  let ServerMessage::Attached {
    checkpoint: Some(initial),
    history_manifest: Some(initial_history),
    ..
  } = wire.receive(&mut attachment).await?
  else {
    return Err("mock session did not attach with a checkpoint".into());
  };
  wire.acknowledge(&mut attachment, initial.sequence).await?;
  Ok((session.session_id, attachment, *initial_history))
}

async fn kill_mock(daemon: &Daemon, wire: &mut Wire, session_id: String) -> TestResult {
  let mut cleanup = wire.connect(&daemon.socket).await?;
  wire
    .send(
      &mut cleanup,
      ClientMessage::KillSession {
        session: session_id,
      },
    )
    .await?;
  assert!(matches!(
    wire.receive(&mut cleanup).await?,
    ServerMessage::Success
  ));
  Ok(())
}

#[tokio::test]
async fn capture_is_one_bounded_reply_and_does_not_disturb_the_input_owner() -> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut owner, _) = attach_mock(&daemon, &mut wire, MOCK_COMMAND).await?;
  run_mock_prompt(&mut wire, &mut owner, TERMINAL_TEXT).await?;

  let mut reader = wire.connect(&daemon.socket).await?;
  wire
    .send(
      &mut reader,
      ClientMessage::CapturePane {
        session: session_id.clone(),
        lines: Some(2),
        join_wrapped: false,
      },
    )
    .await?;
  let ServerMessage::PaneCaptured { capture } = wire.receive(&mut reader).await? else {
    return Err("expected a capture".into());
  };
  assert_eq!(
    capture.text,
    format!("mock response 10: {TERMINAL_TEXT}\nmock-response-done")
  );
  assert_eq!(capture.row_count, 2);
  assert!(capture.truncated);
  assert_eq!(timeout(TEST_TIMEOUT, reader.read(&mut [0])).await??, 0);

  run_mock_prompt(&mut wire, &mut owner, NEXT_PROMPT).await?;
  wire.detach(&mut owner).await?;
  let stats = request_frame_statistics(&daemon.socket).await?;
  assert_eq!(stats.received, wire.received);
  assert_eq!(stats.sent, wire.sent);
  assert_eq!(stats.received["capture_pane"].frames, 1);
  assert_eq!(stats.sent["pane_captured"].frames, 1);
  assert!(stats.sent["pane_captured"].bytes < 1024);
  assert_eq!(stats.sent["attached"].frames, 1);
  assert!(!stats.sent.contains_key("history_page"));
  assert!(!stats.sent.contains_key("checkpoint"));
  assert_cli_statistics(
    &daemon.socket,
    stats,
    &[TERMINAL_TEXT, &session_id, &capture.terminal_id],
  )?;
  kill_mock(&daemon, &mut wire, session_id).await
}

#[tokio::test]
async fn one_shot_input_respects_the_optional_guard_and_preserves_the_owner() -> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut owner, _) = attach_mock(&daemon, &mut wire, MOCK_COMMAND).await?;
  let mut list = wire.connect(&daemon.socket).await?;
  wire.send(&mut list, ClientMessage::ListSessions).await?;
  let ServerMessage::SessionList { sessions } = wire.receive(&mut list).await? else {
    return Err("expected one session".into());
  };
  let id = &sessions[0].terminal_id;
  let request = |if_idle| ClientMessage::SendPane {
    terminal_id: id.clone(),
    data: PaneInput(format!("{TERMINAL_TEXT}\r")),
    if_idle,
  };

  let mut guarded = wire.connect(&daemon.socket).await?;
  wire.send(&mut guarded, request(true)).await?;
  assert!(matches!(
    wire.receive(&mut guarded).await?,
    ServerMessage::Error {
      code: ErrorCode::InputLeaseHeld,
      ..
    }
  ));

  let mut sender = wire.connect(&daemon.socket).await?;
  wire.send(&mut sender, request(false)).await?;
  let ServerMessage::PaneSent { receipt } = wire.receive(&mut sender).await? else {
    return Err("expected a write receipt".into());
  };
  assert_eq!(&receipt.terminal_id, id);
  assert_eq!(receipt.bytes_written, TERMINAL_TEXT.len() + 1);
  assert_eq!(timeout(TEST_TIMEOUT, sender.read(&mut [0])).await??, 0);
  let response = read_mock_response(&mut wire, &mut owner).await?;
  assert!(std::str::from_utf8(&response)?.contains(&format!("mock response 10: {TERMINAL_TEXT}")));
  run_mock_prompt(&mut wire, &mut owner, NEXT_PROMPT).await?;
  wire.detach(&mut owner).await?;

  let stats = request_frame_statistics(&daemon.socket).await?;
  assert_eq!(stats.received, wire.received);
  assert_eq!(stats.sent, wire.sent);
  assert_eq!(stats.received["send_pane"].frames, 2);
  assert_eq!(stats.sent["pane_sent"].frames, 1);
  assert!(stats.sent["pane_sent"].bytes < 256);
  assert_eq!(stats.sent["attached"].frames, 1);
  assert!(!stats.sent.contains_key("history_page"));
  assert!(!stats.sent.contains_key("checkpoint"));
  assert_cli_statistics(&daemon.socket, stats, &[TERMINAL_TEXT, &session_id, id])?;
  kill_mock(&daemon, &mut wire, session_id).await
}

#[tokio::test]
async fn capture_and_send_require_negotiation_and_valid_sizes_before_lookup() -> TestResult {
  use ctmux_proto::{CONTRACT_V1_5_32, CONTRACT_V1_5_33, MAX_CAPTURE_LINES, MAX_PANE_INPUT_BYTES};
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let capture = |lines| ClientMessage::CapturePane {
    session: "missing".into(),
    lines,
    join_wrapped: false,
  };
  let send = |text| ClientMessage::SendPane {
    terminal_id: "missing".into(),
    data: PaneInput(text),
    if_idle: false,
  };
  for (version, request) in [
    (CONTRACT_V1_5_32, capture(None)),
    (PROTOCOL_VERSION, capture(Some(0))),
    (PROTOCOL_VERSION, capture(Some(MAX_CAPTURE_LINES + 1))),
    (CONTRACT_V1_5_33, send("a".into())),
    (PROTOCOL_VERSION, send(String::new())),
    (PROTOCOL_VERSION, send("b".repeat(MAX_PANE_INPUT_BYTES + 1))),
  ] {
    let mut stream = UnixStream::connect(&daemon.socket).await?;
    wire
      .send(
        &mut stream,
        ClientMessage::Handshake {
          client_name: "pane-test".into(),
          client_version: "test".into(),
          protocol: ctl_core::protocol::ProtocolOffer::new(version.build, version, &[version]),
        },
      )
      .await?;
    assert!(matches!(wire.receive(&mut stream).await?,
      ServerMessage::HandshakeAccepted {protocol_version, ..} if protocol_version == version));
    wire.send(&mut stream, request).await?;
    assert!(matches!(
      wire.receive(&mut stream).await?,
      ServerMessage::Error {
        code: ErrorCode::InvalidRequest,
        ..
      }
    ));
  }
  Ok(())
}

#[tokio::test]
async fn frame_statistics_count_the_live_output_and_history_of_a_mock_command() -> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut attachment, initial_history) =
    attach_mock(&daemon, &mut wire, MOCK_COMMAND).await?;
  run_mock_prompt(&mut wire, &mut attachment, TERMINAL_TEXT).await?;
  let history = download_checkpoint_history(&mut wire, &mut attachment, TERMINAL_TEXT).await?;
  assert_ne!(history.content_hash, initial_history.content_hash);
  let replacement = download_checkpoint_history(&mut wire, &mut attachment, TERMINAL_TEXT).await?;
  assert_ne!(history.snapshot_id, replacement.snapshot_id);
  assert_eq!(history.content_hash, replacement.content_hash);
  run_mock_prompt(&mut wire, &mut attachment, NEXT_PROMPT).await?;
  let changed = download_checkpoint_history(&mut wire, &mut attachment, NEXT_PROMPT).await?;
  assert_ne!(history.content_hash, changed.content_hash);

  wire.detach(&mut attachment).await?;
  let stats = request_frame_statistics(&daemon.socket).await?;
  assert_eq!(stats.received, wire.received);
  assert_eq!(stats.sent, wire.sent);
  assert_eq!(
    stats.checkpoint_reasons,
    BTreeMap::from([("client_request".into(), 3), ("initial_attach".into(), 1)])
  );
  assert_eq!(stats.repeated_history_pages, 1);
  assert_eq!(stats.repeated_history_payload_bytes, history.total_bytes);

  assert_cli_statistics(
    &daemon.socket,
    stats,
    &[
      TERMINAL_TEXT,
      NEXT_PROMPT,
      &session_id,
      &history.snapshot_id,
      &history.content_hash,
    ],
  )?;

  kill_mock(&daemon, &mut wire, session_id).await
}

// Timing varies with the host. Keep the byte-for-byte fixture in the normal
// suite and run this end-to-end measurement explicitly with --ignored.
#[tokio::test]
#[ignore = "wall-clock PTY delivery comparison"]
async fn measure_background_delivery_with_changing_history() -> TestResult {
  use ctmux_proto::DeliveryMode;
  let stream = measure_delivery(DeliveryMode::Stream).await?;
  let state = measure_delivery(DeliveryMode::State).await?;
  assert_eq!(stream, state);
  Ok(())
}

async fn measure_delivery(mode: ctmux_proto::DeliveryMode) -> TestResult<(u64, String, String)> {
  // Let the client explicitly start the workload after the initial echo,
  // checkpoint and setup bytes have all been acknowledged.
  let command = r#"
    IFS= read -r setup
    stty -echo
    printf 'mock-response-done\n'
    while IFS= read -r prompt; do
      n=0
      while [ "$n" -lt 120 ]; do
        printf '\r\033[2KWorking %03d of 120' "$n"
        n=$((n + 1))
        if [ $((n % 30)) -eq 0 ]; then
          printf '\n\033[32mCompleted group %d\033[0m\n' "$n"
        fi
        sleep 0.016
      done
      printf 'mock-response-done\n'
    done
  "#;
  let daemon = Daemon::start().await?;
  let mut setup = Wire::default();
  let (id, mut stream, _) = attach_mock(&daemon, &mut setup, command).await?;
  run_mock_prompt(&mut setup, &mut stream, "setup").await?;
  let start = setup.checkpoint(&mut stream).await?.sequence;
  let mut wire = Wire::default();
  if mode == ctmux_proto::DeliveryMode::State {
    wire
      .send(&mut stream, ClientMessage::SetDeliveryMode { mode })
      .await?;
  }
  wire
    .send(
      &mut stream,
      ClientMessage::Input {
        data: b"go\n".to_vec(),
      },
    )
    .await?;
  let mut next = start;
  let mut rendered = Vec::new();
  while !rendered.ends_with(REQUEST_COMPLETE) {
    match wire.receive(&mut stream).await? {
      ServerMessage::Output {
        sequence_start,
        sequence_end,
        data,
      }
      | ServerMessage::ScreenDelta {
        sequence_start,
        sequence_end,
        data,
      } => {
        assert_eq!(sequence_start, next);
        next = sequence_end;
        rendered.extend_from_slice(&data);
        wire.acknowledge(&mut stream, next).await?;
      }
      ServerMessage::Checkpoint { .. } | ServerMessage::HistoryPage { .. } => {
        return Err("unexpected history or checkpoint in live delivery".into());
      }
      _ => {}
    }
  }
  let mut vt = avt::Vt::new(80, 4);
  drop(vt.feed_str(std::str::from_utf8(&rendered)?));
  let history = setup.checkpoint(&mut stream).await?;
  assert_eq!(history.sequence, next);
  assert!(history.total_rows > 0);
  let mut total = FrameCount::default();
  for key in ["output", "screen_delta"] {
    if let Some(count) = wire.sent.get(key) {
      total.bytes += count.bytes;
      total.frames += count.frames;
    }
  }
  eprintln!(
    "{mode:?} {} frames, {} live bytes for {} raw bytes",
    total.frames,
    total.bytes,
    next - start
  );
  assert_eq!(
    wire.sent.contains_key("screen_delta"),
    mode == ctmux_proto::DeliveryMode::State
  );
  setup.detach(&mut stream).await?;
  let stats = request_frame_statistics(&daemon.socket).await?;
  assert_eq!(
    stats.sent.get("screen_delta"),
    wire.sent.get("screen_delta")
  );
  assert_eq!(
    stats.received.get("set_delivery_mode"),
    wire.received.get("set_delivery_mode")
  );
  kill_mock(&daemon, &mut setup, id).await?;
  Ok((next - start, vt.dump(), history.content_hash))
}

async fn receive_history_page(
  wire: &mut Wire,
  stream: &mut UnixStream,
  manifest: &TerminalHistoryManifest,
  offset: u64,
) -> TestResult<(Vec<u8>, Option<u64>)> {
  loop {
    match wire.receive(stream).await? {
      ServerMessage::HistoryPage {
        snapshot_id,
        offset: actual,
        data,
        next_offset,
      } => {
        assert_eq!(snapshot_id, manifest.snapshot_id);
        assert_eq!(actual, offset);
        return Ok((data, next_offset));
      }
      ServerMessage::Error { message, .. } => return Err(message.into()),
      ServerMessage::HistorySnapshotExpired { .. } => return Err("expired mock history".into()),
      ServerMessage::HistoryDeltaUnavailable { .. } => return Err("unavailable mock delta".into()),
      _ => {}
    }
  }
}

async fn download_history(
  wire: &mut Wire,
  stream: &mut UnixStream,
  manifest: &TerminalHistoryManifest,
  baseline_hash: Option<&str>,
  zstd: bool,
) -> TestResult<Vec<u8>> {
  let mut bytes = Vec::new();
  let max_bytes = ctmux_proto::history_page_bytes(PROTOCOL_VERSION) as u64;
  loop {
    let snapshot_id = manifest.snapshot_id.clone();
    let offset = bytes.len() as u64;
    let request = if zstd {
      ClientMessage::HistoryZstdRequest {
        snapshot_id,
        baseline_hash: baseline_hash.map(str::to_owned),
        offset,
        max_bytes,
      }
    } else if let Some(baseline_hash) = baseline_hash {
      ClientMessage::HistoryDeltaRequest {
        snapshot_id,
        baseline_hash: baseline_hash.to_owned(),
        offset,
        max_bytes,
      }
    } else {
      ClientMessage::HistoryRequest {
        snapshot_id,
        offset,
        max_bytes,
      }
    };
    wire.send(stream, request).await?;
    let (page, next_offset) = receive_history_page(wire, stream, manifest, offset).await?;
    bytes.extend(page);
    match next_offset {
      Some(next) => assert_eq!(next, bytes.len() as u64),
      None => return Ok(bytes),
    }
  }
}

async fn confirm_history(
  wire: &mut Wire,
  stream: &mut UnixStream,
  manifest: &TerminalHistoryManifest,
  bytes: &[u8],
) -> TestResult {
  assert_eq!(bytes.len() as u64, manifest.total_bytes);
  assert_eq!(hex::encode(Sha256::digest(bytes)), manifest.content_hash);
  wire
    .send(
      stream,
      ClientMessage::HistoryReceived {
        snapshot_id: manifest.snapshot_id.clone(),
        content_hash: manifest.content_hash.clone(),
      },
    )
    .await
}

fn assemble_delta(
  baseline: &[u8],
  literal: &[u8],
  delta: &ctmux_proto::HistoryDeltaManifest,
) -> TestResult<Vec<u8>> {
  let mut assembled = Vec::new();
  let mut consumed = 0;
  for copy in &delta.copies {
    let literal_end = consumed + usize::try_from(copy.target_offset)? - assembled.len();
    assembled.extend_from_slice(&literal[consumed..literal_end]);
    consumed = literal_end;
    let source = usize::try_from(copy.baseline_offset)?;
    assembled.extend_from_slice(&baseline[source..source + usize::try_from(copy.bytes)?]);
  }
  assembled.extend_from_slice(&literal[consumed..]);
  Ok(assembled)
}

async fn assert_stale_request_preserves_current_page(
  wire: &mut Wire,
  stream: &mut UnixStream,
  stale: &TerminalHistoryManifest,
  current: &TerminalHistoryManifest,
) -> TestResult {
  // Buffer both requests in one socket write. The daemon prioritizes ready
  // reads and must reject the old one before using the current page slot.
  let mut requests = Vec::new();
  for manifest in [stale, current] {
    write_frame(
      &mut requests,
      &ClientMessage::HistoryRequest {
        snapshot_id: manifest.snapshot_id.clone(),
        offset: 0,
        max_bytes: 1,
      },
    )
    .await?;
  }
  stream.write_all(&requests).await?;
  loop {
    match wire.receive(stream).await? {
      ServerMessage::HistorySnapshotExpired { snapshot_id } => {
        assert_eq!(snapshot_id, stale.snapshot_id);
        break;
      }
      ServerMessage::Error { message, .. } => return Err(message.into()),
      _ => {}
    }
  }
  let (page, next_offset) = receive_history_page(wire, stream, current, 0).await?;
  assert_eq!(page.len(), 1);
  assert_eq!(next_offset, Some(1));
  Ok(())
}

/// Compare the same snapshot in both encodings. Include the screen, preview
/// and delta metadata in the cost of each refresh, even when the screen is idle.
async fn measure_window(
  wire: &mut Wire,
  stream: &mut UnixStream,
  depth: Option<u64>,
  baseline: Option<&str>,
) -> TestResult<(TerminalHistoryManifest, Vec<u8>, u64, u64)> {
  let sent = |wire: &Wire, name: &str| wire.sent.get(name).map_or(0, |count| count.bytes);
  let before = sent(wire, "checkpoint");
  let manifest = wire.checkpoint_depth(stream, depth).await?;
  let checkpoint = sent(wire, "checkpoint") - before;
  let before = sent(wire, "history_page");
  let local = download_history(wire, stream, &manifest, baseline, false).await?;
  let compact = sent(wire, "history_page") - before;
  let remote = download_history(wire, stream, &manifest, baseline, true).await?;
  let compressed = sent(wire, "history_page") - before - compact;
  assert_eq!(local, remote);
  eprintln!(
    "rows={} deferred={} canonical={} literal={} checkpoint={checkpoint} compact={compact} zstd={compressed}",
    manifest.total_rows,
    manifest.deferred_rows,
    manifest.total_bytes,
    local.len()
  );
  Ok((
    manifest,
    local,
    checkpoint + compact,
    checkpoint + compressed,
  ))
}

#[tokio::test]
async fn bounded_transfers_reduce_local_and_remote_bytes_then_expand_from_the_same_baseline()
-> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut stream, _) = attach_mock(&daemon, &mut wire, INCREMENTAL_COMMAND).await?;
  run_mock_prompt(&mut wire, &mut stream, "seed").await?;
  // Do not acknowledge the reference transfer as a reusable baseline.
  let (full, all, local_bytes, remote_bytes) =
    measure_window(&mut wire, &mut stream, None, None).await?;
  let (small, suffix, initial_local, initial_remote) =
    measure_window(&mut wire, &mut stream, Some(64), None).await?;
  assert_eq!(small.total_rows, 64);
  assert_eq!(small.total_rows + small.deferred_rows, full.total_rows);
  assert_eq!(small.sequence, full.sequence);
  assert!(all.ends_with(&suffix));
  assert!(initial_local < local_bytes);
  assert!(initial_remote < remote_bytes);
  confirm_history(&mut wire, &mut stream, &small, &suffix).await?;
  let (expanded, literal, more_local, more_remote) =
    measure_window(&mut wire, &mut stream, Some(256), Some(&small.content_hash)).await?;
  assert_eq!(expanded.total_rows, 256);
  assert_eq!(expanded.sequence, small.sequence);
  let delta = expanded
    .delta
    .as_ref()
    .ok_or("missing window expansion delta")?;
  assert_eq!(
    delta.literal_bytes + small.total_bytes,
    expanded.total_bytes
  );
  let rebuilt = assemble_delta(&suffix, &literal, delta)?;
  assert!(all.ends_with(&rebuilt));
  assert!(initial_local + more_local < local_bytes);
  assert!(initial_remote + more_remote < remote_bytes);
  confirm_history(&mut wire, &mut stream, &expanded, &rebuilt).await?;
  wire.detach(&mut stream).await?;
  kill_mock(&daemon, &mut wire, session_id).await
}

#[tokio::test]
async fn remote_pages_preserve_styled_history_and_delta_offsets() -> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut stream, _) = attach_mock(&daemon, &mut wire, INCREMENTAL_COMMAND).await?;
  run_mock_prompt(&mut wire, &mut stream, "seed").await?;
  let first = wire.checkpoint(&mut stream).await?;
  let local = download_history(&mut wire, &mut stream, &first, None, false).await?;
  let compact_bytes = wire.sent["history_page"].bytes;
  assert!(first.total_bytes > 64 * 1024 && compact_bytes < first.total_bytes);
  let remote = download_history(&mut wire, &mut stream, &first, None, true).await?;
  let remote_bytes = wire.sent["history_page"].bytes - compact_bytes;
  assert!(remote_bytes < compact_bytes / 2);
  assert_eq!(remote, local);
  confirm_history(&mut wire, &mut stream, &first, &remote).await?;

  run_mock_prompt(&mut wire, &mut stream, "changed-history").await?;
  let second = wire.checkpoint(&mut stream).await?;
  let delta = second.delta.as_ref().ok_or("missing history delta")?;
  let before = wire.sent["history_page"].bytes;
  let literal = download_history(
    &mut wire,
    &mut stream,
    &second,
    Some(&first.content_hash),
    true,
  )
  .await?;
  assert_eq!(literal.len() as u64, delta.literal_bytes);
  assert!(wire.sent["history_page"].bytes - before < delta.literal_bytes / 2);
  let rebuilt = assemble_delta(&remote, &literal, delta)?;
  confirm_history(&mut wire, &mut stream, &second, &rebuilt).await?;
  wire.detach(&mut stream).await?;
  let stats = request_frame_statistics(&daemon.socket).await?;
  assert_eq!(stats.received, wire.received);
  assert_eq!(stats.sent, wire.sent);
  assert_eq!(stats.repeated_history_payload_bytes, first.total_bytes);
  eprintln!(
    "styled scrollback: {} canonical, {compact_bytes} compact, {remote_bytes} compressed bytes",
    first.total_bytes
  );
  kill_mock(&daemon, &mut wire, session_id).await
}

#[tokio::test]
async fn changed_scrollback_sends_a_delta_and_stale_baselines_can_fetch_full_history() -> TestResult
{
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
  let (session_id, mut stream, initial_history) =
    attach_mock(&daemon, &mut wire, INCREMENTAL_COMMAND).await?;
  assert!(initial_history.delta.is_none());
  run_mock_prompt(&mut wire, &mut stream, "seed").await?;
  let first = wire.checkpoint(&mut stream).await?;
  assert!(first.delta.is_none());
  let baseline = download_history(&mut wire, &mut stream, &first, None, false).await?;
  assert!(baseline.len() > 64 * 1024);
  confirm_history(&mut wire, &mut stream, &first, &baseline).await?;

  run_mock_prompt(&mut wire, &mut stream, "changed-history").await?;
  let second = wire.checkpoint(&mut stream).await?;
  let delta = second
    .delta
    .as_ref()
    .ok_or("expected incremental history")?;
  assert_eq!(delta.baseline_hash, first.content_hash);
  let literal = download_history(
    &mut wire,
    &mut stream,
    &second,
    Some(&first.content_hash),
    false,
  )
  .await?;
  assert_eq!(literal.len() as u64, delta.literal_bytes);
  assert!(delta.literal_bytes < second.total_bytes / 20);
  let rebuilt = assemble_delta(&baseline, &literal, delta)?;
  assert!(std::str::from_utf8(&rebuilt)?.contains("changed-history"));
  confirm_history(&mut wire, &mut stream, &second, &rebuilt).await?;
  eprintln!(
    "changed mock scrollback sent {} literal bytes for {} full history bytes",
    literal.len(),
    second.total_bytes
  );

  run_mock_prompt(&mut wire, &mut stream, "changed-again").await?;
  let third = wire.checkpoint(&mut stream).await?;
  assert_eq!(
    third
      .delta
      .as_ref()
      .ok_or("expected fresh baseline")?
      .baseline_hash,
    second.content_hash
  );
  wire
    .send(
      &mut stream,
      ClientMessage::HistoryDeltaRequest {
        snapshot_id: third.snapshot_id.clone(),
        baseline_hash: first.content_hash,
        offset: 0,
        max_bytes: 4096,
      },
    )
    .await?;
  loop {
    if let ServerMessage::HistoryDeltaUnavailable { snapshot_id } =
      wire.receive(&mut stream).await?
    {
      assert_eq!(snapshot_id, third.snapshot_id);
      break;
    }
  }
  assert_stale_request_preserves_current_page(&mut wire, &mut stream, &second, &third).await?;
  let full = download_history(&mut wire, &mut stream, &third, None, false).await?;
  confirm_history(&mut wire, &mut stream, &third, &full).await?;

  let unchanged = wire.checkpoint(&mut stream).await?;
  assert_eq!(unchanged.content_hash, third.content_hash);
  assert_eq!(
    unchanged
      .delta
      .as_ref()
      .ok_or("expected unchanged history delta")?
      .literal_bytes,
    0
  );
  // The client already has these bytes. A history receipt alone must let
  // the daemon deliver the normal exit event without waiting for full pages.
  confirm_history(&mut wire, &mut stream, &unchanged, &full).await?;
  wire
    .send(
      &mut stream,
      ClientMessage::Input {
        data: b"exit\n".to_vec(),
      },
    )
    .await?;
  loop {
    if let ServerMessage::SessionEnded {
      session_id: ended,
      exit_code,
    } = wire.receive(&mut stream).await?
    {
      assert_eq!(ended, session_id);
      assert_eq!(exit_code, Some(0));
      return Ok(());
    }
  }
}
