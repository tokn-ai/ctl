use super::*;
use ctmux_ipc::{ManagedOperation, local_control_handshake};
use ctmux_process_info::{Inspector, ProcessInfo};
use ctmux_proto::{
  CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, SplitAxis, TerminalSize, ViewInfo,
  read_server_frame,
};
use nix::{
  sys::signal::{Signal, killpg},
  unistd::Pid,
};
use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
use serde::{Deserialize, Serialize};
use std::{
  fs::{self, File},
  os::{
    fd::{AsRawFd, OwnedFd, RawFd},
    unix::{
      fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
      net::UnixListener as StdListener,
      process::CommandExt,
    },
  },
  process::{Child, Command, Stdio},
};
use tokio::time::{sleep, timeout};

const ACTOR: &str = "server::handoff_tests::exec_actor";
const MODE: &str = "CTMUXD_DAEMON_HANDOFF_TEST_MODE";
const DIRECTORY: &str = "CTMUXD_DAEMON_HANDOFF_TEST_DIRECTORY";
const TIMEOUT: Duration = Duration::from_secs(10);
const SHELL: &str = r#"
stty icanon eof '^D' -opost -echo || exit 90
original_tty=$(tty) || exit 91
sleep 120 &
job=$!
trap 'kill "$job" 2>/dev/null; wait "$job" 2>/dev/null' EXIT
printf '%s %s\n' "$$" "$job" > "$1.pids.tmp"
mv "$1.pids.tmp" "$1.pids" || exit 93
while IFS= read -r line; do
  [ "$(tty)" = "$original_tty" ] && kill -0 "$job" || exit 92
  if [ "$1:$line" = right:before ]; then
    stty rows 7 cols 43 || exit 94
  fi
  printf '%s:%s\r\n' "$1" "$line"
  if [ "$1:$line" = right:after ]; then
    actual_size=$(stty size) || exit 95
    printf 'right:size:%s\r\n' "$actual_size"
  fi
done
printf '%s:exit\r\n' "$1"
exit 37
"#;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[tokio::test]
async fn real_daemon_reconnects_both_panes_after_exec() {
  let mut fixture = Fixture::start().unwrap();
  let result = timeout(Duration::from_secs(40), exercise(&mut fixture)).await;
  assert!(
    matches!(result, Ok(Ok(()))),
    "daemon handoff fixture failed: {result:?}\n{}",
    fixture.log()
  );
}

#[test]
#[ignore = "private subprocess entry point for the daemon handoff fixture"]
fn exec_actor() {
  let Some(directory) = std::env::var_os(DIRECTORY).map(PathBuf::from) else {
    return;
  };
  let result = match std::env::var(MODE).unwrap().as_str() {
    "capture" => capture(&directory),
    "restore" => restore(&directory),
    mode => panic!("unsupported fixture mode {mode}"),
  };
  result.unwrap();
}

fn actor_command(directory: &Path, mode: &str) -> io::Result<Command> {
  let mut command = Command::new(std::env::current_exe()?);
  command
    .args(["--exact", ACTOR, "--ignored", "--nocapture"])
    .env_clear()
    .env("PATH", "/usr/bin:/bin")
    .env("HOME", directory)
    .env(DIRECTORY, directory)
    .env(MODE, mode);
  Ok(command)
}

fn config(directory: &Path) -> DaemonConfig {
  DaemonConfig {
    socket_path: directory.join("s"),
    startup_idle_timeout: TIMEOUT,
    attachment_liveness_timeout: Duration::from_secs(30),
    ..DaemonConfig::default()
  }
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
}

fn capture(directory: &Path) -> TestResult {
  let config = config(directory);
  let liveness = attachment_liveness(config.attachment_liveness_timeout)?;
  let runtime = runtime()?;
  let (endpoints, sessions) = runtime.block_on(prepare_daemon(&config))?;
  let (connections, restart) = daemon_runtime();
  runtime.block_on(async {
    let marker = directory.join("cutover");
    tokio::select! {
      result = serve_prepared(&config, &endpoints, &sessions, &connections, &restart, liveness) => {
        result?;
        return Err("daemon exited before cutover".into());
      }
      result = wait_for_file(&marker) => result?,
    }
    // The accept future has been dropped. Existing handlers now close and
    // suspend their attachment tokens through ordinary transport teardown.
    restart.cancel_other_connections();
    timeout(TIMEOUT, async {
      while connections.count() != 0 {
        connections.changed().await;
      }
    })
    .await?;
    Ok::<(), Box<dyn std::error::Error>>(())
  })?;

  let data = fcntl_dupfd_cloexec(&endpoints.listener, 3)?;
  let control = fcntl_dupfd_cloexec(&endpoints.control_listener, 3)?;
  let listeners = Listeners {
    data: SavedListener::new(&data, &endpoints.data_socket_guard),
    control: SavedListener::new(&control, &endpoints.control_socket_guard),
  };
  serde_json::to_writer(private_file(&directory.join("listeners.json"))?, &listeners)?;
  sessions.with_staged_handoff(TIMEOUT, |staged| {
    staged.write_checkpoint(private_file(&directory.join("sessions.state"))?)?;
    staged.enable_inheritance()?;
    fcntl_setfd(&data, FdFlags::empty())?;
    fcntl_setfd(&control, FdFlags::empty())?;
    Err::<(), _>(actor_command(directory, "restore")?.exec())
  })?;
  Err("exec unexpectedly returned success".into())
}

fn restore(directory: &Path) -> TestResult {
  let config = config(directory);
  let control_path = ctmux_ipc::control_socket_path(&config.socket_path)?;
  let listeners: Listeners =
    serde_json::from_reader(File::open(directory.join("listeners.json"))?)?;
  let reserved = [listeners.data.fd, listeners.control.fd];
  if reserved[0] == reserved[1] {
    return Err("listener descriptors are not distinct".into());
  }
  // Claim both inherited descriptors before initializing the new Tokio runtime.
  let data = listeners.data.adopt(&config.socket_path)?;
  let control = listeners.control.adopt(&control_path)?;
  runtime()?.block_on(async {
    let endpoints = DaemonEndpoints {
      listener: Listener::from_std(data)?,
      control_listener: Listener::from_std(control)?,
      data_socket_guard: SocketGuard::new(config.socket_path.clone())?,
      control_socket_guard: SocketGuard::new(control_path)?,
    };
    let sessions = SessionManager::restore_handoff(
      directory.to_owned(),
      File::open(directory.join("sessions.state"))?,
      &reserved,
    )?;
    let (connections, restart) = daemon_runtime();
    let ready = directory.join("restored.tmp");
    fs::write(&ready, std::process::id().to_string())?;
    fs::rename(ready, directory.join("restored"))?;
    serve_prepared(
      &config,
      &endpoints,
      &sessions,
      &connections,
      &restart,
      attachment_liveness(config.attachment_liveness_timeout)?,
    )
    .await?;
    Ok(())
  })
}

#[derive(Deserialize, Serialize)]
struct Listeners {
  data: SavedListener,
  control: SavedListener,
}

#[derive(Deserialize, Serialize)]
struct SavedListener {
  fd: RawFd,
  device: u64,
  inode: u64,
}

impl SavedListener {
  fn new(fd: &OwnedFd, guard: &SocketGuard) -> Self {
    Self {
      fd: fd.as_raw_fd(),
      device: guard.device,
      inode: guard.inode,
    }
  }

  fn adopt(&self, path: &Path) -> io::Result<StdListener> {
    let metadata = fs::symlink_metadata(path)?;
    if self.fd < 3
      || !metadata.file_type().is_socket()
      || metadata.uid() != rustix::process::getuid().as_raw()
      || (metadata.dev(), metadata.ino()) != (self.device, self.inode)
    {
      return Err(io::Error::other("inherited listener identity changed"));
    }
    let fd: OwnedFd = crate::unix_fd::duplicate(self.fd)?.into();
    let listener = StdListener::from(fd);
    if listener.local_addr()?.as_pathname() != Some(path) {
      return Err(io::Error::other("inherited listener address changed"));
    }
    listener.set_nonblocking(true)?;
    // Only this actor's exclusive startup owns the inherited descriptor.
    nix::unistd::close(self.fd).map_err(io::Error::from)?;
    Ok(listener)
  }
}

async fn exercise(fixture: &mut Fixture) -> TestResult {
  let socket = config(&fixture.directory).socket_path;
  let control = ctmux_ipc::control_socket_path(&socket)?;
  wait_for_file(&socket).await?;
  let old_sockets = [socket_identity(&socket)?, socket_identity(&control)?];
  let instance = daemon_instance(&control, None).await?;
  let canvas = TerminalSize::default();
  let ServerMessage::SessionCreated { session } = request(
    &socket,
    ClientMessage::CreateSession {
      name: Some("handoff".into()),
      command: Some(shell("left")),
      working_directory: Some(fixture.directory.to_string_lossy().into_owned()),
      terminal_size: canvas.clone(),
    },
  )
  .await?
  else {
    return Err("daemon did not create the root pane".into());
  };
  let ServerMessage::ViewSnapshot { view } = request(
    &socket,
    ClientMessage::SplitTerminal {
      terminal_id: session.terminal_id.clone(),
      axis: SplitAxis::Horizontal,
      command: Some(shell("right")),
      working_directory: Some(fixture.directory.to_string_lossy().into_owned()),
      terminal_size: canvas,
    },
  )
  .await?
  else {
    return Err("daemon did not split the view".into());
  };
  assert_eq!(view.terminals.len(), 2);
  let right = view
    .terminals
    .iter()
    .find(|pane| pane.terminal_id != session.terminal_id)
    .unwrap();
  let mut panes = [
    Pane::attach(&socket, &session.terminal_id, &view, true).await?,
    Pane::attach(&socket, &right.terminal_id, &view, false).await?,
  ];
  for (pane, role) in panes.iter_mut().zip(["left", "right"]) {
    wait_for_file(&fixture.directory.join(format!("{role}.pids"))).await?;
    fixture.remember_processes(role)?;
    pane.input(b"before\n").await?;
    pane.output(format!("{role}:before\r\n").as_bytes()).await?;
    pane.ack().await?;
    pane.input(b"pending\n").await?;
    // Read the frame but leave the renderer's applied cursor at "before".
    pane
      .output(format!("{role}:pending\r\n").as_bytes())
      .await?;
  }
  let before = current_view(&socket, &session.session_id).await?;
  let right_layout = &before
    .terminals
    .iter()
    .find(|terminal| terminal.terminal_id == panes[1].terminal_id)
    .unwrap()
    .terminal_size;
  // stty changes the kernel PTY directly, without a daemon layout event.
  assert_ne!((right_layout.rows, right_layout.columns), (7, 43));

  fs::write(fixture.directory.join("cutover"), [])?;
  for pane in &mut panes {
    pane.expect_disconnected().await?;
  }
  wait_for_file(&fixture.directory.join("restored")).await?;
  let pid: u32 = fs::read_to_string(fixture.directory.join("restored"))?.parse()?;
  assert_eq!(pid, fixture.actor.id());
  assert_eq!(
    [socket_identity(&socket)?, socket_identity(&control)?],
    old_sockets
  );
  assert_eq!(daemon_instance(&control, Some(&instance)).await?, instance);
  assert_eq!(current_view(&socket, &session.session_id).await?, before);
  fixture.assert_processes_still_running()?;
  verify_reconnected_panes(&mut panes, &socket, &before).await?;
  fixture.finish().await?;
  assert!(!socket.exists() && !control.exists());
  Ok(())
}

async fn verify_reconnected_panes(
  panes: &mut [Pane; 2],
  socket: &Path,
  before: &ViewInfo,
) -> TestResult {
  // Check the right PTY before resuming the layout owner. That attachment
  // explicitly reapplies its canvas dimensions to both panes.
  for (pane, role) in panes.iter_mut().rev().zip(["right", "left"]) {
    pane.resume(socket, before).await?;
    pane
      .output(format!("{role}:pending\r\n").as_bytes())
      .await?;
    pane.ack().await?;
    pane.input(b"after\n").await?;
    let expected: &[u8] = if role == "right" {
      b"right:after\r\nright:size:7 43\r\n"
    } else {
      b"left:after\r\n"
    };
    pane.output(expected).await?;
    pane.ack().await?;
  }
  let [left, right] = panes;
  left.input(b"\x04").await?;
  left.output(b"left:exit\r\n").await?;
  left.expect_exit().await?;
  // Removing the left pane expands the remaining PTY to the full view. The
  // renderer must apply that replacement before consuming more raw output.
  right.expect_expanded(&before.canvas_size).await?;
  right.input(b"\x04").await?;
  right.output(b"right:exit\r\n").await?;
  right.expect_exit().await
}

fn shell(role: &str) -> CommandSpec {
  CommandSpec {
    program: "/bin/sh".into(),
    arguments: vec!["-c".into(), SHELL.into(), "fixture".into(), role.into()],
  }
}

async fn daemon_instance(socket: &Path, expected: Option<&str>) -> TestResult<String> {
  let mut stream = Stream::connect(socket).await?;
  local_control_handshake(&mut stream).await?;
  write_local_control_frame(
    &mut stream,
    &LocalControlClientMessage::ManageSession {
      expected_instance: expected.map(str::to_owned),
      task_id: Uuid::nil().to_string(),
      run_id: Uuid::nil().to_string(),
      operation: ManagedOperation::Status,
    },
  )
  .await?;
  match read_local_control_frame(&mut stream).await? {
    Some(LocalControlServerMessage::ManagedSession {
      instance_id,
      session: None,
    }) => Ok(instance_id),
    other => Err(format!("unexpected daemon status: {other:?}").into()),
  }
}

async fn current_view(socket: &Path, session: &str) -> TestResult<ViewInfo> {
  match request(
    socket,
    ClientMessage::GetView {
      session: session.into(),
    },
  )
  .await?
  {
    ServerMessage::ViewSnapshot { view } => Ok(view),
    other => Err(format!("unexpected view response: {other:?}").into()),
  }
}

async fn open(socket: &Path) -> TestResult<Stream> {
  let mut stream = Stream::connect(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::Handshake {
      protocol: ctmux_proto::protocol_offer(),
      client_name: "handoff-fixture".into(),
      client_version: "test".into(),
    },
  )
  .await?;
  assert!(matches!(
    message(&mut stream).await?,
    ServerMessage::HandshakeAccepted {
      protocol_version: PROTOCOL_VERSION,
      ..
    }
  ));
  Ok(stream)
}

async fn request(socket: &Path, request: ClientMessage) -> TestResult<ServerMessage> {
  let mut stream = open(socket).await?;
  write_frame(&mut stream, &request).await?;
  message(&mut stream).await
}

async fn message(stream: &mut Stream) -> TestResult<ServerMessage> {
  Ok(
    read_server_frame(stream, PROTOCOL_VERSION)
      .await?
      .ok_or("daemon closed the transport")?,
  )
}

struct Pane {
  stream: Stream,
  terminal_id: String,
  token: String,
  layout_owner: bool,
  sequence: u64,
  applied: u64,
}

impl Pane {
  async fn attach(
    socket: &Path,
    id: &str,
    view: &ViewInfo,
    layout_owner: bool,
  ) -> TestResult<Self> {
    let mut stream = open(socket).await?;
    write_frame(
      &mut stream,
      &ClientMessage::AttachSession {
        session: id.into(),
        resume_from: None,
        terminal_size: view.canvas_size.clone(),
        request_input_lease: true,
        request_layout_lease: layout_owner,
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await?;
    let attached = message(&mut stream).await?;
    let ServerMessage::Attached {
      attachment_token,
      session,
      replay_from,
      checkpoint,
      input_lease,
      layout_lease,
      ..
    } = attached
    else {
      return Err(format!("unexpected attach response: {attached:?}").into());
    };
    assert_eq!(session.terminal_id, id);
    assert_eq!(session.view_id, view.view_id);
    assert!(input_lease.owned_by_client);
    assert_eq!(layout_lease.owned_by_client, layout_owner);
    assert_eq!(checkpoint.unwrap().sequence, replay_from);
    let mut pane = Self {
      stream,
      terminal_id: id.into(),
      token: attachment_token,
      layout_owner,
      sequence: replay_from,
      applied: replay_from,
    };
    pane.ack().await?;
    Ok(pane)
  }

  async fn resume(&mut self, socket: &Path, view: &ViewInfo) -> TestResult {
    let mut stream = open(socket).await?;
    write_frame(
      &mut stream,
      &ClientMessage::ResumeAttachment {
        session: self.terminal_id.clone(),
        attachment_token: self.token.clone(),
        resume_from: Some(self.applied),
        terminal_size: view.canvas_size.clone(),
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await?;
    let attached = message(&mut stream).await?;
    let ServerMessage::Attached {
      attachment_token,
      session,
      replay_from,
      history_gap,
      checkpoint,
      input_lease,
      layout_lease,
      ..
    } = attached
    else {
      return Err(format!("unexpected resume response: {attached:?}").into());
    };
    assert_eq!(attachment_token, self.token);
    assert_eq!(session.terminal_id, self.terminal_id);
    assert_eq!(session.session_id, view.session_id);
    assert_eq!(session.view_id, view.view_id);
    assert_eq!(replay_from, self.applied);
    assert!(!history_gap && checkpoint.is_none());
    assert!(input_lease.held && input_lease.owned_by_client);
    assert!(layout_lease.held);
    assert_eq!(layout_lease.owned_by_client, self.layout_owner);
    self.stream = stream;
    self.sequence = replay_from;
    Ok(())
  }

  async fn input(&mut self, data: &[u8]) -> TestResult {
    write_frame(
      &mut self.stream,
      &ClientMessage::Input {
        data: data.to_vec(),
      },
    )
    .await?;
    Ok(())
  }

  async fn ack(&mut self) -> TestResult {
    write_frame(
      &mut self.stream,
      &ClientMessage::PresentationApplied {
        sequence: self.sequence,
      },
    )
    .await?;
    self.applied = self.sequence;
    Ok(())
  }

  async fn output(&mut self, expected: &[u8]) -> TestResult {
    let mut received = Vec::new();
    while received.len() < expected.len() {
      match self.event().await?.ok_or("daemon closed the transport")? {
        ServerMessage::Output {
          sequence_start,
          sequence_end,
          data,
        } => {
          assert_eq!(sequence_start, self.sequence);
          assert_eq!(sequence_end, sequence_start + data.len() as u64);
          received.extend(data);
          self.sequence = sequence_end;
        }
        other => return Err(format!("unexpected output response: {other:?}").into()),
      }
    }
    assert_eq!(received, expected);
    Ok(())
  }

  async fn event(&mut self) -> TestResult<Option<ServerMessage>> {
    loop {
      match read_server_frame(&mut self.stream, PROTOCOL_VERSION).await? {
        Some(
          ServerMessage::ShellStateChanged { .. }
          | ServerMessage::ViewSnapshot { .. }
          | ServerMessage::LeaseStatus { .. },
        ) => {}
        frame => return Ok(frame),
      }
    }
  }

  async fn expect_disconnected(&mut self) -> TestResult {
    let frame = self.event().await?;
    assert!(
      frame.is_none(),
      "unexpected frame during cutover: {frame:?}"
    );
    Ok(())
  }

  async fn expect_expanded(&mut self, size: &TerminalSize) -> TestResult {
    let frame = self.event().await?;
    let Some(ServerMessage::Checkpoint {
      checkpoint,
      history,
      history_manifest,
      history_gap: false,
    }) = frame
    else {
      return Err(format!("unexpected pane expansion response: {frame:?}").into());
    };
    assert!(checkpoint.is_supported() && history.is_supported());
    assert_eq!(checkpoint.sequence, self.sequence);
    assert_eq!(history.sequence, self.sequence);
    assert_eq!(&checkpoint.terminal_size, size);
    assert_eq!(checkpoint.input_prefix.as_slice(), b"");
    assert!(
      history_manifest
        .is_some_and(|history| { history.sequence == self.sequence && history.total_bytes == 0 })
    );

    let mut screen = avt::Vt::new(usize::from(size.columns), usize::from(size.rows));
    screen.feed_str(std::str::from_utf8(&checkpoint.payload)?);
    let lines = screen.text();
    for expected in [
      "right:before",
      "right:pending",
      "right:after",
      "right:size:7 43",
    ] {
      assert!(
        lines.iter().any(|line| line == expected),
        "missing {expected}"
      );
    }
    self.ack().await
  }

  async fn expect_exit(&mut self) -> TestResult {
    let frame = self.event().await?;
    assert!(
      matches!(
        frame,
        Some(ServerMessage::SessionEnded {
          exit_code: Some(37),
          ..
        })
      ),
      "unexpected exit response: {frame:?}"
    );
    Ok(())
  }
}

fn private_file(path: &Path) -> io::Result<File> {
  File::options()
    .create_new(true)
    .write(true)
    .mode(0o600)
    .open(path)
}

async fn wait_for_file(path: &Path) -> io::Result<()> {
  timeout(TIMEOUT, async {
    while !path.exists() {
      sleep(Duration::from_millis(10)).await;
    }
  })
  .await
  .map_err(|_| {
    io::Error::new(
      io::ErrorKind::TimedOut,
      format!("missing fixture {}", path.display()),
    )
  })
}

fn socket_identity(path: &Path) -> io::Result<(u64, u64)> {
  let metadata = fs::symlink_metadata(path)?;
  assert!(metadata.file_type().is_socket());
  Ok((metadata.dev(), metadata.ino()))
}

struct Fixture {
  directory: PathBuf,
  actor: Child,
  processes: Vec<(ProcessInfo, ProcessInfo)>,
}

impl Fixture {
  fn start() -> io::Result<Self> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
      .parent()
      .unwrap()
      .parent()
      .unwrap()
      .join("target/ctmux-exec");
    fs::create_dir_all(&root)?;
    let directory = root.join(&Uuid::new_v4().simple().to_string()[..10]);
    fs::DirBuilder::new().mode(0o700).create(&directory)?;
    let spawn = (|| {
      let log = private_file(&directory.join("daemon.log"))?;
      actor_command(&directory, "capture")?
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
    })();
    match spawn {
      Ok(actor) => Ok(Self {
        directory,
        actor,
        processes: Vec::new(),
      }),
      Err(error) => {
        let _ = fs::remove_dir_all(directory);
        Err(error)
      }
    }
  }

  fn log(&self) -> String {
    fs::read_to_string(self.directory.join("daemon.log")).unwrap_or_default()
  }

  fn remember_processes(&mut self, role: &str) -> TestResult {
    let (shell, job) = read_processes(&self.directory, role)?;
    assert_eq!(shell.parent_pid, self.actor.id());
    assert_eq!(job.parent_pid, shell.identity.pid);
    self.processes.push((shell, job));
    Ok(())
  }

  fn assert_processes_still_running(&self) -> TestResult {
    for (shell, job) in &self.processes {
      for old in [shell, job] {
        let active = inspect(old.identity.pid)?;
        assert_eq!(active.identity, old.identity);
        assert_eq!(active.parent_pid, old.parent_pid);
      }
    }
    Ok(())
  }

  async fn finish(&mut self) -> TestResult {
    loop {
      if let Some(status) = self.actor.try_wait()? {
        assert!(status.success(), "{}", self.log());
        assert!(
          self
            .processes
            .iter()
            .all(|(shell, job)| { [shell, job].iter().all(|old| !same_process(old)) })
        );
        return Ok(());
      }
      sleep(Duration::from_millis(10)).await;
    }
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    for role in ["left", "right"] {
      if let Ok((shell, job)) = read_processes(&self.directory, role)
        && shell.parent_pid == self.actor.id()
      {
        self.processes.push((shell, job));
      }
    }
    for (shell, job) in &self.processes {
      if same_process(shell)
        && shell.identity.pid == shell.process_group
        && let Ok(pid) = i32::try_from(shell.identity.pid)
      {
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
      }
      if same_process(job)
        && let Ok(pid) = i32::try_from(job.identity.pid)
      {
        let _ = nix::sys::signal::kill(Pid::from_raw(pid), Signal::SIGKILL);
      }
    }
    if self.actor.try_wait().ok().flatten().is_none() {
      let _ = self.actor.kill();
      let _ = self.actor.wait();
    }
    let _ = fs::remove_dir_all(&self.directory);
  }
}

fn same_process(old: &ProcessInfo) -> bool {
  inspect(old.identity.pid).is_ok_and(|active| active.identity == old.identity)
}

fn read_processes(directory: &Path, role: &str) -> TestResult<(ProcessInfo, ProcessInfo)> {
  let text = fs::read_to_string(directory.join(format!("{role}.pids")))?;
  let mut pids = text.split_ascii_whitespace();
  Ok((
    inspect(pids.next().ok_or("missing shell PID")?.parse()?)?,
    inspect(pids.next().ok_or("missing shell job PID")?.parse()?)?,
  ))
}

fn inspect(pid: u32) -> TestResult<ProcessInfo> {
  Ok(Inspector::new(pid)?.inspect(None)?.shell)
}
