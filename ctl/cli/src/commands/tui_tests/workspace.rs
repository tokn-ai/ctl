use super::{Arguments, CommandBuilder, Result, TestDaemon, TestProxy, Tui, footer, service};
use clap::Parser as _;
use ctmux_proto::{ClientMessage, ServerMessage, TerminalSize};
use std::path::Path;

const CHILD: &str = "commands::tui_tests::workspace::workspace_terminal_fixture";
const SIZE: TerminalSize = TerminalSize {
  columns: 100,
  rows: 12,
  pixel_width: 0,
  pixel_height: 0,
};

#[tokio::test]
#[ignore = "private real-terminal subprocess fixture"]
async fn workspace_terminal_fixture() {
  let args = Arguments::try_parse_from(["ctl", "workspace", "--prefix", "Ctrl+a"]).unwrap();
  assert_eq!(super::super::run(args).await.unwrap(), 0);
}

fn save_host(catalog: &Path, id: &str, name: &str) -> Result<()> {
  std::fs::write(
    catalog,
    serde_json::to_vec(&serde_json::json!({
      "revision": "fixture",
      "document": {
        "schema_version": 1,
        "hosts": [{
          "host_id": id, "name": name, "preferred_method_id": "direct",
          "connection_methods": [{
            "method_id": "direct", "name": "Direct",
            "target": { "kind": "ssh", "destination": service::HOST }
          }]
        }],
        "ssh_gateways": []
      }
    }))?,
  )?;
  Ok(())
}

fn open(local: &TestDaemon, socket: &Path) -> Result<Tui> {
  let catalog = local.directory.join("hosts.json");
  save_host(&catalog, "dev-1", "Development")?;
  let mut command = CommandBuilder::new(std::env::current_exe()?);
  command.args(["--ignored", "--exact", CHILD, "--nocapture"]);
  command.env_clear();
  command.env("HOME", local.directory.join("home"));
  command.env("PATH", "/usr/bin:/bin");
  command.env("TERM", "xterm-256color");
  command.env("LANG", "C.UTF-8");
  command.env("CTL_HOSTS_PATH", catalog);
  command.env("CTLD_SOCKET_PATH", socket);
  command.env("CTMUX_RUNTIME_DIR", &local.directory);
  command.env("CTMUXD_BIN", "/no/daemon/should/be/spawned");
  command.cwd(&local.directory);
  Tui::spawn(command, SIZE.columns, SIZE.rows + 1)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_never_replaces_a_removed_host_id_with_a_matching_name() -> Result<()> {
  let mut local = TestDaemon::start().await?;
  local
    .create_echo_session("local-work", "local", SIZE)
    .await?;
  let mut tui = open(&local, &local.directory.join("unused.sock"))?;
  tui
    .wait_screen("saved host visible", |screen| {
      screen.contains("Development")
    })
    .await?;
  save_host(&local.directory.join("hosts.json"), "different", "dev-1")?;
  tui.send(b"\tr")?;
  tui
    .wait_screen("refresh leaves a saved route disconnected", |screen| {
      footer(screen).contains("Press Enter to connect")
    })
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen("workspace refused to redirect the connection", |screen| {
      screen.contains("Host changed") && screen.contains("local-work")
    })
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  drop(tui);
  local.shutdown().await
}

async fn session_names(daemon: &TestDaemon) -> Result<Vec<String>> {
  let ServerMessage::SessionList { sessions } = daemon.request(ClientMessage::ListSessions).await?
  else {
    return Err("expected session list".into());
  };
  Ok(sessions.into_iter().map(|session| session.name).collect())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_actions_edit_the_selected_remote_session_without_attaching() -> Result<()> {
  let mut local = TestDaemon::start().await?;
  let mut remote = TestDaemon::start().await?;
  local.create_echo_session("shared", "here", SIZE).await?;
  let id = remote.create_echo_session("shared", "there", SIZE).await?;
  remote.create_echo_session("taken", "other", SIZE).await?;
  let proxy = TestProxy::start(&remote)?;
  let socket = local.directory.join("broker.sock");
  let broker = service::Broker::start(
    &socket,
    proxy.socket.clone(),
    uuid::Uuid::new_v4().to_string(),
  )?;
  let mut tui = open(&local, &socket)?;
  tui
    .wait_screen("local session", |s| {
      s.contains("shared") && s.contains("Development") && footer(s).contains("Space Actions")
    })
    .await?;
  tui.send(b"\t\r")?;
  tui
    .wait_screen("remote inventory", |s| s.contains("3 sessions"))
    .await?;
  tui.send(b" rename\r")?;
  tui
    .wait_screen("remote target", |s| {
      s.contains("Host   Development") && s.contains(&id[..8]) && s.contains("Name:shared")
    })
    .await?;
  tui.send(b"\x15taken\r")?;
  tui
    .wait_screen("conflict keeps the editable name", |s| {
      s.contains("Name already in use") && s.contains("Name:taken")
    })
    .await?;
  tui.send(b"\x15updated\r")?;
  tui
    .wait_screen("renamed on the remote host", |s| {
      s.contains("Renamed shared to updated")
    })
    .await?;
  assert_eq!(session_names(&local).await?, ["shared"]);
  let ServerMessage::SessionClients { sessions } =
    remote.request(ClientMessage::ListSessionClients).await?
  else {
    return Err("expected session clients".into());
  };
  assert!(sessions.iter().any(|s| s.session.name == "updated"
    && s.session.session_id == id
    && s.unused() == Some(true)));
  // Renaming sorted the session below the other entry. Keep following its ID.
  tui.send(b" terminate\r")?;
  tui
    .wait_screen(
      "confirmation still identifies the same host and session",
      |s| {
        s.contains("Terminate session updated")
          && s.contains(&id[..8])
          && s.contains("Host   Development")
      },
    )
    .await?;
  tui.send(b"y")?;
  tui
    .wait_screen("remote edit completed", |s| {
      s.contains("Terminated updated") && s.contains("2 sessions") && s.contains("taken")
    })
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  assert_eq!(proxy.attachments(), 0);
  assert_eq!(broker.interactive(), 1);
  drop(tui);
  broker.shutdown().await;
  drop(proxy);
  assert_eq!(session_names(&local).await?, ["shared"]);
  assert_eq!(session_names(&remote).await?, ["taken"]);
  local.shutdown().await?;
  remote.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_switches_hosts_and_subscribes_without_attaching() -> Result<()> {
  let mut local = TestDaemon::start().await?;
  let mut remote = TestDaemon::start().await?;
  local.create_echo_session("shared", "here", SIZE).await?;
  remote.create_echo_session("shared", "there", SIZE).await?;
  let proxy = TestProxy::start(&remote)?;
  let socket = local.directory.join("broker.sock");
  let mut tui = open(&local, &socket)?;
  tui
    .wait_screen("local work, saved host still disconnected", |screen| {
      screen.contains("shared")
        && screen.contains("Development")
        && screen.contains("Enter to connect")
    })
    .await?;
  let broker = service::Broker::start(
    &socket,
    proxy.socket.clone(),
    uuid::Uuid::new_v4().to_string(),
  )?;
  tui.send(b"\t\r")?;
  tui
    .wait_screen("sessions on two hosts", |screen| {
      screen.contains("2 sessions") && screen.contains("Development")
    })
    .await?;
  assert_eq!(proxy.attachments(), 0);
  // The event stream is the only interactive connection. The separate
  // directory lookup must reuse the established route without prompting.
  tokio::time::timeout(std::time::Duration::from_secs(3), async {
    while broker.services() < 2 {
      tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
  })
  .await?;
  assert_eq!(broker.interactive(), 1);
  remote
    .create_echo_session("added-live", "elsewhere", SIZE)
    .await?;
  tui
    .wait_screen("new session pushed without refreshing", |screen| {
      screen.contains("added-live")
    })
    .await?;
  assert_eq!(proxy.attachments(), 0);
  tui.send(b"\r")?;
  tui
    .wait_screen("the selected remote session kept its identity", |screen| {
      screen.contains("there:ready")
        && footer(screen).contains("Development / shared")
        && footer(screen).contains("Ctrl+a d Workspace")
    })
    .await?;
  proxy.wait_attachments(1).await?;
  tui.send(b"q/+sent\r")?;
  tui
    .wait_screen("overview shortcuts pass through in focus", |screen| {
      screen.contains("there:q/+sent")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("detach returns to the same workspace", |screen| {
      screen.contains("3 sessions")
    })
    .await?;
  tui.send(b"/locAL\r")?;
  tui
    .wait_screen("local session with the same name", |screen| {
      screen.contains("here:ready") && footer(screen).contains("Local / shared")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("back to overview", |screen| screen.contains("3 sessions"))
    .await?;
  proxy.interrupt();
  tui
    .wait_screen("only remote rows are invalidated on disconnect", |screen| {
      screen.contains("retry") && screen.contains("shared") && !screen.contains("added-live")
    })
    .await?;
  proxy.resume();
  tui.send(b"\t\r")?;
  tui
    .wait_screen("reconnected host", |screen| screen.contains("added-live"))
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  assert!(tui.host_terminal_is_cooked()?);
  assert_eq!(proxy.attachments(), 1);
  drop(tui);
  broker.shutdown().await;
  drop(proxy);
  assert_eq!(session_names(&local).await?, ["shared"]);
  assert_eq!(session_names(&remote).await?.len(), 2);
  local.shutdown().await?;
  remote.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_workspace_requires_explicit_creation_and_keeps_host_selection() -> Result<()> {
  let mut local = TestDaemon::start().await?;
  let mut remote = TestDaemon::start().await?;
  let socket = local.directory.join("broker.sock");
  let broker = service::Broker::start(
    &socket,
    remote.socket.clone(),
    uuid::Uuid::new_v4().to_string(),
  )?;
  let mut tui = open(&local, &socket)?;
  tui
    .wait_screen("empty local host", |screen| screen.contains("No sessions"))
    .await?;
  assert_eq!(session_names(&local).await?, Vec::<String>::new());
  tui.send(b"+cancelled")?;
  tui
    .wait_screen("draft name", |screen| footer(screen).contains("cancelled"))
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("cancelled creation", |screen| {
      footer(screen).contains("Search")
    })
    .await?;
  tui.send(b"\t+")?;
  tui
    .wait_screen("the new session belongs to Development", |screen| {
      footer(screen).contains("New on Development")
    })
    .await?;
  tui.send(b"new-remote\r")?;
  tui
    .wait_screen("new session focused", |screen| {
      footer(screen).contains("Development / new-remote")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("one remote session", |screen| {
      screen.contains("1 session") && screen.contains("new-remote")
    })
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  drop(tui);
  broker.shutdown().await;
  assert_eq!(session_names(&local).await?, Vec::<String>::new());
  assert_eq!(session_names(&remote).await?, ["new-remote"]);
  local.shutdown().await?;
  remote.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_opens_the_reporting_pane_and_remembers_focus_after_completion() -> Result<()> {
  use ctmux_proto::{CommandSpec, SplitAxis};
  let mut local = TestDaemon::start().await?;
  let review = local.create_echo_session("review", "first", SIZE).await?;
  let ServerMessage::SessionList { sessions } = local.request(ClientMessage::ListSessions).await?
  else {
    return Err("expected session list".into());
  };
  let first = sessions
    .into_iter()
    .find(|s| s.session_id == review)
    .unwrap();
  local
    .create_echo_session("backend", "backend", SIZE)
    .await?;
  let mut tui = open(&local, &local.directory.join("unused.sock"))?;
  tui
    .wait_screen("two sessions without reports", |s| s.contains("2 sessions"))
    .await?;
  let reply = local
    .request(ClientMessage::SplitTerminal {
      terminal_id: first.terminal_id,
      axis: SplitAxis::Horizontal,
      terminal_size: SIZE,
      working_directory: Some(local.directory.to_string_lossy().into_owned()),
      command: Some(CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec![
          "-c".into(),
          r#"
        stty -echo
        printf '\033]7501;state=blocked:app=build:kind=permission\007'
        read -r answer
        printf 'response=%s\n' "$answer"
        printf '\033]7501;state=done:app=build\007'
        read -r again
      "#
          .into(),
        ],
      }),
    })
    .await?;
  assert!(matches!(reply, ServerMessage::ViewSnapshot { .. }));
  tui
    .wait_screen("alert pushed from a new split", |s| {
      s.contains("build needs approval") && s.contains("1 alert")
    })
    .await?;
  tui.send(b"!\r")?;
  tui
    .wait_screen("alerting pane in focus", |s| {
      footer(s).contains("Local / review") && footer(s).contains("pane 2/2")
    })
    .await?;
  tui.send(b"confirmed\r")?;
  tui
    .wait_screen("correct pane received the answer", |s| {
      s.contains("response=confirmed")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("completion replaces the alert", |s| {
      s.contains("build done") && !s.contains("1 alert")
    })
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen("reopen at the same pane", |s| {
      footer(s).contains("pane 2/2")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("overview restored", |s| s.contains("2 sessions"))
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  drop(tui);
  local.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_shortcuts_use_the_configured_prefix_and_keep_the_selection() -> Result<()> {
  let mut local = TestDaemon::start().await?;
  local
    .create_echo_session("local-work", "local", SIZE)
    .await?;
  let mut tui = open(&local, &local.directory.join("unused.sock"))?;
  tui
    .wait_screen("workspace shortcut hint", |s| {
      s.contains("local-work") && footer(s).contains("? Shortcuts")
    })
    .await?;
  tui.send(b"?")?;
  tui
    .wait_screen("workspace keys", |s| {
      s.contains("Jump to the next alert") && s.contains("Ctrl+a d returns")
    })
    .await?;
  tui.send(b"/split")?;
  tui
    .wait_screen("terminal keys and commands from the overview", |s| {
      s.contains("After Ctrl+a") && s.contains("Split right") && s.contains("split-window")
    })
    .await?;
  tui.send(b"\x1b")?;
  tui
    .wait_screen("workspace guide restored", |s| {
      s.contains("Jump to the next alert")
    })
    .await?;
  tui.send(b"q")?;
  tui
    .wait_screen("workspace restored", |s| s.contains("local-work"))
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen("original selection", |s| {
      s.contains("local:ready") && footer(s).contains("Ctrl+a ? Shortcuts")
    })
    .await?;
  tui.send(b"\x01?")?;
  tui
    .wait_screen("terminal keys", |s| {
      s.contains("Commands after Ctrl+a") && s.contains("Return to workspace")
    })
    .await?;
  tui.send(b"?")?;
  tui
    .wait_screen("dismiss guide in focus", |s| s.contains("local:ready"))
    .await?;
  tui.send(b"?typed\r")?;
  tui
    .wait_screen("bare question mark goes to shell", |s| {
      s.contains("local:?typed")
    })
    .await?;
  tui.send(b"\x01d")?;
  tui
    .wait_screen("back to overview", |s| s.contains("Development"))
    .await?;
  tui.send(b"q")?;
  assert!(tui.wait_exit().await?.success());
  drop(tui);
  local.shutdown().await
}
