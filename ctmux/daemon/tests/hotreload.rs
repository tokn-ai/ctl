#![cfg(any(target_os = "linux", target_os = "macos"))]

use ctl_core::executable::PreparedExecutable;
use ctmux_ipc::{
  HotreloadRequest, HotreloadResult, HotreloadStatus, LocalControlClientMessage,
  LocalControlErrorCode, LocalControlServerMessage, Stream, lifecycle::Client,
  local_control_handshake, read_local_control_frame, write_local_control_frame,
};
use ctmux_process_info::{Inspector, ProcessIdentity, birth_identity};
use ctmux_proto::{
  ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, PROTOCOL_VERSION, ServerMessage,
  TerminalSize, read_server_frame, write_frame,
};
use nix::{
  sys::signal::{Signal, killpg},
  unistd::Pid,
};
use std::{
  fs::{self, DirBuilder, File},
  io,
  os::unix::fs::{DirBuilderExt as _, MetadataExt as _},
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::Duration,
};
use tokio::time::{sleep, timeout};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const SHELL: &str = r#"
stty -echo -echonl -opost || exit 90
original_tty=$(tty) || exit 91
printf '%s\n' "$$" > shell.pid.tmp
mv shell.pid.tmp shell.pid || exit 92
counter=0
while IFS= read -r line; do
  [ "$(tty)" = "$original_tty" ] || exit 93
  [ "$line" != finish ] || exit 37
  counter=$((counter + 1))
  printf '%s:%s\r\n' "$counter" "$line"
done
exit 94
"#;

#[tokio::test]
async fn production_hotreload_resumes_the_original_shell_and_transport_state() {
  let mut fixture = Fixture::start().unwrap();
  let result = timeout(Duration::from_secs(60), exercise(&mut fixture)).await;
  assert!(
    matches!(result, Ok(Ok(()))),
    "ctmuxd hotreload fixture failed: {result:?}\n{}",
    fs::read_to_string(fixture.directory.0.join("daemon.log")).unwrap()
  );
}

async fn exercise(fixture: &mut Fixture) -> TestResult {
  let socket = fixture.directory.0.join("s");
  let control = ctmux_ipc::control_socket_path(&socket)?;
  let client = Client::new(socket.clone());
  let before = fixture.wait_for_control(&client).await?;
  let sockets = [inode(&socket)?, inode(&control)?];
  assert!(before.supported);
  assert_eq!(before.pid, fixture.child.id());
  assert_eq!(before.generation, 0);

  let size = TerminalSize::default();
  let session = create_session(&socket, &fixture.directory.0, &size).await?;
  let shell = fixture.remember_shell().await?;
  let (mut stream, token, mut sequence) = attach(&socket, &session, &size).await?;
  applied(&mut stream, sequence).await?;
  input(&mut stream, b"before\n").await?;
  expect_output(&mut stream, &mut sequence, b"1:before\r\n").await?;
  applied(&mut stream, sequence).await?;
  let candidate = fixture.directory.0.join("replacement");
  let original = Path::new(env!("CARGO_BIN_EXE_ctmuxd"));
  fs::copy(original, &candidate)?;
  assert_ne!(inode(original)?, inode(&candidate)?);
  let expected = PreparedExecutable::prepare(candidate.clone(), &[]).await?;
  let sha256 = expected.sha256_hex();
  reject_wrong_digest(&client, &control, &before, &candidate, &sha256).await?;
  input(&mut stream, b"after-rejection\n").await?;
  expect_output(&mut stream, &mut sequence, b"2:after-rejection\r\n").await?;
  applied(&mut stream, sequence).await?;

  let applied_before_reload = sequence;
  input(&mut stream, b"pending\n").await?;
  expect_output(&mut stream, &mut sequence, b"3:pending\r\n").await?;
  let receipt = client
    .prepare_hotreload(candidate.clone(), &expected.info, &sha256)
    .await?
    .activate()
    .await?;
  assert_eq!(receipt.pid, before.pid);
  assert_eq!(receipt.instance_id, before.instance_id);
  assert_eq!((receipt.previous_generation, receipt.generation), (0, 1));
  assert_eq!(receipt.sha256, sha256);
  assert!(expected.matches(&receipt.after));
  assert_eq!([inode(&socket)?, inode(&control)?], sockets);
  assert_eq!(birth_identity(shell.pid)?, shell);
  assert_eq!(
    Inspector::new(shell.pid)?.inspect(None)?.shell.parent_pid,
    receipt.pid
  );
  #[cfg(target_os = "linux")]
  assert_eq!(
    fs::read_link(format!("/proc/{}/exe", receipt.pid))?,
    candidate
  );

  expect_transport_closed(&mut stream).await?;
  let mut stream = resume(&socket, &session, size, &token, applied_before_reload).await?;
  let mut sequence = applied_before_reload;
  expect_output(&mut stream, &mut sequence, b"3:pending\r\n").await?;
  applied(&mut stream, sequence).await?;
  input(&mut stream, b"after\n").await?;
  expect_output(&mut stream, &mut sequence, b"4:after\r\n").await?;
  applied(&mut stream, sequence).await?;
  input(&mut stream, b"finish\n").await?;
  let Some(ServerMessage::SessionEnded { exit_code, .. }) = event(&mut stream).await? else {
    return Err("the original shell did not report its exit status".into());
  };
  assert_eq!(exit_code, Some(37));
  assert!(birth_identity(shell.pid).is_err());
  drop(stream);
  fixture.wait_for_exit().await?;
  assert!(!socket.exists() && !control.exists());
  for entry in fs::read_dir(&fixture.directory.0)? {
    assert!(
      !entry?
        .file_name()
        .as_encoded_bytes()
        .starts_with(b".handoff-")
    );
  }
  Ok(())
}

async fn reject_wrong_digest(
  client: &Client,
  control: &Path,
  before: &HotreloadStatus,
  candidate: &Path,
  valid_sha256: &str,
) -> TestResult {
  let reload_id = uuid::Uuid::new_v4().to_string();
  let mut sha256 = valid_sha256.to_owned();
  sha256.replace_range(
    ..1,
    if valid_sha256.starts_with('0') {
      "1"
    } else {
      "0"
    },
  );
  let request = HotreloadRequest {
    reload_id: reload_id.clone(),
    expected_pid: before.pid,
    expected_instance: before.instance_id.clone(),
    expected_generation: before.generation,
    executable: candidate
      .to_str()
      .ok_or("fixture candidate is not UTF-8")?
      .into(),
    sha256,
  };
  let mut stream = Stream::connect(control).await?;
  local_control_handshake(&mut stream).await?;
  write_local_control_frame(
    &mut stream,
    &LocalControlClientMessage::ActivateHotreload { request },
  )
  .await?;
  let result = read_local_control_frame(&mut stream).await?;
  assert!(matches!(
    result,
    Some(LocalControlServerMessage::Error { code: LocalControlErrorCode::InvalidRequest, message })
      if message.contains("candidate changed after selection")
  ));
  let after = client.inspect_hotreload().await?;
  assert_eq!(
    (after.pid, after.generation),
    (before.pid, before.generation)
  );
  assert_eq!(after.instance_id, before.instance_id);
  let outcome = after
    .last_outcome
    .ok_or("ctmuxd did not record the rejected reload")?;
  assert_eq!(outcome.reload_id, reload_id);
  assert!(matches!(outcome.result, HotreloadResult::Failed { .. }));
  Ok(())
}

fn inode(path: &Path) -> io::Result<(u64, u64)> {
  let metadata = fs::symlink_metadata(path)?;
  Ok((metadata.dev(), metadata.ino()))
}

async fn open(socket: &Path) -> TestResult<Stream> {
  let mut stream = Stream::connect(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::Handshake {
      protocol: ctmux_proto::protocol_offer(),
      client_name: "hotreload-test".into(),
      client_version: "1".into(),
    },
  )
  .await?;
  assert!(matches!(
    event(&mut stream).await?,
    Some(ServerMessage::HandshakeAccepted {
      protocol_version: PROTOCOL_VERSION,
      ..
    })
  ));
  Ok(stream)
}

async fn create_session(
  socket: &Path,
  directory: &Path,
  size: &TerminalSize,
) -> TestResult<String> {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::CreateSession {
      name: Some("production-hotreload".into()),
      command: Some(CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), SHELL.into()],
      }),
      working_directory: Some(directory.to_string_lossy().into_owned()),
      terminal_size: size.clone(),
    },
  )
  .await?;
  match event(&mut stream).await? {
    Some(ServerMessage::SessionCreated { session }) => Ok(session.terminal_id),
    other => Err(format!("unexpected session creation response: {other:?}").into()),
  }
}

async fn attach(
  socket: &Path,
  session: &str,
  size: &TerminalSize,
) -> TestResult<(Stream, String, u64)> {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::AttachSession {
      session: session.into(),
      resume_from: None,
      terminal_size: size.clone(),
      request_input_lease: true,
      request_layout_lease: true,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  match event(&mut stream).await? {
    Some(ServerMessage::Attached {
      attachment_token,
      replay_from,
      input_lease,
      layout_lease,
      ..
    }) => {
      assert!(input_lease.owned_by_client && layout_lease.owned_by_client);
      Ok((stream, attachment_token, replay_from))
    }
    other => Err(format!("unexpected initial attachment response: {other:?}").into()),
  }
}

async fn resume(
  socket: &Path,
  session: &str,
  size: TerminalSize,
  token: &str,
  sequence: u64,
) -> TestResult<Stream> {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::ResumeAttachment {
      session: session.into(),
      attachment_token: token.into(),
      resume_from: Some(sequence),
      terminal_size: size,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  let Some(ServerMessage::Attached {
    attachment_token,
    session: attached,
    replay_from,
    history_gap,
    checkpoint,
    input_lease,
    layout_lease,
    ..
  }) = event(&mut stream).await?
  else {
    return Err("successor did not resume the original attachment".into());
  };
  assert_eq!(attachment_token, token);
  assert_eq!(attached.terminal_id, session);
  assert_eq!(replay_from, sequence);
  assert!(!history_gap && checkpoint.is_none());
  assert!(input_lease.owned_by_client && layout_lease.owned_by_client);
  Ok(stream)
}

async fn input(stream: &mut Stream, bytes: &[u8]) -> TestResult {
  write_frame(
    stream,
    &ClientMessage::Input {
      data: bytes.to_vec(),
    },
  )
  .await?;
  Ok(())
}

async fn applied(stream: &mut Stream, sequence: u64) -> TestResult {
  write_frame(stream, &ClientMessage::PresentationApplied { sequence }).await?;
  Ok(())
}

async fn expect_output(stream: &mut Stream, sequence: &mut u64, expected: &[u8]) -> TestResult {
  let mut bytes = Vec::new();
  while bytes.len() < expected.len() {
    match event(stream).await? {
      Some(ServerMessage::Output {
        sequence_start,
        sequence_end,
        data,
      }) => {
        assert_eq!(sequence_start, *sequence);
        assert_eq!(sequence_end, sequence_start + data.len() as u64);
        bytes.extend(data);
        *sequence = sequence_end;
      }
      other => return Err(format!("unexpected output response: {other:?}").into()),
    }
  }
  assert_eq!(bytes, expected);
  Ok(())
}

async fn event(stream: &mut Stream) -> Result<Option<ServerMessage>, ctmux_proto::CodecError> {
  loop {
    match read_server_frame(stream, PROTOCOL_VERSION).await? {
      Some(
        ServerMessage::ShellStateChanged { .. }
        | ServerMessage::ViewSnapshot { .. }
        | ServerMessage::LeaseStatus { .. },
      ) => {}
      event => return Ok(event),
    }
  }
}

async fn expect_transport_closed(stream: &mut Stream) -> TestResult {
  loop {
    match event(stream).await {
      Ok(None) => return Ok(()),
      Ok(Some(_)) => {}
      Err(ctmux_proto::CodecError::Io(error)) if error.kind() == io::ErrorKind::ConnectionReset => {
        return Ok(());
      }
      Err(error) => return Err(error.into()),
    }
  }
}

struct Scratch(PathBuf);

impl Scratch {
  fn new() -> io::Result<Self> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ctmux-hr");
    fs::create_dir_all(&root)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let path = root.canonicalize()?.join(&id[..16]);
    DirBuilder::new().mode(0o700).create(&path)?;
    Ok(Self(path))
  }
}

impl Drop for Scratch {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

struct Fixture {
  child: Child,
  directory: Scratch,
  shell: Option<ProcessIdentity>,
}

impl Fixture {
  fn start() -> io::Result<Self> {
    let directory = Scratch::new()?;
    let log = File::create(directory.0.join("daemon.log"))?;
    let child = Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
      .arg("--detach-from-terminal")
      .args(["--startup-idle-seconds", "30"])
      .arg("--socket")
      .arg(directory.0.join("s"))
      .env_clear()
      .env("PATH", "/usr/bin:/bin")
      .env("HOME", &directory.0)
      .stdin(Stdio::null())
      .stdout(log.try_clone()?)
      .stderr(log)
      .spawn()?;
    Ok(Self {
      child,
      directory,
      shell: None,
    })
  }

  async fn wait_for_control(&mut self, client: &Client) -> TestResult<HotreloadStatus> {
    loop {
      if let Ok(status) = client.inspect_hotreload().await {
        return Ok(status);
      }
      if let Some(status) = self.child.try_wait()? {
        return Err(format!("ctmuxd exited before serving control requests: {status}").into());
      }
      sleep(Duration::from_millis(10)).await;
    }
  }

  async fn remember_shell(&mut self) -> TestResult<ProcessIdentity> {
    let marker = self.directory.0.join("shell.pid");
    while !marker.is_file() {
      sleep(Duration::from_millis(5)).await;
    }
    let pid = fs::read_to_string(marker)?.trim().parse()?;
    let shell = Inspector::new(pid)?.inspect(None)?.shell;
    assert_eq!(shell.parent_pid, self.child.id());
    self.shell = Some(shell.identity);
    Ok(shell.identity)
  }

  async fn wait_for_exit(&mut self) -> TestResult {
    loop {
      if let Some(status) = self.child.try_wait()? {
        return if status.success() {
          Ok(())
        } else {
          Err(format!("ctmuxd exited with {status}").into())
        };
      }
      sleep(Duration::from_millis(5)).await;
    }
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    if let Some(expected) = self.shell
      && let Ok(inspector) = Inspector::new(expected.pid)
      && let Ok(snapshot) = inspector.inspect(None)
      && snapshot.shell.identity == expected
      && snapshot.shell.process_group == expected.pid
    {
      let group = Pid::from_raw(i32::try_from(expected.pid).unwrap());
      let _ = killpg(group, Signal::SIGKILL);
    }
    if self.child.try_wait().ok().flatten().is_none() {
      let _ = self.child.kill();
      let _ = self.child.wait();
    }
  }
}
