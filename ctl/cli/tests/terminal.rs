#![cfg(unix)]

use ctmux_proto::TerminalSize;
use ctmuxd::test_fixtures::TestDaemon;
use serde_json::{Value, json};
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const WAIT: Duration = Duration::from_secs(10);

trait TerminalCommands {
  fn ctl(&self, args: &[&str]) -> Command;
  async fn run(&self, args: &[&str], input: &[u8]) -> Result<Output>;
  async fn success(&self, args: &[&str], input: &[u8]) -> Result<String>;
  async fn json(&self, args: &[&str]) -> Result<Value>;
  async fn wait_for_text(&self, id: &str, expected: &str) -> Result<()>;
}

impl TerminalCommands for TestDaemon {
  fn ctl(&self, args: &[&str]) -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ctl"));
    child
      .args(args)
      .current_dir(&self.directory)
      .env_clear()
      .env("HOME", self.directory.join("home"))
      .env("PATH", "/usr/bin:/bin")
      .env("CTL_DATA_DIR", &self.directory)
      .env("CTMUX_RUNTIME_DIR", &self.directory)
      .env("CTMUXD_BIN", self.directory.join("do-not-autostart"))
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .kill_on_drop(true);
    child
  }

  async fn run(&self, args: &[&str], input: &[u8]) -> Result<Output> {
    let mut child = self.ctl(args).stdin(Stdio::piped()).spawn()?;
    child.stdin.take().unwrap().write_all(input).await?;
    Ok(timeout(WAIT, child.wait_with_output()).await??)
  }

  async fn success(&self, args: &[&str], input: &[u8]) -> Result<String> {
    let result = self.run(args, input).await?;
    assert!(
      result.status.success(),
      "{args:?}: {}",
      String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?)
  }

  async fn json(&self, args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_str(&self.success(args, b"").await?)?)
  }

  async fn wait_for_text(&self, id: &str, expected: &str) -> Result<()> {
    timeout(WAIT, async {
      loop {
        if self
          .success(&["pane", "capture", id, "--lines", "20"], b"")
          .await?
          .contains(expected)
        {
          return Ok(());
        }
        sleep(Duration::from_millis(20)).await;
      }
    })
    .await?
  }
}

#[tokio::test]
async fn pane_watch_follows_the_same_id_across_sessions() -> Result<()> {
  let mut host = TestDaemon::start().await?;
  assert_eq!(host.json(&["pane", "list", "--json"]).await?, json!([]));
  let session = host
    .create_echo_session("work", "pty", TerminalSize::default())
    .await?;
  host
    .success(&["session", "create", "main", "--", "/bin/cat"], b"")
    .await?;
  host
    .success(&["session", "rename", "work", "renamed"], b"")
    .await?;
  let panes = host.json(&["pane", "ls", "--json"]).await?;
  assert_eq!(panes, host.json(&["ctmux", "list-panes", "--json"]).await?);
  assert_eq!(panes[1]["session_id"], session);
  assert_eq!(panes[1]["session_name"], "renamed");
  let id = panes[1]["terminal_id"].as_str().unwrap();
  let anchor = panes[0]["terminal_id"].as_str().unwrap();
  host.wait_for_text(id, "pty:ready").await?;

  for wrong in ["renamed", &session] {
    let result = host.run(&["pane", "send", wrong, "bad"], b"").await?;
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8(result.stderr)?.contains("no live pane"));
  }
  let mut watch = host
    .ctl(&["pane", "watch", id, "--topic", "lifecycle,layout", "--json"])
    .spawn()?;
  let mut lines = BufReader::new(watch.stdout.take().unwrap()).lines();
  let mut seen = Vec::new();
  loop {
    let line = timeout(WAIT, lines.next_line())
      .await??
      .ok_or("watch ended")?;
    let event: Value = serde_json::from_str(&line)?;
    match event["event"].as_str() {
      Some("snapshot_end") => break,
      Some("terminal_snapshot") => seen.push(event["terminal_id"].clone()),
      _ => {}
    }
  }
  assert_eq!(seen, [id]);
  let moved = host
    .json(&[
      "pane",
      "move",
      id,
      "--right",
      anchor,
      "--view-id",
      panes[1]["view_id"].as_str().unwrap(),
      "--revision",
      &panes[1]["revision"].to_string(),
    ])
    .await?;
  assert_eq!(moved["view_id"], panes[0]["view_id"]);
  loop {
    let line = timeout(WAIT, lines.next_line())
      .await??
      .ok_or("watch ended")?;
    let event: Value = serde_json::from_str(&line)?;
    if event["event"] == "terminal_moved" {
      assert_eq!(event["session_name"], "main");
      break;
    }
  }
  watch.kill().await?;
  host
    .json(&["pane", "promote", id, "--name", "private"])
    .await?;
  host.success(&["session", "terminate", "main"], b"").await?;
  assert_eq!(
    host.json(&["session", "view", "private"]).await?["terminals"][0]["terminal_id"],
    id
  );
  host.shutdown().await
}

#[tokio::test]
async fn send_to_a_detached_pane_and_restore_it_with_the_same_id() -> Result<()> {
  let mut host = TestDaemon::start().await?;
  host
    .create_echo_session("main", "pty", TerminalSize::default())
    .await?;
  let rows = host.json(&["pane", "list", "main", "--json"]).await?;
  let id = rows[0]["terminal_id"].as_str().unwrap();
  host.wait_for_text(id, "pty:ready").await?;
  host
    .json(&["pane", "split", id, "--vertical", "--", "/bin/cat"])
    .await?;
  let before = host.json(&["pane", "float", id]).await?;
  host.json(&["pane", "float", id, "--left", "20"]).await?;
  let stale = host
    .run(
      &[
        "pane",
        "detach",
        id,
        "--view-id",
        before["view_id"].as_str().unwrap(),
        "--revision",
        &before["revision"].to_string(),
      ],
      b"",
    )
    .await?;
  assert!(!stale.status.success());
  host.json(&["pane", "detach", id]).await?;
  assert_eq!(
    host
      .json(&["pane", "list", "main", "--json"])
      .await?
      .as_array()
      .unwrap()
      .len(),
    2
  );
  let input = "one\n$HOME λ  ";
  let receipt = host
    .success(
      &[
        "pane",
        "send",
        id,
        "--stdin",
        "--enter",
        "--if-idle",
        "--json",
      ],
      input.as_bytes(),
    )
    .await?;
  assert_eq!(
    serde_json::from_str::<Value>(&receipt)?,
    json!({"terminal_id":id,"bytes_written":input.len()+1})
  );
  host.wait_for_text(id, "pty:one\npty:$HOME λ").await?;
  host.json(&["pane", "dock", id]).await?;

  let close = host.success(&["pane", "close", id], b"").await?;
  assert!(
    !host
      .run(&["pane", "send", id, "--enter"], b"")
      .await?
      .status
      .success()
  );
  host
    .success(&["pane", "undo", "--stdin"], close.as_bytes())
    .await?;
  host.wait_for_text(id, "pty:one").await?;
  host.shutdown().await
}

#[tokio::test]
async fn guarded_send_checks_the_input_lease_even_during_reconnect() -> Result<()> {
  use ctmux_client::{AttachRequest, ClientIdentity, begin_attach, resume_attach};
  use ctmux_proto::{ClientMessage, write_frame};

  let mut host = TestDaemon::start().await?;
  host
    .create_echo_session("work", "pty", TerminalSize::default())
    .await?;
  let rows = host.json(&["pane", "list", "work", "--json"]).await?;
  let id = rows[0]["terminal_id"].as_str().unwrap();
  let identity = ClientIdentity {
    name: "viewer".into(),
    version: "test".into(),
  };
  let request = || AttachRequest {
    history_rows: None,
    session: id.into(),
    terminal_size: TerminalSize::default(),
    resume_from: None,
    request_input_lease: true,
    request_layout_lease: false,
    request_command_line: false,
    request_running_command: false,
    presentation_window_bytes: ctmux_proto::DEFAULT_PRESENTATION_WINDOW_BYTES,
  };
  let connect = || ctmux_ipc::connect_existing_daemon(&host.socket);
  let (owner, attached) = begin_attach(connect().await?, &identity, request()).await?;
  let (viewer, _) = begin_attach(
    connect().await?,
    &identity,
    AttachRequest {
      request_input_lease: false,
      ..request()
    },
  )
  .await?;
  host
    .success(&["ctmux", "send-pane", id, "literal"], b"")
    .await?;
  drop(owner);
  timeout(WAIT, async {
    loop {
      let rows = host.json(&["pane", "list", "--json"]).await?;
      if rows[0]["presence"]["reconnecting"] == 1 {
        return Result::Ok(());
      }
      sleep(Duration::from_millis(10)).await;
    }
  })
  .await??;
  let blocked = host
    .run(&["pane", "send", id, "blocked", "--if-idle"], b"")
    .await?;
  assert!(!blocked.status.success() && blocked.stdout.is_empty());
  assert!(String::from_utf8(blocked.stderr)?.contains("input lease is held"));
  let (mut resumed, _) = resume_attach(
    connect().await?,
    &identity,
    attached.attachment_token,
    request(),
  )
  .await?;
  write_frame(&mut resumed, &ClientMessage::Detach).await?;
  // Wait for the daemon to release the owner. A read-only viewer may remain.
  timeout(WAIT, tokio::io::copy(&mut resumed, &mut tokio::io::sink())).await??;
  host
    .success(&["pane", "send", id, "--key", "Enter", "--if-idle"], b"")
    .await?;
  host.wait_for_text(id, "pty:literal").await?;
  assert!(
    !host
      .success(&["pane", "capture", id], b"")
      .await?
      .contains("blocked")
  );
  drop(viewer);
  host.shutdown().await
}
