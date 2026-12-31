//! Run the actual daemon lifecycle with an isolated workspace, a
//! failing test successor, and the production `ctmuxd.exe` as the successor.
//! Pass --wsl explicitly to exercise Local WSL on a machine with a distro.
//! Use --no-workspace for test volumes without SQLite locking, e.g. WSL shares.
use super::support::message;
use ctl_core::executable::PreparedExecutable;
use ctmux_ipc::{
  Stream, connect_existing_daemon,
  lifecycle::{Client, PreparedHotreload},
};
use ctmux_proto::{
  ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, ServerMessage, TerminalSize,
  write_frame,
};
use std::{
  io::{self, Read as _, Write as _},
  path::{Path, PathBuf},
  process::{Command, Stdio},
  time::Duration,
};
use tokio::time::{sleep, timeout};

pub(super) fn main() {
  match std::env::args().nth(1).as_deref() {
    Some("--component-info") => {
      let info = ctl_core::embedded_component_info!("ctmuxd", &ctmux_ipc::COMPONENT_CONTRACTS);
      println!("{}", serde_json::to_string(&info).unwrap());
    }
    Some(ctmux_pty_host::HOST_ARGUMENT) => {
      let home = std::env::temp_dir();
      std::fs::File::create_new(home.join("host-started")).unwrap();
      ctmux_pty_host::serve().unwrap();
      std::fs::File::create_new(home.join("host-stopped")).unwrap();
    }
    Some("--internal-handoff") => fail_at_bind(),
    Some("--serve") => {
      let config = ctmuxd::DaemonConfig {
        socket_path: endpoint(),
        startup_idle_timeout: Duration::from_secs(60),
        ..Default::default()
      };
      if workspace_enabled() {
        runtime()
          .block_on(ctmuxd::run_with_workspace(config))
          .unwrap();
      } else {
        runtime().block_on(ctmuxd::run_standalone(config)).unwrap();
      }
    }
    Some("--driver") => runtime().block_on(async {
      timeout(Duration::from_secs(150), exercise())
        .await
        .expect("Windows handoff timed out");
    }),
    Some("--list" | "--ignored") => (),
    _ => isolated_driver(),
  }
}

fn runtime() -> tokio::runtime::Runtime {
  tokio::runtime::Builder::new_multi_thread()
    .worker_threads(2)
    .enable_all()
    .build()
    .unwrap()
}

fn isolated_driver() {
  let home = std::env::temp_dir().join(format!("ctmux-handoff-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir(&home).unwrap();
  let mut command = Command::new(std::env::current_exe().unwrap());
  command
    .arg("--driver")
    .env("HOME", &home)
    .env("USERPROFILE", &home)
    .env("TMP", &home)
    .env("TEMP", &home)
    .env("CTL_DATA_DIR", home.join("data"))
    .env("CTL_CONFIG_DIR", home.join("config"))
    .env("CTL_LOG_LEVEL", "error")
    .env("CTMUX_RUNTIME_DIR", home.join("runtime"))
    .env(
      "CTMUX_TEST_WORKSPACE",
      if std::env::args().any(|arg| arg == "--no-workspace") {
        "no"
      } else {
        "yes"
      },
    )
    .env(
      "CTMUX_TEST_WSL",
      if std::env::args().any(|arg| arg == "--wsl") {
        "yes"
      } else {
        "no"
      },
    );
  // Own the process tree even if an assertion fires after the original
  // daemon has exited and the successor has taken over.
  let mut job = ctl_core::process::spawn_background_std_job(command).unwrap();
  let deadline = std::time::Instant::now() + Duration::from_secs(180);
  let passed = loop {
    if let Some(status) = job.inner_mut().try_wait().unwrap() {
      break status.success();
    }
    if std::time::Instant::now() >= deadline {
      break false;
    }
    std::thread::sleep(Duration::from_millis(50));
  };
  if !passed {
    let _ = job.kill();
  }
  job.wait().unwrap();
  drop(job);
  std::fs::remove_dir_all(home).unwrap();
  assert!(passed, "Windows hotreload fixture failed");
}

fn workspace_enabled() -> bool {
  std::env::var("CTMUX_TEST_WORKSPACE").as_deref() == Ok("yes")
}

fn wsl() -> bool {
  std::env::var("CTMUX_TEST_WSL").as_deref() == Ok("yes")
}

fn endpoint() -> PathBuf {
  let home = std::env::temp_dir();
  assert!(
    home
      .file_name()
      .unwrap()
      .to_string_lossy()
      .starts_with("ctmux-handoff-")
  );
  assert_eq!(
    std::env::var_os("CTMUX_RUNTIME_DIR").unwrap(),
    home.join("runtime").as_os_str()
  );
  if wsl() {
    ctmux_ipc::wsl_socket_path()
  } else {
    ctmux_ipc::socket_path()
  }
}

fn fail_at_bind() {
  // Drain the framed header, manifest and compact pane data, then abandon
  // the cut when the original daemon authorizes staging the listeners.
  let mut input = io::stdin().lock();
  let mut frame = || {
    let mut length = [0; 4];
    input.read_exact(&mut length).unwrap();
    let length = u32::from_be_bytes(length) as usize;
    assert!(length <= 64 * 1024 * 1024);
    let mut data = vec![0; length];
    input.read_exact(&mut data).unwrap();
    data
  };
  let _header = frame();
  let manifest: serde_json::Value = serde_json::from_slice(&frame()).unwrap();
  for _ in manifest["panes"].as_array().unwrap() {
    let _state = frame();
  }
  io::stdout().write_all(&[1]).unwrap();
  io::stdout().flush().unwrap();
  let mut bind = [0];
  input.read_exact(&mut bind).unwrap();
  assert_eq!(bind, [2]);
  std::fs::write(std::env::temp_dir().join("reached-bind"), b"ok").unwrap();
}

async fn prepare(client: &Client, path: &Path) -> PreparedHotreload {
  let executable = PreparedExecutable::prepare(path.to_owned(), &[])
    .await
    .unwrap();
  client
    .prepare_hotreload(path.to_owned(), &executable.info, &executable.sha256_hex())
    .await
    .unwrap()
}

async fn exercise() {
  let socket = endpoint();
  let controller = std::env::current_exe().unwrap();
  let real = PathBuf::from(env!("CARGO_BIN_EXE_ctmuxd"));
  let real = if real.is_file() {
    real
  } else {
    // An MSVC cross-build records the build machine's path in the binary.
    controller
      .parent()
      .unwrap()
      .parent()
      .unwrap()
      .join("ctmuxd.exe")
  };
  let mut daemon = Command::new(&controller)
    .arg("--serve")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .spawn()
    .unwrap();
  let client = Client::new(socket.clone());
  let start = loop {
    if let Ok(status) = client.inspect_hotreload().await {
      break status;
    }
    assert!(daemon.try_wait().unwrap().is_none());
    sleep(Duration::from_millis(50)).await;
  };
  assert!(start.supported);
  assert_eq!(start.pid, daemon.id());
  assert_legacy_status(&socket).await;
  let mut session = Console::create(&socket, "windows-handoff").await;
  session.initialize().await;
  eprintln!("initial terminal ready on PID {}", start.pid);
  assert_rollback(&client, &controller, &start, &mut session).await;
  let mut previous = start.pid;
  let mut extra = None;
  for generation in 1..=2 {
    let prepared = prepare(&client, &real).await;
    eprintln!("activating generation {generation}");
    let receipt = prepared.activate().await.unwrap();
    assert_eq!(receipt.previous_pid, previous);
    assert_ne!(receipt.pid, previous);
    assert_eq!(receipt.instance_id, start.instance_id);
    assert_eq!(receipt.generation, generation);
    if generation == 1 {
      assert!(daemon.wait().unwrap().success());
    }
    eprintln!("generation {generation} confirmed on PID {}", receipt.pid);
    session.resume(&socket).await;
    session
      .resize(100 + u16::try_from(generation).unwrap())
      .await;
    let command = if wsl() {
      format!("echo g{generation}-$ctvar\r")
    } else {
      format!("echo g{generation}-%ctvar%\r")
    };
    session
      .until(&command, &format!("g{generation}-alive"))
      .await;
    eprintln!(
      "generation {generation}, resumed input and output on PID {}",
      receipt.pid
    );
    if wsl() {
      session
        .check_cwd(if generation == 1 { "/tmp" } else { "/" })
        .await;
    }
    // The successor must also be able to create a fresh console on the
    // original host. Carry both live panes across the second handoff.
    if generation == 1 {
      let mut second = Console::create(&socket, "new-after-handoff").await;
      second.initialize().await;
      extra = Some(second);
    }
    previous = receipt.pid;
  }
  assert_legacy_status(&socket).await;
  let home = std::env::temp_dir();
  assert!(home.join("host-started").exists());
  assert!(!home.join("host-stopped").exists());
  let mut second = extra.unwrap();
  second.resume(&socket).await;
  assert_exit(second).await;
  assert_exit(session).await;
  while client.inspect_hotreload().await.is_ok() {
    sleep(Duration::from_millis(100)).await;
  }
  timeout(Duration::from_secs(10), async {
    while !home.join("host-stopped").exists() {
      sleep(Duration::from_millis(50)).await;
    }
  })
  .await
  .expect("the host outlived the last controller");
  eprintln!("drained final output and exit code 37, original host shut down");
}

async fn assert_legacy_status(socket: &Path) {
  use ctl_core::protocol::ProtocolOffer;
  use ctmux_ipc::{
    LOCAL_CONTROL_CONTRACT_V1_1_4 as OLD, LocalControlClientMessage as Request,
    LocalControlServerMessage as Reply, control_socket_path, read_local_control_frame as read,
    write_local_control_frame as write,
  };
  let control = control_socket_path(socket).unwrap();
  let mut stream = connect_existing_daemon(&control).await.unwrap();
  write(
    &mut stream,
    &Request::Handshake {
      protocol: ProtocolOffer::new(4, OLD, &[OLD]),
    },
  )
  .await
  .unwrap();
  assert!(matches!(
    read(&mut stream).await.unwrap(),
    Some(Reply::HandshakeAccepted {
      protocol_version: OLD,
      ..
    })
  ));
  write(&mut stream, &Request::InspectHotreload)
    .await
    .unwrap();
  let Some(Reply::HotreloadStatus { status }) = read(&mut stream).await.unwrap() else {
    panic!("missing legacy status");
  };
  assert!(!status.supported && status.last_outcome.is_none() && !status.recovery_allowed);
}

async fn assert_rollback(
  client: &Client,
  controller: &Path,
  start: &ctmux_ipc::HotreloadStatus,
  session: &mut Console,
) {
  let rejected = prepare(client, controller)
    .await
    .activate()
    .await
    .unwrap_err();
  assert_eq!(rejected.code(), "ctmuxd_hotreload_failed", "{rejected}");
  assert!(std::env::temp_dir().join("reached-bind").exists());
  let unchanged = client.inspect_hotreload().await.unwrap();
  assert_eq!(start.pid, unchanged.pid);
  assert_eq!(start.generation, unchanged.generation);
  assert_eq!(unchanged.recovery_allowed, workspace_enabled());
  session.resume(&endpoint()).await;
  session
    .until(
      if wsl() {
        "echo retry-$ctvar\r"
      } else {
        "echo retry-%ctvar%\r"
      },
      "retry-alive",
    )
    .await;
  eprintln!("rollback resumed the original terminal");
}

async fn assert_exit(mut session: Console) {
  let exit = if wsl() {
    "echo end-$ctvar; exit 37\r"
  } else {
    "echo end-%ctvar%& exit /b 37\r"
  };
  session.send(exit).await;
  let mut tail = vec![];
  loop {
    match message(&mut session.stream).await {
      ServerMessage::Output { data, .. } => tail.extend(data),
      ServerMessage::SessionEnded { exit_code, .. } => {
        assert_eq!(exit_code, Some(37));
        assert!(String::from_utf8_lossy(&tail).contains("end-alive"));
        break;
      }
      _ => (),
    }
  }
}

fn size() -> TerminalSize {
  TerminalSize {
    columns: 80,
    rows: 24,
    ..Default::default()
  }
}

async fn connect(socket: &Path) -> Stream {
  let mut stream = connect_existing_daemon(socket).await.unwrap();
  write_frame(
    &mut stream,
    &ClientMessage::Handshake {
      protocol: ctmux_proto::protocol_offer(),
      client_name: "hotreload".into(),
      client_version: "1".into(),
    },
  )
  .await
  .unwrap();
  assert!(matches!(
    message(&mut stream).await,
    ServerMessage::HandshakeAccepted { .. }
  ));
  stream
}

struct Console {
  stream: Stream,
  session: String,
  token: String,
  sequence: u64,
}

impl Console {
  async fn create(socket: &Path, name: &str) -> Self {
    let mut stream = connect(socket).await;
    let command = if wsl() {
      CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec!["-i".into()],
      }
    } else {
      CommandSpec {
        program: "cmd.exe".into(),
        arguments: vec!["/d".into(), "/q".into()],
      }
    };
    write_frame(
      &mut stream,
      &ClientMessage::CreateSession {
        name: Some(name.into()),
        command: Some(command),
        working_directory: None,
        terminal_size: size(),
      },
    )
    .await
    .unwrap();
    let ServerMessage::SessionCreated { session } = message(&mut stream).await else {
      panic!("session missing")
    };
    let mut stream = connect(socket).await;
    write_frame(
      &mut stream,
      &ClientMessage::AttachSession {
        session: session.session_id.clone(),
        resume_from: None,
        terminal_size: size(),
        request_input_lease: true,
        request_layout_lease: true,
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await
    .unwrap();
    let ServerMessage::Attached {
      attachment_token,
      replay_from,
      checkpoint,
      ..
    } = message(&mut stream).await
    else {
      panic!("attachment missing")
    };
    let sequence = checkpoint.map_or(replay_from, |state| state.sequence);
    write_frame(
      &mut stream,
      &ClientMessage::PresentationApplied { sequence },
    )
    .await
    .unwrap();
    Self {
      stream,
      session: session.session_id,
      token: attachment_token,
      sequence,
    }
  }

  async fn initialize(&mut self) {
    let first = if wsl() {
      "ctvar=alive; echo first-$ctvar\r"
    } else {
      "set ctvar=alive\recho first-%ctvar%\r"
    };
    self.until(first, "first-alive").await;
  }

  async fn check_cwd(&mut self, cwd: &str) {
    self
      .until(&format!("cd {cwd} && echo moved-$ctvar\r"), "moved-alive")
      .await;
    timeout(Duration::from_secs(10), async {
      loop {
        let mut stream = connect(&endpoint()).await;
        write_frame(
          &mut stream,
          &ClientMessage::GetShellState {
            session: self.session.clone(),
          },
        )
        .await
        .unwrap();
        let ServerMessage::ShellStateResponse { shell_state, .. } = message(&mut stream).await
        else {
          panic!("shell state missing");
        };
        if shell_state.cwd.as_deref() == Some(cwd) {
          assert_eq!(
            shell_state.cwd_source,
            Some(ctmux_proto::CwdSource::Process)
          );
          eprintln!("WSL observer reported {cwd}");
          break;
        }
        sleep(Duration::from_millis(100)).await;
      }
    })
    .await
    .expect("WSL current directory stopped updating");
  }

  async fn resume(&mut self, socket: &Path) {
    self.stream = connect(socket).await;
    write_frame(
      &mut self.stream,
      &ClientMessage::ResumeAttachment {
        session: self.session.clone(),
        attachment_token: self.token.clone(),
        resume_from: Some(self.sequence),
        terminal_size: size(),
        request_command_line: false,
        request_running_command: false,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await
    .unwrap();
    let ServerMessage::Attached {
      attachment_token,
      replay_from,
      next_sequence,
      checkpoint,
      input_lease,
      layout_lease,
      history_gap,
      ..
    } = message(&mut self.stream).await
    else {
      panic!("unable to resume")
    };
    assert_eq!(attachment_token, self.token);
    assert!(!history_gap && input_lease.owned_by_client && layout_lease.owned_by_client);
    // A geometry checkpoint can include bytes emitted after the previous
    // client applied its last frame. Raw replay starts at the checkpoint.
    if let Some(checkpoint) = checkpoint {
      assert!(checkpoint.is_supported());
      assert_eq!(checkpoint.sequence, replay_from);
      assert!((self.sequence..=next_sequence).contains(&replay_from));
      self.sequence = replay_from;
      self.acknowledge().await;
    } else {
      assert_eq!(replay_from, self.sequence);
    }
  }

  async fn send(&mut self, text: &str) {
    write_frame(
      &mut self.stream,
      &ClientMessage::Input {
        data: text.as_bytes().to_vec(),
      },
    )
    .await
    .unwrap();
  }

  async fn acknowledge(&mut self) {
    write_frame(
      &mut self.stream,
      &ClientMessage::PresentationApplied {
        sequence: self.sequence,
      },
    )
    .await
    .unwrap();
  }

  async fn next_update(&mut self) -> (Option<TerminalSize>, Vec<u8>) {
    loop {
      let change = match message(&mut self.stream).await {
        ServerMessage::Checkpoint { checkpoint, .. } => {
          assert!(checkpoint.sequence >= self.sequence);
          self.sequence = checkpoint.sequence;
          (Some(checkpoint.terminal_size), Vec::new())
        }
        ServerMessage::Output {
          sequence_start,
          sequence_end,
          data,
        } => {
          assert_eq!(self.sequence, sequence_start);
          self.sequence = sequence_end;
          (None, data)
        }
        ServerMessage::SessionEnded { .. } => panic!("shell exited early"),
        _ => continue,
      };
      self.acknowledge().await;
      return change;
    }
  }

  async fn resize(&mut self, columns: u16) {
    let terminal_size = TerminalSize { columns, ..size() };
    write_frame(
      &mut self.stream,
      &ClientMessage::Resize {
        terminal_size: terminal_size.clone(),
      },
    )
    .await
    .unwrap();
    // A resize may replace queued raw bytes with a screen checkpoint.
    // Observe that boundary before sending the marker for this generation.
    while self.next_update().await.0 != Some(terminal_size.clone()) {}
  }

  async fn until(&mut self, text: &str, marker: &str) {
    self.send(text).await;
    let mut output = Vec::new();
    while !String::from_utf8_lossy(&output).contains(marker) {
      output.extend(self.next_update().await.1);
    }
  }
}
