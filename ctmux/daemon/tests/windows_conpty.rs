#![cfg(windows)]

use ctmux_ipc::{
  Stream, connect_existing_daemon, control_socket_path, request_local_daemon_restart,
};
use ctmux_proto::{
  ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, PROTOCOL_VERSION, ServerMessage,
  TerminalSize, history_page_bytes, read_server_frame, write_frame,
};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
  process::{Child, Command},
  time::{Instant, sleep, timeout},
};
use uuid::Uuid;

struct Daemon {
  child: Child,
  socket: PathBuf,
  home: PathBuf,
}
impl Daemon {
  async fn start() -> Self {
    let socket = PathBuf::from(format!(r"\\.\pipe\ctmux-conpty-test-{}", Uuid::new_v4()));
    let home = std::env::temp_dir().join(format!("ctmux-test-home-{}", Uuid::new_v4()));
    std::fs::create_dir(&home).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
      .env("HOME", &home)
      .env("USERPROFILE", &home)
      .env("CTL_DATA_DIR", home.join("data"))
      .env_remove("CTL_LOG_LEVEL")
      .arg("--socket")
      .arg(&socket)
      .arg("--startup-idle-seconds")
      .arg("30")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::inherit())
      .kill_on_drop(true)
      .spawn()
      .unwrap();
    let daemon = Self {
      child,
      socket,
      home,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
      if connect_existing_daemon(&daemon.socket).await.is_ok() {
        break;
      }
      assert!(Instant::now() < deadline, "daemon never opened its pipe");
      sleep(Duration::from_millis(25)).await;
    }
    daemon
  }
  async fn connect(&self) -> Stream {
    let mut stream = connect_existing_daemon(&self.socket).await.unwrap();
    write_frame(
      &mut stream,
      &ClientMessage::Handshake {
        protocol: ctmux_proto::protocol_offer(),
        client_name: "windows-test".into(),
        client_version: "test".into(),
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
  async fn create(&self) -> String {
    let mut stream = self.connect().await;
    write_frame(
      &mut stream,
      &ClientMessage::CreateSession {
        name: Some("console".into()),
        command: Some(CommandSpec {
          program: "cmd.exe".into(),
          arguments: vec!["/D".into(), "/Q".into()],
        }),
        working_directory: None,
        terminal_size: size(),
      },
    )
    .await
    .unwrap();
    let ServerMessage::SessionCreated { session } = message(&mut stream).await else {
      panic!("session not created")
    };
    session.session_id
  }
  async fn attach(&self, session: &str) -> (Stream, String) {
    let mut stream = self.connect().await;
    write_frame(
      &mut stream,
      &ClientMessage::AttachSession {
        session: session.into(),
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
    let token = attached(&mut stream).await;
    (stream, token)
  }
  async fn wait(mut self) {
    let status = timeout(Duration::from_secs(15), self.child.wait())
      .await
      .expect("daemon did not exit")
      .unwrap();
    assert!(status.success());
    std::fs::remove_dir_all(&self.home).unwrap();
  }
}
fn size() -> TerminalSize {
  TerminalSize {
    columns: 80,
    rows: 24,
    pixel_width: 0,
    pixel_height: 0,
  }
}
async fn message(stream: &mut Stream) -> ServerMessage {
  loop {
    let message = timeout(
      Duration::from_secs(15),
      read_server_frame(stream, PROTOCOL_VERSION),
    )
    .await
    .expect("protocol timed out")
    .unwrap()
    .expect("unexpected EOF");
    assert!(
      !matches!(message, ServerMessage::Error { .. }),
      "{message:?}"
    );
    match &message {
      ServerMessage::Attached {
        history_manifest: Some(manifest),
        ..
      }
      | ServerMessage::Checkpoint {
        history_manifest: Some(manifest),
        ..
      } if manifest.total_bytes > 0 => {
        write_frame(
          stream,
          &ClientMessage::HistoryRequest {
            snapshot_id: manifest.snapshot_id.clone(),
            offset: 0,
            max_bytes: history_page_bytes(PROTOCOL_VERSION) as u64,
          },
        )
        .await
        .unwrap();
      }
      ServerMessage::HistoryPage {
        snapshot_id,
        next_offset,
        ..
      } => {
        if let Some(offset) = next_offset {
          write_frame(
            stream,
            &ClientMessage::HistoryRequest {
              snapshot_id: snapshot_id.clone(),
              offset: *offset,
              max_bytes: history_page_bytes(PROTOCOL_VERSION) as u64,
            },
          )
          .await
          .unwrap();
        }
        continue;
      }
      _ => {}
    }
    return message;
  }
}
async fn attached(stream: &mut Stream) -> String {
  let ServerMessage::Attached {
    attachment_token,
    checkpoint,
    ..
  } = message(stream).await
  else {
    panic!("not attached")
  };
  if let Some(checkpoint) = checkpoint {
    write_frame(
      stream,
      &ClientMessage::PresentationApplied {
        sequence: checkpoint.sequence,
      },
    )
    .await
    .unwrap();
  }
  attachment_token
}
async fn input(stream: &mut Stream, command: &str) {
  write_frame(
    stream,
    &ClientMessage::Input {
      data: command.as_bytes().to_vec(),
    },
  )
  .await
  .unwrap();
}
async fn output_until(stream: &mut Stream, marker: &str) -> u64 {
  let deadline = Instant::now() + Duration::from_secs(15);
  let mut output = Vec::new();
  loop {
    assert!(
      Instant::now() < deadline,
      "output marker missing: {output:?}"
    );
    match message(stream).await {
      ServerMessage::Output {
        data, sequence_end, ..
      } => {
        eprintln!("ConPTY output: {:?}", String::from_utf8_lossy(&data));
        output.extend(data);
        write_frame(
          stream,
          &ClientMessage::PresentationApplied {
            sequence: sequence_end,
          },
        )
        .await
        .unwrap();
        if String::from_utf8_lossy(&output).contains(marker) {
          return sequence_end;
        }
      }
      ServerMessage::Checkpoint { checkpoint, .. } => {
        write_frame(
          stream,
          &ClientMessage::PresentationApplied {
            sequence: checkpoint.sequence,
          },
        )
        .await
        .unwrap();
      }
      ServerMessage::SessionEnded { .. } => panic!("session ended before marker: {output:?}"),
      _ => {}
    }
  }
}

// Final-output fixtures must fit within one presentation window and stay below
// the checkpoint threshold. The daemon may already have closed its receive
// side, so drain without acknowledgements and require the final SessionEnded.
async fn assert_final_output(stream: &mut Stream, marker: &str, expected_exit_code: u32) {
  let deadline = Instant::now() + Duration::from_secs(15);
  let mut output = Vec::new();
  let mut marker_seen = false;
  loop {
    assert!(Instant::now() < deadline, "session did not end: {output:?}");
    match message(stream).await {
      ServerMessage::Output { data, .. } => output.extend(data),
      ServerMessage::Checkpoint { checkpoint, .. } => output = checkpoint.payload,
      ServerMessage::SessionEnded { exit_code, .. } => {
        assert!(marker_seen, "final output marker missing: {output:?}");
        assert_eq!(exit_code, Some(expected_exit_code));
        return;
      }
      _ => {}
    }
    marker_seen |= String::from_utf8_lossy(&output).contains(marker);
  }
}

#[tokio::test]
async fn conpty_survives_disconnect_resizes_and_drains_exit_output() {
  let daemon = Daemon::start().await;
  let session = daemon.create().await;
  let (mut first, token) = daemon.attach(&session).await;
  input(&mut first, "echo BEFORE_DISCONNECT\r").await;
  let sequence = output_until(&mut first, "BEFORE_DISCONNECT").await;
  drop(first);
  let mut resumed = daemon.connect().await;
  write_frame(
    &mut resumed,
    &ClientMessage::ResumeAttachment {
      session,
      attachment_token: token,
      resume_from: Some(sequence),
      terminal_size: size(),
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await
  .unwrap();
  attached(&mut resumed).await;
  let resized = TerminalSize {
    columns: 100,
    rows: 30,
    ..size()
  };
  write_frame(
    &mut resumed,
    &ClientMessage::Resize {
      terminal_size: resized,
    },
  )
  .await
  .unwrap();
  input(&mut resumed, "echo AFTER_RESUME\r").await;
  output_until(&mut resumed, "AFTER_RESUME").await;
  input(&mut resumed, "echo FINAL_TAIL& exit /b 7\r").await;
  assert_final_output(&mut resumed, "FINAL_TAIL", 7).await;
  drop(resumed);
  daemon.wait().await;
}

#[tokio::test]
async fn local_restart_closes_conpty_and_releases_both_endpoints() {
  let daemon = Daemon::start().await;
  let session = daemon.create().await;
  let (mut stream, _) = daemon.attach(&session).await;
  input(&mut stream, "echo READY_FOR_RESTART\r").await;
  output_until(&mut stream, "READY_FOR_RESTART").await;
  let control = control_socket_path(&daemon.socket).unwrap();
  let connection = connect_existing_daemon(&control).await.unwrap();
  let count = timeout(
    Duration::from_secs(15),
    request_local_daemon_restart(connection),
  )
  .await
  .expect("restart timed out")
  .unwrap();
  assert_eq!(count, 1);
  drop(stream);
  let socket = daemon.socket.clone();
  daemon.wait().await;
  assert!(connect_existing_daemon(&socket).await.is_err());
  assert!(connect_existing_daemon(&control).await.is_err());
}
