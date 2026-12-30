#![cfg(any(target_os = "linux", target_os = "macos"))]

use ctl_core::executable::PreparedExecutable;
use ctmux_core::history_archive::{Archive, read_archive};
use ctmux_ipc::{
  HotreloadRequest, HotreloadResult, HotreloadStatus, LocalControlClientMessage,
  LocalControlErrorCode, LocalControlServerMessage, Stream, lifecycle::Client,
  local_control_handshake, read_local_control_frame, write_local_control_frame,
};
use ctmux_process_info::{Inspector, ProcessIdentity, birth_identity};
use ctmux_proto::{
  CONTRACT_V1_0_13, ClientMessage, CommandSpec, DEFAULT_PRESENTATION_WINDOW_BYTES, ErrorCode,
  FloatBounds, PROTOCOL_VERSION, PaneAction, PaneEdit, ServerMessage, SessionInfo, SplitAxis,
  TerminalSize, read_server_frame, write_frame,
};
use nix::{
  sys::signal::{Signal, killpg},
  unistd::Pid,
};
use sha2::{Digest as _, Sha256};
use std::{
  fmt::Write as _,
  fs::{self, DirBuilder, OpenOptions},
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

const RECOVERY_SHELL: &str = r#"
stty -echo -echonl -opost || exit 90
printf '%s\n' "$$" > shell.pid.tmp
mv shell.pid.tmp shell.pid || exit 92
cd recovery-cwd || exit 93
while IFS= read -r line; do
  case "$line" in
    seed)
      for number in 1 2 3 4 5 6 7 8; do printf 'saved-history-%s\r\n' "$number"; done
      ;;
    final) printf 'final-before-restart\r\n' ;;
    repaint) printf '\033[31mdraft\r\033[2Kfinal\033[0m' ;;
    clear) printf '\033[3J\033[2J\033[Hnew visible row' ;;
    *) exit 94 ;;
  esac
done
"#;

const LARGE_HISTORY_SHELL: &str = r#"
stty -echo -echonl -opost || exit 90
printf '%s\n' "$$" > shell.pid.tmp
mv shell.pid.tmp shell.pid || exit 92
while IFS= read -r line; do
  case "$line" in
    seed)
      row=1
      while [ "$row" -le 5500 ]; do
        printf '\033[38;2;140;160;180mretained-row-%04d\033[0m\r\n' "$row"
        row=$((row + 1))
      done
      printf 'bulk-history-ready\r\n'
      ;;
    finish) exit 37 ;;
    *) printf 'original-shell:%s\r\n' "$line" ;;
  esac
done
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

async fn request(socket: &Path, message: &ClientMessage) -> TestResult<ServerMessage> {
  let mut stream = open(socket).await?;
  write_frame(&mut stream, message).await?;
  read_server_frame(&mut stream, PROTOCOL_VERSION)
    .await?
    .ok_or_else(|| "missing response".into())
}

async fn place(socket: &Path, terminal_id: &str, action: PaneAction) -> TestResult {
  let reply = request(
    socket,
    &ClientMessage::EditPane {
      edit: Box::new(PaneEdit {
        terminal_id: terminal_id.into(),
        action,
        source: None,
        destination: None,
      }),
    },
  )
  .await?;
  assert!(
    matches!(reply, ServerMessage::PaneEdited { .. }),
    "{reply:?}"
  );
  Ok(())
}

#[tokio::test]
async fn hotreload_and_cold_recovery_keep_floating_and_detached_members_without_a_grid()
-> TestResult {
  timeout(Duration::from_secs(60), async {
    let mut fixture = Fixture::start()?;
    let dir = fixture.directory.0.clone();
    let socket = dir.join("s");
    let client = Client::new(socket.clone());
    let before = fixture.wait_for_control(&client).await?;
    let size = TerminalSize::default();
    let original = create_session(&socket, &dir, &size, SHELL).await?;
    let shell = fixture.remember_shell().await?;
    let split = request(
      &socket,
      &ClientMessage::SplitTerminal {
        terminal_id: original.terminal_id.clone(),
        axis: SplitAxis::Horizontal,
        command: Some(CommandSpec {
          program: "/bin/sh".into(),
          arguments: vec![
            "-c".into(),
            "printf 'kept-while-detached\\n'; IFS= read -r line".into(),
          ],
        }),
        working_directory: Some(dir.to_string_lossy().into_owned()),
        terminal_size: size,
      },
    )
    .await?;
    let ServerMessage::ViewSnapshot { view } = split else {
      return Err("split failed".into());
    };
    let second = &view.terminals[1].terminal_id;
    place(&socket, second, PaneAction::Detach).await?;
    place(
      &socket,
      &original.terminal_id,
      PaneAction::Float {
        bounds: FloatBounds::default(),
      },
    )
    .await?;
    let session = &original.session_id;
    let saved = loop {
      let snapshot = archive(&socket, session).await?;
      if snapshot.panes[1]
        .rows
        .iter()
        .any(|row| row.text.contains("kept-while-detached"))
      {
        break snapshot;
      }
      sleep(Duration::from_millis(15)).await;
    };
    let layout = saved.info.layout.as_ref().unwrap();
    assert_eq!(layout.floating()[0].terminal_id, original.terminal_id);
    assert_eq!(layout.detached(), std::slice::from_ref(second));
    assert!(layout.tiled().is_none());

    let candidate = dir.join("replacement");
    fs::copy(env!("CARGO_BIN_EXE_ctmuxd"), &candidate)?;
    let expected = PreparedExecutable::prepare(candidate.clone(), &[]).await?;
    let receipt = client
      .prepare_hotreload(candidate, &expected.info, &expected.sha256_hex())
      .await?
      .activate()
      .await?;
    assert_eq!(receipt.pid, before.pid);
    assert_eq!(birth_identity(shell.pid)?, shell);
    let live = archive(&socket, session).await?;
    assert_eq!(live.info.layout, saved.info.layout);
    assert_eq!(live.panes, saved.panes);

    let mut control = Stream::connect(&ctmux_ipc::control_socket_path(&socket)?).await?;
    local_control_handshake(&mut control).await?;
    write_local_control_frame(&mut control, &LocalControlClientMessage::RestartDaemon).await?;
    assert!(matches!(
      read_local_control_frame(&mut control).await?,
      Some(LocalControlServerMessage::RestartAccepted { .. })
    ));
    fixture.wait_for_exit().await?;
    assert!(birth_identity(shell.pid).is_err());
    fixture.child = spawn_daemon(&dir)?;
    fixture.wait_for_control(&client).await?;
    let cold = archive(&socket, session).await?;
    assert_eq!(cold.info.layout, saved.info.layout);
    assert_eq!(cold.panes[1].terminal_id, *second);
    assert!(
      cold.panes[1]
        .rows
        .iter()
        .any(|row| row.text.contains("kept-while-detached"))
    );
    place(&socket, second, PaneAction::Dock).await?;
    let finished = request(
      &socket,
      &ClientMessage::KillSession {
        session: session.clone(),
      },
    )
    .await?;
    assert!(matches!(finished, ServerMessage::Success));
    fixture.wait_for_exit().await
  })
  .await?
}

#[tokio::test]
async fn production_hotreload_preserves_a_pane_with_large_styled_scrollback() {
  let mut fixture = Fixture::start().unwrap();
  let result = timeout(
    Duration::from_secs(60),
    exercise_large_history(&mut fixture),
  )
  .await;
  assert!(
    matches!(result, Ok(Ok(()))),
    "ctmuxd large history hotreload failed: {result:?}\n{}",
    fs::read_to_string(fixture.directory.0.join("daemon.log")).unwrap()
  );
}

#[tokio::test]
async fn cold_restart_recovers_workspace_and_replaces_a_stale_cursor() {
  let mut fixture = Fixture::start().unwrap();
  let result = timeout(
    Duration::from_secs(60),
    exercise_cold_recovery(&mut fixture),
  )
  .await;
  assert!(
    matches!(result, Ok(Ok(()))),
    "ctmuxd workspace recovery fixture failed: {result:?}\n{}",
    fs::read_to_string(fixture.directory.0.join("daemon.log")).unwrap()
  );
}

#[tokio::test]
async fn cooperative_restart_saves_latest_output_before_closing_the_attachment() {
  let mut fixture = Fixture::start().unwrap();
  let result = timeout(
    Duration::from_secs(60),
    exercise_cooperative_recovery(&mut fixture),
  )
  .await;
  assert!(
    matches!(result, Ok(Ok(()))),
    "ctmuxd cooperative recovery fixture failed: {result:?}\n{}",
    fs::read_to_string(fixture.directory.0.join("daemon.log")).unwrap()
  );
}

#[tokio::test]
async fn archive_keeps_final_styled_lines_and_honors_history_clear() -> TestResult {
  timeout(Duration::from_secs(30), async {
    let mut fixture = Fixture::start()?;
    let socket = fixture.directory.0.join("s");
    fs::create_dir(fixture.directory.0.join("recovery-cwd"))?;
    fixture
      .wait_for_control(&Client::new(socket.clone()))
      .await?;
    let size = TerminalSize::default();
    let original = create_session(&socket, &fixture.directory.0, &size, RECOVERY_SHELL).await?;
    fixture.remember_shell().await?;
    let (mut stream, _, mut sequence) = attach(&socket, &original.terminal_id, &size).await?;
    applied(&mut stream, sequence).await?;
    seed_recovery_output(&mut stream, &mut sequence).await?;
    input(&mut stream, b"repaint\n").await?;
    expect_output(
      &mut stream,
      &mut sequence,
      b"\x1b[31mdraft\r\x1b[2Kfinal\x1b[0m",
    )
    .await?;
    applied(&mut stream, sequence).await?;

    let archived = archive(&socket, &original.session_id).await?;
    let rows = &archived.panes[0].rows;
    assert!(rows.iter().any(|row| row.text == "saved-history-1"));
    assert_eq!(
      rows
        .iter()
        .filter(|row| row.text.trim_end() == "final")
        .count(),
      1,
      "archived rows: {rows:?}"
    );
    assert!(
      rows
        .iter()
        .any(|row| row.text.trim_end() == "final" && !row.styles.is_empty())
    );
    assert!(
      rows
        .iter()
        .all(|row| !row.text.contains("draft") && !row.wrapped)
    );

    input(&mut stream, b"clear\n").await?;
    let cleared = timeout(Duration::from_secs(5), async {
      loop {
        let snapshot = archive(&socket, &original.session_id).await?;
        if snapshot.panes[0]
          .rows
          .iter()
          .any(|row| row.text == "new visible row")
        {
          return Ok::<_, Box<dyn std::error::Error>>(snapshot);
        }
        sleep(Duration::from_millis(20)).await;
      }
    })
    .await
    .map_err(|_| "the archive did not capture the new visible row after the history clear")??;
    assert!(
      cleared.panes[0]
        .rows
        .iter()
        .all(|row| !row.text.contains("saved-history") && row.text.trim_end() != "final")
    );
    Ok(())
  })
  .await?
}

async fn archive(socket: &Path, session: &str) -> TestResult<Archive> {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::ArchiveSession {
      session: session.into(),
    },
  )
  .await?;
  let Some(ServerMessage::ArchiveReady { compressed_bytes }) = event(&mut stream).await? else {
    return Err("daemon did not start the archive download".into());
  };
  let mut compressed = Vec::new();
  while (compressed.len() as u64) < compressed_bytes {
    let Some(ServerMessage::ArchiveChunk { data }) = event(&mut stream).await? else {
      return Err("archive download ended early".into());
    };
    compressed.extend(data);
  }
  assert_eq!(compressed.len() as u64, compressed_bytes);
  Ok(read_archive(compressed.as_slice())?)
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
  let session = create_session(&socket, &fixture.directory.0, &size, SHELL)
    .await?
    .terminal_id;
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

async fn exercise_large_history(fixture: &mut Fixture) -> TestResult {
  let socket = fixture.directory.0.join("s");
  let client = Client::new(socket.clone());
  let before = fixture.wait_for_control(&client).await?;
  let size = TerminalSize {
    columns: 120,
    rows: 36,
    ..TerminalSize::default()
  };
  let session = create_session(&socket, &fixture.directory.0, &size, LARGE_HISTORY_SHELL).await?;
  let shell = fixture.remember_shell().await?;
  let (mut stream, token, mut sequence) = attach(&socket, &session.terminal_id, &size).await?;
  applied(&mut stream, sequence).await?;
  input(&mut stream, b"seed\n").await?;
  drain_bulk_output(&mut stream, &mut sequence).await?;

  let candidate = fixture.directory.0.join("replacement");
  fs::copy(env!("CARGO_BIN_EXE_ctmuxd"), &candidate)?;
  let expected = PreparedExecutable::prepare(candidate.clone(), &[]).await?;
  let receipt = client
    .prepare_hotreload(candidate, &expected.info, &expected.sha256_hex())
    .await?
    .activate()
    .await?;
  assert_eq!(receipt.pid, before.pid);
  assert_eq!(receipt.instance_id, before.instance_id);
  assert_eq!(receipt.generation, before.generation + 1);
  assert_eq!(birth_identity(shell.pid)?, shell);
  expect_transport_closed(&mut stream).await?;

  assert_large_scrollback(&socket, &session.terminal_id, size.clone()).await?;
  let mut stream = resume(&socket, &session.terminal_id, size, &token, sequence).await?;
  input(&mut stream, b"after\n").await?;
  expect_output(&mut stream, &mut sequence, b"original-shell:after\r\n").await?;
  applied(&mut stream, sequence).await?;
  input(&mut stream, b"finish\n").await?;
  assert!(matches!(
    event(&mut stream).await?,
    Some(ServerMessage::SessionEnded {
      exit_code: Some(37),
      ..
    })
  ));
  drop(stream);
  fixture.wait_for_exit().await
}

async fn drain_bulk_output(stream: &mut Stream, sequence: &mut u64) -> TestResult {
  let marker = b"bulk-history-ready\r\n";
  let mut tail = Vec::new();
  while !tail.ends_with(marker) {
    let Some(ServerMessage::Output {
      sequence_start,
      sequence_end,
      data,
    }) = event(stream).await?
    else {
      return Err("bulk history stopped before the shell's ready marker".into());
    };
    assert_eq!(sequence_start, *sequence);
    *sequence = sequence_end;
    tail.extend(data);
    if tail.len() > marker.len() {
      let remove = tail.len() - marker.len();
      drop(tail.drain(..remove));
    }
    applied(stream, *sequence).await?;
  }
  Ok(())
}

async fn assert_large_scrollback(socket: &Path, pane: &str, size: TerminalSize) -> TestResult {
  let mut observer = open(socket).await?;
  write_frame(
    &mut observer,
    &ClientMessage::AttachSession {
      session: pane.into(),
      resume_from: None,
      terminal_size: size,
      request_input_lease: false,
      request_layout_lease: false,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  let Some(ServerMessage::Attached {
    history_manifest: Some(manifest),
    replay_from,
    ..
  }) = event(&mut observer).await?
  else {
    return Err("successor did not provide the pane's scrollback".into());
  };
  assert!(manifest.total_rows >= 5_400);
  applied(&mut observer, replay_from).await?;
  write_frame(
    &mut observer,
    &ClientMessage::HistoryRequest {
      snapshot_id: manifest.snapshot_id.clone(),
      offset: 0,
      max_bytes: 4096,
    },
  )
  .await?;
  let Some(ServerMessage::HistoryPage {
    snapshot_id,
    offset: 0,
    data,
    ..
  }) = event(&mut observer).await?
  else {
    return Err("successor did not send the pane's history page".into());
  };
  assert_eq!(snapshot_id, manifest.snapshot_id);
  let first = data
    .split(|byte| *byte == b'\n')
    .find(|line| line.starts_with(b"{\"text\":\"retained-row-0001"))
    .ok_or("successor lost the earliest row")?;
  let first: ctmux_proto::TerminalHistoryRow = serde_json::from_slice(first)?;
  assert_eq!(first.text.trim_end_matches(' '), "retained-row-0001");
  assert_eq!(
    first.styles.first().and_then(|span| span.style.foreground),
    Some(ctmux_proto::TerminalColor::Rgb {
      red: 140,
      green: 160,
      blue: 180
    })
  );
  write_frame(&mut observer, &ClientMessage::Detach).await?;
  assert!(matches!(
    event(&mut observer).await?,
    Some(ServerMessage::Detached)
  ));
  Ok(())
}

async fn exercise_cold_recovery(fixture: &mut Fixture) -> TestResult {
  let socket = fixture.directory.0.join("s");
  let cwd = fixture.directory.0.join("recovery-cwd");
  fs::create_dir(&cwd)?;
  let client = Client::new(socket.clone());
  let previous = fixture.wait_for_control(&client).await?;
  let size = TerminalSize {
    columns: 64,
    rows: 4,
    ..TerminalSize::default()
  };
  let original = create_session(&socket, &fixture.directory.0, &size, RECOVERY_SHELL).await?;
  let old_shell = fixture.remember_shell().await?;
  let (mut stream, token, mut sequence) = attach(&socket, &original.terminal_id, &size).await?;
  applied(&mut stream, sequence).await?;
  seed_recovery_output(&mut stream, &mut sequence).await?;

  wait_for_saved_workspace(&fixture.history_database(&socket), &cwd).await?;
  fixture.crash()?;
  expect_transport_closed(&mut stream).await?;
  fixture.child = spawn_daemon(&fixture.directory.0)?;
  let current = fixture.wait_for_control(&client).await?;
  assert_ne!(current.pid, previous.pid);
  assert_ne!(current.instance_id, previous.instance_id);
  assert_eq!(current.generation, 0);

  expect_old_token_rejected(&socket, &original.terminal_id, &size, &token, sequence).await?;
  let restored = attach_recovered_legacy(&socket, &original, size, sequence, false).await?;
  finish_recovered_shell(fixture, restored, &cwd, old_shell).await
}

async fn exercise_cooperative_recovery(fixture: &mut Fixture) -> TestResult {
  let socket = fixture.directory.0.join("s");
  let cwd = fixture.directory.0.join("recovery-cwd");
  fs::create_dir(&cwd)?;
  let client = Client::new(socket.clone());
  let previous = fixture.wait_for_control(&client).await?;
  let size = TerminalSize {
    columns: 64,
    rows: 4,
    ..TerminalSize::default()
  };
  let original = create_session(&socket, &fixture.directory.0, &size, RECOVERY_SHELL).await?;
  let old_shell = fixture.remember_shell().await?;
  let (mut stream, _, mut sequence) = attach(&socket, &original.terminal_id, &size).await?;
  applied(&mut stream, sequence).await?;
  seed_recovery_output(&mut stream, &mut sequence).await?;
  let saved = wait_for_saved_workspace(&fixture.history_database(&socket), &cwd).await?;
  assert!(
    !saved
      .windows(b"final-before-restart".len())
      .any(|bytes| bytes == b"final-before-restart")
  );

  let mut control = Stream::connect(&ctmux_ipc::control_socket_path(&socket)?).await?;
  local_control_handshake(&mut control).await?;
  input(&mut stream, b"final\n").await?;
  expect_output(&mut stream, &mut sequence, b"final-before-restart\r\n").await?;
  // The final bytes need to be captured even if the renderer has not yet
  // acknowledged them and the next periodic save has not run.
  write_local_control_frame(&mut control, &LocalControlClientMessage::RestartDaemon).await?;
  assert!(matches!(
    read_local_control_frame(&mut control).await?,
    Some(LocalControlServerMessage::RestartAccepted {
      terminated_sessions: 1
    })
  ));
  drop(control);
  expect_transport_closed(&mut stream).await?;
  fixture.wait_for_exit().await?;
  assert!(birth_identity(old_shell.pid).is_err());

  fixture.child = spawn_daemon(&fixture.directory.0)?;
  let current = fixture.wait_for_control(&client).await?;
  assert_ne!(current.instance_id, previous.instance_id);
  let restored = attach_recovered_legacy(&socket, &original, size, sequence, true).await?;
  finish_recovered_shell(fixture, restored, &cwd, old_shell).await
}

async fn seed_recovery_output(stream: &mut Stream, sequence: &mut u64) -> TestResult {
  input(stream, b"seed\n").await?;
  let mut seed = String::new();
  for number in 1..=8 {
    writeln!(seed, "saved-history-{number}\r")?;
  }
  expect_output(stream, sequence, seed.as_bytes()).await?;
  applied(stream, *sequence).await
}

async fn finish_recovered_shell(
  fixture: &mut Fixture,
  mut restored: Stream,
  cwd: &Path,
  old_shell: ProcessIdentity,
) -> TestResult {
  input(
    &mut restored,
    b"printf '%s\\n' \"$$\" > \"$HOME/.recovered-pid\"; printf '%s\\n' \"$PWD\" > \"$HOME/.recovered-cwd\"\n",
  )
  .await?;
  let shell = fixture
    .remember_shell_at(&fixture.directory.0.join(".recovered-pid"))
    .await?;
  assert_ne!(shell, old_shell);
  assert_eq!(
    wait_for_text(&fixture.directory.0.join(".recovered-cwd"))
      .await?
      .trim_end(),
    cwd.to_str().unwrap()
  );
  input(&mut restored, b"exit 37\n").await?;
  while let Some(message) = read_server_frame(&mut restored, CONTRACT_V1_0_13).await? {
    if let ServerMessage::SessionEnded { exit_code, .. } = message {
      assert_eq!(exit_code, Some(37));
      drop(restored);
      return fixture.wait_for_exit().await;
    }
  }
  Err("recovered shell closed without its exit status".into())
}

async fn wait_for_saved_workspace(path: &Path, cwd: &Path) -> io::Result<Vec<u8>> {
  let database =
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
      .map_err(io::Error::other)?;
  let mut query = database
    .prepare("SELECT checkpoint.workspace, panes.retained FROM checkpoint CROSS JOIN panes")
    .map_err(io::Error::other)?;
  loop {
    let (workspace, retained): (Vec<u8>, Vec<u8>) = query
      .query_one([], |row| Ok((row.get(0)?, row.get(1)?)))
      .map_err(io::Error::other)?;
    let contains =
      |bytes: &[u8], value: &[u8]| bytes.windows(value.len()).any(|window| window == value);
    if contains(&retained, b"saved-history-1")
      && contains(&workspace, cwd.as_os_str().as_encoded_bytes())
    {
      return Ok(retained);
    }
    sleep(Duration::from_millis(25)).await;
  }
}

async fn expect_old_token_rejected(
  socket: &Path,
  session: &str,
  size: &TerminalSize,
  token: &str,
  sequence: u64,
) -> TestResult {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::ResumeAttachment {
      session: session.into(),
      attachment_token: token.into(),
      resume_from: Some(sequence),
      terminal_size: size.clone(),
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  assert!(matches!(
    event(&mut stream).await?,
    Some(ServerMessage::Error {
      code: ErrorCode::AttachmentResumeRejected,
      ..
    })
  ));
  Ok(())
}

async fn attach_recovered_legacy(
  socket: &Path,
  original: &SessionInfo,
  size: TerminalSize,
  previous_sequence: u64,
  final_output_saved: bool,
) -> TestResult<Stream> {
  let mut stream = Stream::connect(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::Handshake {
      protocol: ctl_core::protocol::ProtocolOffer::new(
        CONTRACT_V1_0_13.build,
        CONTRACT_V1_0_13,
        &[CONTRACT_V1_0_13],
      ),
      client_name: "workspace-recovery-test".into(),
      client_version: "1".into(),
    },
  )
  .await?;
  assert!(matches!(
    read_server_frame(&mut stream, CONTRACT_V1_0_13).await?,
    Some(ServerMessage::HandshakeAccepted {
      protocol_version: CONTRACT_V1_0_13,
      ..
    })
  ));
  write_frame(
    &mut stream,
    &ClientMessage::AttachSession {
      session: original.terminal_id.clone(),
      resume_from: Some(previous_sequence),
      terminal_size: size,
      request_input_lease: true,
      request_layout_lease: false,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  let Some(ServerMessage::Attached {
    session,
    replay_from,
    checkpoint: Some(checkpoint),
    history: Some(history),
    input_lease,
    ..
  }) = read_server_frame(&mut stream, CONTRACT_V1_0_13).await?
  else {
    return Err("recovered pane did not replace the stale cursor with an inline checkpoint".into());
  };
  assert_eq!(session.terminal_id, original.terminal_id);
  assert_eq!(session.session_id, original.session_id);
  assert_eq!(session.view_id, original.view_id);
  assert_eq!(session.name, original.name);
  assert_eq!(session.created_at_ms, original.created_at_ms);
  assert!(session.next_sequence < previous_sequence);
  assert_eq!(checkpoint.sequence, replay_from);
  assert!(input_lease.owned_by_client);
  assert!(history.lines.iter().any(|line| line == "saved-history-1"));
  assert!(
    history
      .lines
      .iter()
      .all(|line| !line.contains("lost-after-save"))
  );
  assert_eq!(
    history
      .lines
      .iter()
      .any(|line| line == "final-before-restart"),
    final_output_saved,
  );
  applied(&mut stream, replay_from).await?;
  Ok(stream)
}

async fn wait_for_text(path: &Path) -> io::Result<String> {
  loop {
    match fs::read_to_string(path) {
      Ok(value) if value.ends_with('\n') => return Ok(value),
      Ok(_) => {}
      Err(error) if error.kind() == io::ErrorKind::NotFound => {}
      Err(error) => return Err(error),
    }
    sleep(Duration::from_millis(5)).await;
  }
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
  shell: &str,
) -> TestResult<SessionInfo> {
  let mut stream = open(socket).await?;
  write_frame(
    &mut stream,
    &ClientMessage::CreateSession {
      name: Some("production-hotreload".into()),
      command: Some(CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), shell.into()],
      }),
      working_directory: Some(directory.to_string_lossy().into_owned()),
      terminal_size: size.clone(),
    },
  )
  .await?;
  match event(&mut stream).await? {
    Some(ServerMessage::SessionCreated { session }) => Ok(session),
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
      Ok(Some(ServerMessage::SessionEnded { exit_code, .. })) => {
        return Err(
          format!("attachment reported a final exit during restart: {exit_code:?}").into(),
        );
      }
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
    let child = spawn_daemon(&directory.0)?;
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
    self.remember_shell_at(&marker).await
  }

  fn history_database(&self, socket: &Path) -> PathBuf {
    let file_name = format!(
      "{}.history",
      hex::encode(Sha256::digest(socket.as_os_str().as_encoded_bytes()))
    );
    self
      .directory
      .0
      .join("data/ctmux/workspaces")
      .join(file_name)
      .join("journal.sqlite3")
  }

  async fn remember_shell_at(&mut self, marker: &Path) -> TestResult<ProcessIdentity> {
    let pid = wait_for_text(marker).await?.trim().parse()?;
    let shell = Inspector::new(pid)?.inspect(None)?.shell;
    assert_eq!(shell.parent_pid, self.child.id());
    self.shell = Some(shell.identity);
    Ok(shell.identity)
  }

  fn crash(&mut self) -> io::Result<()> {
    self.child.kill()?;
    self.child.wait()?;
    self.terminate_shell();
    Ok(())
  }

  fn terminate_shell(&mut self) {
    if let Some(expected) = self.shell.take()
      && let Ok(inspector) = Inspector::new(expected.pid)
      && let Ok(snapshot) = inspector.inspect(None)
      && snapshot.shell.identity == expected
      && snapshot.shell.process_group == expected.pid
    {
      let group = Pid::from_raw(i32::try_from(expected.pid).unwrap());
      let _ = killpg(group, Signal::SIGKILL);
    }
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

fn spawn_daemon(directory: &Path) -> io::Result<Child> {
  let log = OpenOptions::new()
    .create(true)
    .append(true)
    .open(directory.join("daemon.log"))?;
  Command::new(env!("CARGO_BIN_EXE_ctmuxd"))
    .arg("--detach-from-terminal")
    .args(["--startup-idle-seconds", "30"])
    .arg("--socket")
    .arg(directory.join("s"))
    .env_clear()
    .env("PATH", "/usr/bin:/bin")
    .env("HOME", directory)
    .env("SHELL", "/bin/sh")
    .env("CTL_DATA_DIR", directory.join("data"))
    .stdin(Stdio::null())
    .stdout(log.try_clone()?)
    .stderr(log)
    .spawn()
}

impl Drop for Fixture {
  fn drop(&mut self) {
    self.terminate_shell();
    if self.child.try_wait().ok().flatten().is_none() {
      let _ = self.child.kill();
      let _ = self.child.wait();
    }
  }
}
