#![cfg(unix)]

use ctmux_ipc::{FrameCount, FrameStatistics, request_frame_statistics};
use ctmux_proto::{
  ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, MAX_FRAME_SIZE, PROTOCOL_VERSION,
  ServerMessage, TerminalHistoryManifest, TerminalSize, protocol_offer, read_server_frame,
  write_frame,
};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::io::AsyncReadExt as _;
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
type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Counts = BTreeMap<String, FrameCount>;

struct Daemon {
  child: Child,
  directory: PathBuf,
  socket: PathBuf,
}

impl Daemon {
  async fn start() -> TestResult<Self> {
    let parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(parent)?;
    let directory = parent.join(format!(
      "t-{}",
      &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    fs::DirBuilder::new().mode(0o700).create(&directory)?;
    let socket = directory.join("s");
    let child = match Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
      .args(["--startup-idle-seconds", "30", "--socket"])
      .arg(&socket)
      .env("CTL_DATA_DIR", &directory)
      .env("CTL_LOG_LEVEL", "error")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .spawn()
    {
      Ok(child) => child,
      Err(error) => {
        fs::remove_dir_all(&directory)?;
        return Err(error.into());
      }
    };
    let mut daemon = Self {
      child,
      directory,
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
    let _ = fs::remove_dir_all(&self.directory);
  }
}

#[derive(Default)]
struct Wire {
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

  async fn receive(&mut self, stream: &mut UnixStream) -> TestResult<ServerMessage> {
    let (frame, bytes) = timeout(TEST_TIMEOUT, async {
      let mut prefix = [0; 4];
      stream.read_exact(&mut prefix).await?;
      let length = u32::from_be_bytes(prefix) as usize;
      assert!((1..=MAX_FRAME_SIZE).contains(&length));
      let mut data = prefix.to_vec();
      data.resize(length + 4, 0);
      stream.read_exact(&mut data[4..]).await?;
      let frame = read_server_frame(&mut data.as_slice(), PROTOCOL_VERSION)
        .await?
        .ok_or("server returned no message")?;
      Ok::<_, Box<dyn Error + Send + Sync>>((frame, data.len()))
    })
    .await??;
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
  wire
    .send(attachment, ClientMessage::RequestCheckpoint)
    .await?;
  let (checkpoint, history) = loop {
    if let ServerMessage::Checkpoint {
      checkpoint,
      history_manifest: Some(history),
      ..
    } = wire.receive(attachment).await?
    {
      break (checkpoint, history);
    }
  };
  wire.acknowledge(attachment, checkpoint.sequence).await?;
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
      return Ok(*history);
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
  Ok(())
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

#[tokio::test]
async fn frame_statistics_count_the_live_output_and_history_of_a_mock_command() -> TestResult {
  let daemon = Daemon::start().await?;
  let mut wire = Wire::default();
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
          arguments: vec!["-c".into(), MOCK_COMMAND.into()],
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
      &session.session_id,
      &history.snapshot_id,
      &history.content_hash,
    ],
  )?;

  let mut cleanup = wire.connect(&daemon.socket).await?;
  wire
    .send(
      &mut cleanup,
      ClientMessage::KillSession {
        session: session.session_id,
      },
    )
    .await?;
  assert!(matches!(
    wire.receive(&mut cleanup).await?,
    ServerMessage::Success
  ));
  Ok(())
}
