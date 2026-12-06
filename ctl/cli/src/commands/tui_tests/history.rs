use super::{
  Arguments, ClientMessage, CommandBuilder, JoinSet, Result, ServerMessage, TestDaemon, TestProxy,
  Tui, UnixListener, footer,
};
use clap::Parser as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::net::UnixStream;

const CHILD_TEST: &str = "commands::tui_tests::history::shell_fixture";
const HOST: &str = "fixture-remote-history";
const SESSION: &str = "history-restart";
const MARKER: &str = "styled-scrollback";
const LIVE_MARKER: &str = "styled-live-scrollback";
const READY: &str = "history-fixture-ready";
const SIZE: ctmux_proto::TerminalSize = ctmux_proto::TerminalSize {
  columns: 120,
  rows: 12,
  pixel_width: 0,
  pixel_height: 0,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_shell_restart_restores_color_without_redownloading_matching_history() -> Result<()>
{
  let profile = Profile::create()?;
  let mut daemon = TestDaemon::start().await?;
  let session = seed_scrollback(&daemon).await?;
  let proxy = TestProxy::start(&daemon)?;
  let socket = daemon.directory.join("broker.sock");
  let remote_id = uuid::Uuid::new_v4().to_string();
  let broker = Broker::start(&socket, proxy.socket.clone(), remote_id.clone())?;

  let mut first = open_scroll(&profile.0, &socket, &daemon.directory).await?;
  first.send(b"q\x02d")?;
  assert!(first.wait_exit().await?.success());
  drop(first);
  let requests = proxy.history_requests();
  assert!(requests > 0, "first attach should fetch styled history");

  let mut restarted = open_scroll(&profile.0, &socket, &daemon.directory).await?;
  proxy.wait_attachments(2).await?;
  assert_eq!(
    proxy.history_requests(),
    requests,
    "a matching saved history snapshot should skip every history page after restart"
  );
  restarted.send(b"qstill-running\r")?;
  restarted
    .wait_screen(
      "new styled output from the same remote process has moved into scrollback",
      |screen| screen.contains("received:still-running") && !screen.contains(LIVE_MARKER),
    )
    .await?;
  restarted.send(b"\x02d")?;
  assert!(restarted.wait_exit().await?.success());
  drop(restarted);
  let cache = ctmux_client::history_cache::HistoryCache::new(
    profile.0.join("ctmux/tui/history"),
    format!("remote:{remote_id}"),
  );
  let saved = cache
    .load_presentation(&session.session_id, &session.terminal_id)?
    .ok_or("clean detach did not persist the styled scrollback projection")?;
  let marker_row = saved
    .rows
    .iter()
    .find(|row| row.text.starts_with(LIVE_MARKER))
    .ok_or("the saved scrollback omits output received during the attachment")?;
  assert!(
    marker_row.styles.iter().any(|span| {
      span.start == 0
        && span.length as usize >= LIVE_MARKER.len()
        && span.style.foreground
          == Some(ctmux_proto::TerminalColor::Rgb {
            red: 62,
            green: 201,
            blue: 171,
          })
        && span.style.background == Some(ctmux_proto::TerminalColor::Indexed { index: 4 })
    }),
    "locally saved scrollback should keep foreground and background colors"
  );

  drop(broker);
  drop(proxy);
  daemon.shutdown().await?;
  Ok(())
}

async fn open_scroll(profile: &Path, socket: &Path, cwd: &Path) -> Result<Tui> {
  let mut command = CommandBuilder::new(std::env::current_exe()?);
  command.args(["--ignored", "--exact", CHILD_TEST, "--nocapture"]);
  command.env_clear();
  command.env("CTL_DATA_DIR", profile);
  command.env("CTLD_SOCKET_PATH", socket);
  command.env("PATH", "/usr/bin:/bin");
  command.env("TERM", "xterm-256color");
  command.env("LANG", "C.UTF-8");
  command.cwd(cwd);
  let mut tui = Tui::spawn(command, SIZE.columns, SIZE.rows + 1)?;
  tui
    .wait_screen("remote session in the picker", |screen| {
      screen.contains(SESSION) && screen.contains("Enter opens")
    })
    .await?;
  tui.send(b"\r")?;
  tui
    .wait_screen(
      "live checkpoint after resuming the remote shell",
      |screen| {
        screen.contains(READY)
          && !screen.contains(MARKER)
          && footer(screen).starts_with(" connected |")
          && !footer(screen).contains("syncing")
      },
    )
    .await?;
  tui.send(b"\x02[\x1b[5~\x1b[5~")?;
  tui
    .wait_screen("styled scrollback in copy mode", |screen| {
      footer(screen).contains("COPY")
        && screen.rows.iter().enumerate().any(|(row, line)| {
          line.find(MARKER).is_some_and(|column| {
            screen.pen_at(row, column).is_some_and(|pen| {
              pen.foreground() == Some(avt::Color::rgb(62, 201, 171))
                && pen.background() == Some(avt::Color::Indexed(4))
            })
          })
        })
    })
    .await?;
  Ok(tui)
}

async fn seed_scrollback(daemon: &TestDaemon) -> Result<ctmux_proto::SessionInfo> {
  let ctmux_proto::ServerMessage::SessionCreated { session } = daemon
    .request(ctmux_proto::ClientMessage::CreateSession {
      name: Some(SESSION.into()),
      command: Some(ctmux_proto::CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec![
          "-c".into(),
          concat!(
            "PATH=/usr/bin:/bin; export PATH; stty -echo; ",
            "paint_window() { ",
            "  printf '\\033[38;2;62;201;171;48;5;4m%s\\033[0m\\n' \"$1\"; ",
            "  i=0; while [ \"$i\" -lt 16 ]; do printf 'filler-%s\\n' \"$i\"; i=$((i+1)); done; ",
            "}; ",
            "paint_window \"$1\"; printf '%s\\n' \"$2\"; ",
            "while IFS= read -r line; do ",
            "  paint_window \"$3\"; printf 'received:%s\\n' \"$line\"; ",
            "done"
          )
          .into(),
          "history-fixture".into(),
          MARKER.into(),
          READY.into(),
          LIVE_MARKER.into(),
        ],
      }),
      working_directory: Some(daemon.directory.to_string_lossy().into_owned()),
      terminal_size: SIZE,
    })
    .await?
  else {
    return Err("expected a disposable remote shell".into());
  };
  tokio::time::timeout(Duration::from_secs(5), async {
    loop {
      let response = daemon
        .request(ctmux_proto::ClientMessage::AttachSession {
          session: session.session_id.clone(),
          resume_from: None,
          terminal_size: SIZE,
          request_input_lease: false,
          request_layout_lease: false,
          request_command_line: false,
          request_running_command: false,
          presentation_window_bytes: ctmux_proto::DEFAULT_PRESENTATION_WINDOW_BYTES,
        })
        .await?;
      if let ctmux_proto::ServerMessage::Attached {
        checkpoint: Some(checkpoint),
        history_manifest: Some(manifest),
        ..
      } = response
        && manifest.total_rows > 0
        && String::from_utf8_lossy(&checkpoint.payload).contains(READY)
      {
        return Ok(session);
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  })
  .await?
}

#[tokio::test]
#[ignore = "private real-terminal subprocess fixture"]
async fn shell_fixture() {
  let arguments =
    Arguments::try_parse_from(["ctl", "--destination", HOST, "shell", "--resume"]).unwrap();
  assert_eq!(super::super::run(arguments).await.unwrap(), 0);
}

struct Profile(PathBuf);

impl Profile {
  fn create() -> Result<Self> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../..")
      .canonicalize()?
      .join("target")
      .join(format!(
        "ctl-shell-history-profile-{}",
        uuid::Uuid::new_v4()
      ));
    std::fs::DirBuilder::new()
      .recursive(true)
      .mode(0o700)
      .create(&directory)?;
    Ok(Self(directory))
  }
}

impl Drop for Profile {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

struct Broker(tokio::task::JoinHandle<()>);

impl Broker {
  fn start(socket: &Path, upstream: PathBuf, remote_id: String) -> Result<Self> {
    let listener = UnixListener::bind(socket)?;
    let identity = Arc::new(ctl_proto::RemoteIdentity {
      remote_id,
      agent_version: "fixture".into(),
      build: None,
      ctmux_restart_supported: false,
      bundle: None,
      protocols: ctl_proto::agent_protocols(),
    });
    Ok(Self(tokio::spawn(async move {
      let mut clients = JoinSet::new();
      loop {
        tokio::select! {
          accepted = listener.accept() => {
            let (stream, _) = accepted.expect("accept fixture broker connection");
            let identity = Arc::clone(&identity);
            let upstream = upstream.clone();
            clients.spawn(async move { serve(stream, &upstream, &identity).await });
          }
          joined = clients.join_next(), if !clients.is_empty() => {
            joined.expect("fixture request exists").expect("fixture request panicked")
              .expect("fixture broker request failed");
          }
        }
      }
    })))
  }
}

impl Drop for Broker {
  fn drop(&mut self) {
    self.0.abort();
  }
}

async fn serve(
  mut stream: UnixStream,
  upstream: &Path,
  identity: &ctl_proto::RemoteIdentity,
) -> Result<()> {
  assert!(matches!(
    ctl_ipc::read_frame::<_, ClientMessage>(&mut stream).await?,
    Some(ClientMessage::Handshake { .. })
  ));
  ctl_ipc::write_frame(
    &mut stream,
    &ServerMessage::HandshakeAccepted {
      protocol_version: ctl_ipc::PROTOCOL_VERSION,
    },
  )
  .await?;
  while let Some(request) = ctl_ipc::read_frame::<_, ClientMessage>(&mut stream).await? {
    let reply = match request {
      ClientMessage::MasterStatus { target }
      | ClientMessage::EnsureMaster { target }
      | ClientMessage::EnsureMasterQuiet { target } => {
        assert_eq!(target.destination, HOST);
        ServerMessage::MasterReady {
          control_path: "/fixture/remote-history-master".into(),
        }
      }
      ClientMessage::WatchRecovery { target } => {
        assert_eq!(target.destination, HOST);
        ServerMessage::RecoveryRegistered
      }
      ClientMessage::OpenService {
        target, service, ..
      } => {
        assert_eq!(target.destination, HOST);
        assert_eq!(service, ctl_proto::transport::Service::Ctmux);
        ctl_ipc::write_frame(&mut stream, &ServerMessage::ServiceOpened).await?;
        stream.write_all(ctl_proto::IDENTITY_PREFACE).await?;
        {
          let (mut reader, mut writer) = stream.split();
          ctl_proto::accept_identity_contract_with_client(&mut reader, &mut writer).await?;
          ctl_proto::write_identity(&mut writer, identity).await?;
        }
        let mut service = UnixStream::connect(upstream).await?;
        tokio::io::copy_bidirectional(&mut stream, &mut service).await?;
        return Ok(());
      }
      _ => return Err("unexpected mock broker request".into()),
    };
    ctl_ipc::write_frame(&mut stream, &reply).await?;
  }
  Ok(())
}
