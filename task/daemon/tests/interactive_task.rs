use std::{
  io,
  path::{Path, PathBuf},
  process::Stdio,
  sync::OnceLock,
  time::Duration,
};

use ctl_task_proto::{
  ClientMessage, DesiredState, ExecutionMode, RunState, ServerMessage, TaskDefinition, TaskInfo,
};
use ctmux_ipc::{LocalControlClientMessage, LocalControlServerMessage, ManagedOperation};
#[cfg(windows)]
use interprocess::{
  ConnectWaitMode,
  local_socket::{ConnectOptions, GenericFilePath, ToFsName},
};
use tokio::{
  process::{Child, Command},
  sync::{Mutex, MutexGuard},
  time::{Instant, sleep, timeout},
};
use uuid::Uuid;

#[path = "interactive_task/ctmux_fixture.rs"]
mod ctmux_fixture;
use ctmux_fixture::CtmuxFixture;

// Each fixture owns real PTYs. Keep their lifetimes isolated through process
// shutdown and pipe cleanup.
static PTY_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct Fixture {
  task_socket: PathBuf,
  ctmux_socket: PathBuf,
  taskd: Child,
  ctmuxd: Option<CtmuxFixture>,
  keepalive: Option<ctmux_ipc::Stream>,
  root: FixtureDirectory,
  #[cfg(unix)]
  socket_root: FixtureDirectory,
  _pty_guard: MutexGuard<'static, ()>,
}

struct FixtureDirectory(PathBuf);

impl FixtureDirectory {
  fn create(path: PathBuf) -> Self {
    std::fs::create_dir_all(&path).unwrap();
    Self(path)
  }
}

impl Drop for FixtureDirectory {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

impl Fixture {
  async fn start() -> Self {
    let pty_guard = PTY_TEST_LOCK.get_or_init(|| Mutex::new(())).lock().await;
    let id = Uuid::new_v4().simple().to_string();
    let root = FixtureDirectory::create(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/task-pty")
        .join(&id),
    );
    // Unix socket addresses have a short platform limit. Keep them independent of the checkout path.
    #[cfg(unix)]
    let socket_root = FixtureDirectory::create(Path::new("/tmp").join(format!("task-pty-{id}")));
    #[cfg(unix)]
    let (task_socket, ctmux_socket) = (socket_root.0.join("task/s"), socket_root.0.join("ctmux/s"));
    #[cfg(windows)]
    let (task_socket, ctmux_socket) = (
      PathBuf::from(format!(r"\\.\pipe\task-pty-{id}")),
      PathBuf::from(format!(r"\\.\pipe\ctmux-task-pty-{id}")),
    );
    let ctmuxd = CtmuxFixture::spawn(&ctmux_socket, &root.0.join("ctmux-data"));
    let keepalive = connect_ctmux(&ctmux_socket).await;
    let taskd = launch_taskd(&root.0, &task_socket, &ctmux_socket).await;
    Self {
      _pty_guard: pty_guard,
      #[cfg(unix)]
      socket_root,
      root,
      task_socket,
      ctmux_socket,
      taskd,
      ctmuxd: Some(ctmuxd),
      keepalive: Some(keepalive),
    }
  }

  async fn request(&self, request: ClientMessage) -> ServerMessage {
    timeout(Duration::from_secs(20), async {
      let mut stream = connect_fixture_socket(&self.task_socket).await.unwrap();
      ctl_task_proto::write_frame(
        &mut stream,
        &ClientMessage::Handshake {
          protocol: ctl_task_proto::protocol_offer(),
          client_name: "interactive-test".into(),
        },
      )
      .await
      .unwrap();
      assert!(matches!(
        ctl_task_proto::read_frame(&mut stream).await.unwrap(),
        Some(ServerMessage::HandshakeAccepted { .. })
      ));
      ctl_task_proto::write_frame(&mut stream, &request)
        .await
        .unwrap();
      ctl_task_proto::read_frame(&mut stream)
        .await
        .unwrap()
        .unwrap()
    })
    .await
    .expect("task request timed out")
  }

  async fn create(&self) -> TaskInfo {
    let response = self
      .request(ClientMessage::CreateTask {
        definition: TaskDefinition {
          name: "shell".into(),
          program: if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }.into(),
          arguments: if cfg!(windows) {
            vec!["/D".into(), "/Q".into()]
          } else {
            vec![]
          },
          working_directory: Some(self.root.0.to_string_lossy().into_owned()),
          execution_mode: ExecutionMode::Interactive,
        },
      })
      .await;
    let ServerMessage::TaskCreated { task } = response else {
      panic!("{response:?}")
    };
    task
  }

  async fn status_request(&self, request: ClientMessage) -> TaskInfo {
    let response = self.request(request).await;
    let ServerMessage::TaskStatus { task } = response else {
      panic!("{response:?}")
    };
    task
  }

  async fn wait_for(&self, predicate: impl Fn(&TaskInfo) -> bool) -> TaskInfo {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
      let task = self
        .status_request(ClientMessage::ShowTask {
          task: "shell".into(),
        })
        .await;
      if predicate(&task) {
        return task;
      }
      assert!(Instant::now() < deadline, "task did not converge: {task:?}");
      sleep(Duration::from_millis(25)).await;
    }
  }

  async fn relaunch_taskd(&mut self) {
    self.taskd = launch_taskd(&self.root.0, &self.task_socket, &self.ctmux_socket).await;
  }

  async fn stop_taskd(&mut self) {
    timeout(Duration::from_secs(15), self.taskd.kill())
      .await
      .expect("fixture task daemon did not stop")
      .unwrap();
  }

  async fn stop_ctmux(&mut self) {
    if let Some(mut daemon) = self.ctmuxd.take() {
      if !daemon.is_finished() {
        let control = ctmux_ipc::control_socket_path(&self.ctmux_socket).unwrap();
        timeout(Duration::from_secs(15), async {
          let stream = connect_fixture_socket(&control).await.unwrap();
          ctmux_ipc::request_local_daemon_restart(stream)
            .await
            .unwrap();
        })
        .await
        .expect("fixture ctmuxd did not acknowledge the restart request");
      }
      self.keepalive.take();
      daemon.wait().await;
    }
  }

  async fn close(mut self) {
    self.stop_taskd().await;
    self.stop_ctmux().await;
    std::fs::remove_dir_all(&self.root.0).unwrap();
    #[cfg(unix)]
    std::fs::remove_dir_all(&self.socket_root.0).unwrap();
  }
}

async fn connect_fixture_socket(path: &Path) -> io::Result<ctmux_ipc::Stream> {
  #[cfg(unix)]
  return tokio::net::UnixStream::connect(path).await;
  #[cfg(windows)]
  // A busy pipe otherwise leaves a blocking Windows wait alive after the test times out.
  ConnectOptions::new()
    .name(path.to_fs_name::<GenericFilePath>()?)
    .wait_mode(ConnectWaitMode::Timeout(Duration::from_secs(2)))
    .connect_tokio()
    .await
}

async fn connect_ctmux(socket: &Path) -> ctmux_ipc::Stream {
  timeout(Duration::from_secs(10), async {
    loop {
      if let Ok(mut stream) = connect_fixture_socket(socket).await {
        // A replacement's pipe can connect before it can serve a handshake.
        // Readiness requires a protocol response, not just an open transport.
        let handshake = async {
          ctmux_proto::write_frame(
            &mut stream,
            &ctmux_proto::ClientMessage::Handshake {
              protocol: ctmux_proto::protocol_offer(),
              client_name: "task-test".into(),
              client_version: "test".into(),
            },
          )
          .await?;
          ctmux_proto::read_frame::<_, ctmux_proto::ServerMessage>(&mut stream).await
        }
        .await;
        match handshake {
          Ok(Some(ctmux_proto::ServerMessage::HandshakeAccepted { .. })) => return stream,
          Ok(None) | Err(ctmux_proto::CodecError::Io(_)) => {}
          other => panic!("unexpected ctmuxd readiness response: {other:?}"),
        }
      }
      sleep(Duration::from_millis(25)).await;
    }
  })
  .await
  .expect("ctmuxd did not complete its readiness handshake within 10 seconds")
}

async fn launch_taskd(root: &Path, socket: &Path, ctmux: &Path) -> Child {
  let child = Command::new(env!("CARGO_BIN_EXE_ctl-taskd"))
    .arg("--socket")
    .arg(socket)
    .arg("--data-directory")
    .arg(root.join("data"))
    .arg("--ctmux-socket")
    .arg(ctmux)
    .env("CTL_DATA_DIR", root.join("task-data"))
    .kill_on_drop(true)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::inherit())
    .spawn()
    .unwrap();
  let deadline = Instant::now() + Duration::from_secs(10);
  loop {
    if connect_fixture_socket(socket).await.is_ok() {
      return child;
    }
    assert!(Instant::now() < deadline, "ctl-taskd did not start");
    sleep(Duration::from_millis(25)).await;
  }
}

fn session_id(task: &TaskInfo) -> &str {
  task
    .active_run
    .as_ref()
    .unwrap()
    .interactive
    .as_ref()
    .unwrap()
    .session_id
    .as_deref()
    .unwrap()
}

async fn managed(
  fixture: &Fixture,
  task: &TaskInfo,
  operation: ManagedOperation,
) -> LocalControlServerMessage {
  let run = task.active_run.as_ref().or(task.last_run.as_ref()).unwrap();
  let backend = run.interactive.as_ref().unwrap();
  let control = ctmux_ipc::control_socket_path(&fixture.ctmux_socket).unwrap();
  timeout(Duration::from_secs(15), async {
    let mut stream = connect_fixture_socket(&control).await.unwrap();
    ctmux_ipc::local_control_handshake(&mut stream)
      .await
      .unwrap();
    ctmux_ipc::write_local_control_frame(
      &mut stream,
      &LocalControlClientMessage::ManageSession {
        expected_instance: if matches!(operation, ManagedOperation::Status) {
          None
        } else {
          Some(backend.instance_id.clone())
        },
        task_id: task.task_id.clone(),
        run_id: run.run_id.clone(),
        operation,
      },
    )
    .await
    .unwrap();
    ctmux_ipc::read_local_control_frame(&mut stream).await
  })
  .await
  .expect("fixture ctmuxd managed session request timed out")
  .unwrap()
  .unwrap()
}

async fn ctmux_message(stream: &mut ctmux_ipc::Stream) -> ctmux_proto::ServerMessage {
  timeout(
    Duration::from_secs(15),
    ctmux_proto::read_server_frame(stream, ctmux_proto::PROTOCOL_VERSION),
  )
  .await
  .unwrap()
  .unwrap()
  .unwrap()
}

async fn attach(fixture: &Fixture, session: &str) -> ctmux_ipc::Stream {
  let mut stream = connect_ctmux(&fixture.ctmux_socket).await;
  ctmux_proto::write_frame(
    &mut stream,
    &ctmux_proto::ClientMessage::AttachSession {
      session: session.into(),
      resume_from: None,
      terminal_size: ctmux_proto::TerminalSize::default(),
      request_input_lease: true,
      request_layout_lease: true,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: ctmux_proto::DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await
  .unwrap();
  let ctmux_proto::ServerMessage::Attached { checkpoint, .. } = ctmux_message(&mut stream).await
  else {
    panic!("task session could not be attached");
  };
  if let Some(checkpoint) = checkpoint {
    ctmux_proto::write_frame(
      &mut stream,
      &ctmux_proto::ClientMessage::PresentationApplied {
        sequence: checkpoint.sequence,
      },
    )
    .await
    .unwrap();
  }
  stream
}

async fn input(stream: &mut ctmux_ipc::Stream, command: &str) {
  ctmux_proto::write_frame(
    stream,
    &ctmux_proto::ClientMessage::Input {
      data: command.as_bytes().to_vec(),
    },
  )
  .await
  .unwrap();
}

async fn wait_for_shell(terminal: &mut ctmux_ipc::Stream) {
  // Escape the underscore so the terminal's command echo cannot match the output.
  let command = if cfg!(windows) {
    "echo TASK_IO^_WORKS\r"
  } else {
    "echo TASK_IO\\_WORKS\r"
  };
  timeout(Duration::from_secs(15), async {
    input(terminal, command).await;
    let mut output = Vec::new();
    loop {
      if let ctmux_proto::ServerMessage::Output {
        data, sequence_end, ..
      } = ctmux_message(terminal).await
      {
        output.extend(data);
        ctmux_proto::write_frame(
          terminal,
          &ctmux_proto::ClientMessage::PresentationApplied {
            sequence: sequence_end,
          },
        )
        .await
        .unwrap();
        if String::from_utf8_lossy(&output).contains("TASK_IO_WORKS") {
          return;
        }
      }
    }
  })
  .await
  .expect("fixture shell did not read input and produce output");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interactive_task_recovers_the_same_session_and_restarts_explicitly() {
  let mut fixture = Fixture::start().await;
  fixture.create().await;
  let started = fixture
    .status_request(ClientMessage::StartTask {
      task: "shell".into(),
    })
    .await;
  fixture.keepalive.take();
  let original_id = session_id(&started).to_owned();
  let original_run = started.active_run.as_ref().unwrap().run_id.clone();
  let mut terminal = attach(&fixture, &original_id).await;
  wait_for_shell(&mut terminal).await;
  drop(terminal);
  fixture.stop_taskd().await;
  // Simulate a crash after ctmuxd accepted creation but before ctl-taskd saved its reply.
  let path = fixture.root.0.join("data/state.json");
  let mut stored: serde_json::Value =
    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
  stored["tasks"][0]["active_run"]["state"] = "starting".into();
  stored["tasks"][0]["active_run"]["interactive"]["session_id"] = serde_json::Value::Null;
  std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
  fixture.relaunch_taskd().await;
  let recovered = fixture
    .wait_for(|task| {
      task
        .active_run
        .as_ref()
        .is_some_and(|run| run.state == RunState::Running)
    })
    .await;
  assert_eq!(session_id(&recovered), original_id);
  assert_eq!(recovered.active_run.as_ref().unwrap().run_id, original_run);
  assert!(matches!(
    fixture
      .request(ClientMessage::StartTask {
        task: "shell".into()
      })
      .await,
    ServerMessage::Error {
      code: ctl_task_proto::ErrorCode::AlreadyRunning,
      ..
    }
  ));
  assert!(matches!(
    fixture
      .request(ClientMessage::ReadLogs {
        task: "shell".into(),
        after_sequence: None,
        follow: false
      })
      .await,
    ServerMessage::Error {
      code: ctl_task_proto::ErrorCode::UnsupportedExecutionMode,
      ..
    }
  ));
  let restarted = fixture
    .status_request(ClientMessage::RestartTask {
      task: "shell".into(),
    })
    .await;
  assert_ne!(session_id(&restarted), original_id);
  assert_ne!(restarted.active_run.as_ref().unwrap().run_id, original_run);
  assert_eq!(
    restarted.last_run.as_ref().unwrap().state,
    RunState::Stopped
  );
  let stopped = fixture
    .status_request(ClientMessage::StopTask {
      task: "shell".into(),
    })
    .await;
  assert!(stopped.active_run.is_none());
  assert_eq!(stopped.last_run.as_ref().unwrap().state, RunState::Stopped);
  fixture.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctmux_retains_exit_until_taskd_persists_it() {
  let mut fixture = Fixture::start().await;
  fixture.create().await;
  let started = fixture
    .status_request(ClientMessage::StartTask {
      task: "shell".into(),
    })
    .await;
  fixture.keepalive.take();
  let mut terminal = attach(&fixture, session_id(&started)).await;
  wait_for_shell(&mut terminal).await;
  fixture.stop_taskd().await;
  input(
    &mut terminal,
    if cfg!(windows) {
      "exit /b 7\r"
    } else {
      "exit 7\r"
    },
  )
  .await;
  timeout(Duration::from_secs(15), async {
    loop {
      if let ctmux_proto::ServerMessage::SessionEnded { exit_code, .. } =
        ctmux_message(&mut terminal).await
      {
        assert_eq!(exit_code, Some(7));
        return;
      }
    }
  })
  .await
  .expect("fixture shell did not report its exit");
  drop(terminal);
  let status = managed(&fixture, &started, ManagedOperation::Status).await;
  let LocalControlServerMessage::ManagedSession {
    session: Some(session),
    ..
  } = status
  else {
    panic!("lost the unacknowledged exit: {status:?}");
  };
  assert!(!session.running);
  assert_eq!(session.exit_code, Some(7));
  sleep(Duration::from_millis(350)).await;
  assert!(
    !fixture.ctmuxd.as_mut().unwrap().is_finished(),
    "unacknowledged exit must retain ctmuxd"
  );
  fixture.relaunch_taskd().await;
  let finished = fixture
    .wait_for(|task| {
      task.active_run.is_none()
        && task
          .last_run
          .as_ref()
          .is_some_and(|run| run.interactive.as_ref().unwrap().released)
    })
    .await;
  assert_eq!(finished.last_run.as_ref().unwrap().state, RunState::Failed);
  assert_eq!(finished.last_run.as_ref().unwrap().exit_code, Some(7));
  fixture.ctmuxd.take().unwrap().wait().await;
  fixture.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_ctmuxd_fails_the_old_run_without_creating_a_new_one() {
  let mut fixture = Fixture::start().await;
  fixture.create().await;
  let started = fixture
    .status_request(ClientMessage::StartTask {
      task: "shell".into(),
    })
    .await;
  fixture.keepalive.take();
  let mut terminal = attach(&fixture, session_id(&started)).await;
  wait_for_shell(&mut terminal).await;
  drop(terminal);
  fixture.stop_taskd().await;
  fixture.stop_ctmux().await;
  fixture.ctmuxd = Some(CtmuxFixture::spawn(
    &fixture.ctmux_socket,
    &fixture.root.0.join("ctmux-data"),
  ));
  fixture.keepalive = Some(connect_ctmux(&fixture.ctmux_socket).await);
  fixture.relaunch_taskd().await;
  let finished = fixture.wait_for(|task| task.active_run.is_none()).await;
  assert_eq!(finished.desired_state, DesiredState::Stopped);
  assert_eq!(
    finished.last_run.as_ref().unwrap().run_id,
    started.active_run.as_ref().unwrap().run_id
  );
  assert_eq!(finished.last_run.as_ref().unwrap().state, RunState::Failed);
  assert_eq!(finished.last_run.as_ref().unwrap().exit_code, None);
  let stream = fixture.keepalive.as_mut().unwrap();
  ctmux_proto::write_frame(stream, &ctmux_proto::ClientMessage::ListSessions)
    .await
    .unwrap();
  assert!(
    matches!(ctmux_message(stream).await, ctmux_proto::ServerMessage::SessionList { sessions } if sessions.is_empty())
  );
  fixture.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_creation_intent_is_idempotent_and_retired_runs_stay_retired() {
  let mut fixture = Fixture::start().await;
  let mut task = fixture.create().await;
  fixture.stop_taskd().await;
  task.desired_state = DesiredState::Running;
  task.active_run = Some(ctl_task_proto::RunInfo {
    definition: Some(task.definition.clone()),
    run_id: Uuid::new_v4().to_string(),
    state: RunState::Starting,
    started_at_ms: 1,
    ended_at_ms: None,
    exit_code: None,
    interactive: Some(ctl_task_proto::InteractiveRun {
      released: false,
      ctmux_socket: fixture.ctmux_socket.clone(),
      instance_id: String::new(),
      session_id: None,
    }),
  });
  let LocalControlServerMessage::ManagedSession {
    instance_id,
    session: None,
  } = managed(&fixture, &task, ManagedOperation::Status).await
  else {
    panic!("new run must not exist");
  };
  task
    .active_run
    .as_mut()
    .unwrap()
    .interactive
    .as_mut()
    .unwrap()
    .instance_id = instance_id;
  let state = serde_json::json!({"schema_version": 1, "tasks": [task]});
  std::fs::write(
    fixture.root.0.join("data/state.json"),
    serde_json::to_vec(&state).unwrap(),
  )
  .unwrap();
  fixture.relaunch_taskd().await;
  let running = fixture
    .wait_for(|task| {
      task
        .active_run
        .as_ref()
        .is_some_and(|run| run.state == RunState::Running)
    })
    .await;
  assert_eq!(
    running.active_run.as_ref().unwrap().run_id,
    task.active_run.as_ref().unwrap().run_id
  );
  let start = ManagedOperation::Start {
    command: ctmux_proto::CommandSpec {
      program: task.definition.program,
      arguments: task.definition.arguments,
    },
    working_directory: task.definition.working_directory,
  };
  let LocalControlServerMessage::ManagedSession {
    session: Some(retried),
    ..
  } = managed(&fixture, &running, start.clone()).await
  else {
    panic!("retry must return the original session");
  };
  assert_eq!(retried.session_id, session_id(&running));
  assert!(
    matches!(
      managed(&fixture, &running, ManagedOperation::Release).await,
      LocalControlServerMessage::Error { .. }
    ),
    "a running process cannot be released"
  );
  fixture
    .status_request(ClientMessage::StopTask {
      task: "shell".into(),
    })
    .await;
  let stopped = fixture
    .wait_for(|task| {
      task
        .last_run
        .as_ref()
        .is_some_and(|run| run.interactive.as_ref().unwrap().released)
    })
    .await;
  assert!(
    matches!(
      managed(&fixture, &stopped, start).await,
      LocalControlServerMessage::Error { .. }
    ),
    "a delayed create must not resurrect a retired run"
  );
  fixture.close().await;
}
