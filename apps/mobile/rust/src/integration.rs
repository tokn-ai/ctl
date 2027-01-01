//! Exercise the actual SSH, ctl-agent, ctmuxd and mobile client stack using
//! only an ephemeral loopback listener and an isolated echo fixture.
use crate::{
  api::{self, Action, InputMode, Viewer, ViewerState},
  ssh::{COPY_ID, UNIX_COMMAND},
};
use ctmux_terminal::{
  Result,
  deadline::ConnectionMode,
  pane::{Pane, ReconnectLeases},
  transport::Transport,
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use russh::{
  Channel, ChannelId,
  keys::{Algorithm, PrivateKey, PublicKey},
  server::{self, Auth, ChannelOpenHandle, Msg, Server as _, Session},
};
use std::{
  collections::HashMap, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, sync::Arc,
  time::Duration,
};
use tokio::{io::AsyncReadExt, net::TcpListener, process::Command, time::timeout};

use ctmuxd::test_fixtures as fixture;

struct Gateway {
  socket: PathBuf,
  home: PathBuf,
  secret: String,
  remote_id: String,
  channels: HashMap<ChannelId, Channel<Msg>>,
}

impl server::Server for Gateway {
  type Handler = Self;
  fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
    Self {
      socket: self.socket.clone(),
      home: self.home.clone(),
      secret: self.secret.clone(),
      remote_id: self.remote_id.clone(),
      channels: HashMap::new(),
    }
  }
}

impl server::Handler for Gateway {
  type Error = russh::Error;
  fn auth_password(
    &mut self,
    user: &str,
    password: &str,
  ) -> impl Future<Output = std::result::Result<Auth, Self::Error>> {
    std::future::ready(Ok(if user == "mobile" && password == self.secret {
      Auth::Accept
    } else {
      Auth::reject()
    }))
  }
  fn auth_publickey(
    &mut self,
    user: &str,
    key: server::VerifiedPublicKey<'_>,
  ) -> impl Future<Output = std::result::Result<Auth, Self::Error>> {
    let allowed = fs::read_to_string(self.home.join(".ssh/authorized_keys"))
      .unwrap_or_default()
      .lines()
      .filter_map(|line| PublicKey::from_openssh(line).ok())
      .any(|item| item.key_data() == key.public_key.key_data());
    std::future::ready(Ok(if user == "mobile" && allowed {
      Auth::Accept
    } else {
      Auth::reject()
    }))
  }
  async fn channel_open_session(
    &mut self,
    channel: Channel<Msg>,
    reply: ChannelOpenHandle,
    _: &mut Session,
  ) -> std::result::Result<(), Self::Error> {
    self.channels.insert(channel.id(), channel);
    reply.accept().await;
    Ok(())
  }
  fn exec_request(
    &mut self,
    id: ChannelId,
    command: &[u8],
    session: &mut Session,
  ) -> impl Future<Output = std::result::Result<(), Self::Error>> {
    let install = command == COPY_ID.as_bytes();
    if !install && command != UNIX_COMMAND.as_bytes() {
      return std::future::ready(session.channel_failure(id));
    }
    if let Err(error) = session.channel_success(id) {
      return std::future::ready(Err(error));
    }
    let stream = self.channels.remove(&id).unwrap().into_stream();
    let handle = session.handle();
    if install {
      let home = self.home.clone();
      tokio::spawn(async move {
        // Only run the fixed installer in the fixture's private home.
        let mut child = Command::new("sh")
          .args(["-c", COPY_ID])
          .env_clear()
          .env("HOME", home)
          .stdin(Stdio::piped())
          .kill_on_drop(true)
          .spawn()
          .unwrap();
        // Keep the channel open through the exit status.
        let mut input = stream.take(1024);
        tokio::io::copy(&mut input, &mut child.stdin.take().unwrap())
          .await
          .unwrap();
        let success = child.wait().await.unwrap().success();
        let _ = handle.exit_status_request(id, u32::from(!success)).await;
        let _ = handle.close(id).await;
      });
      return std::future::ready(Ok(()));
    }
    let mut config = ctl_agent::ConnectConfig::new(self.socket.clone());
    config.identity = Some(ctl_proto::RemoteIdentity {
      remote_id: self.remote_id.clone(),
      agent_version: env!("CARGO_PKG_VERSION").into(),
      build: None,
      bundle: None,
      ctmux_restart_supported: false,
      protocols: ctl_agent::agent_protocols(),
    });
    tokio::spawn(async move {
      let (read, write) = tokio::io::split(stream);
      let _ = ctl_agent::connect(read, write, &config).await;
      let _ = handle.close(id).await;
    });
    std::future::ready(Ok(()))
  }
}

async fn wait(viewer: &Viewer, until: impl Fn(&ViewerState) -> bool) -> Result<ViewerState> {
  let mut watch = viewer.inner.state.clone();
  let last = timeout(Duration::from_secs(10), watch.wait_for(until)).await??;
  Ok(last.clone())
}

async fn start() -> Result<(
  fixture::TestDaemon,
  u16,
  String,
  tokio::task::JoinHandle<()>,
)> {
  let daemon = fixture::TestDaemon::start().await?;
  daemon
    .create_echo_session(
      "mobile-shell",
      "mobile",
      ctmux_proto::TerminalSize {
        columns: 80,
        rows: 24,
        ..Default::default()
      },
    )
    .await?;
  let mut config = server::Config::default();
  config
    .keys
    .push(PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?);
  let socket = TcpListener::bind(("127.0.0.1", 0)).await?;
  let port = socket.local_addr()?.port();
  let secret = uuid::Uuid::new_v4().simple().to_string();
  let mut gateway = Gateway {
    socket: daemon.socket.clone(),
    home: daemon.directory.join("home"),
    secret: secret.clone(),
    remote_id: uuid::Uuid::new_v4().to_string(),
    channels: HashMap::new(),
  };
  let task = tokio::spawn(async move {
    gateway
      .run_on_socket(Arc::new(config), &socket)
      .await
      .unwrap();
  });
  Ok((daemon, port, secret, task))
}

fn device_key() -> Result<api::DeviceKey> {
  let key = SigningKey::from_slice(&[7; 32])?;
  let point = key.verifying_key().to_sec1_point(false);
  Ok(api::device_key(point.as_bytes(), move |data| {
    let signature: Signature = key.sign(&data);
    Box::pin(async move { signature.to_der().as_bytes().to_vec() })
  })?)
}

#[tokio::test]
async fn install_device_key_then_reconnect_without_the_password() -> Result<()> {
  let (mut daemon, port, secret, server) = start().await?;
  let address = "127.0.0.1".to_owned();
  let pin = api::host_fingerprint(address.clone(), port).await?;
  let key = device_key()?;
  let public = key.public_key()?;
  assert!(public.starts_with("ecdsa-sha2-nistp256 "));
  assert!(public.ends_with(" ctl-mobile"));
  let saved = key.open_host(address.clone(), port, "mobile".into(), pin.clone(), false)?;
  let bootstrap = api::open_host(address, port, "mobile".into(), pin, secret, None, false).await?;
  let file = daemon.directory.join("home/.ssh/authorized_keys");
  assert!(bootstrap.install_device_key(&key).await.is_err());
  assert!(saved.sessions().await.is_err());
  bootstrap.sessions().await?;
  assert!(!file.exists());
  let (verified, sessions) = bootstrap.install_device_key(&key).await?;
  assert_eq!(
    fs::metadata(file.parent().unwrap())?.permissions().mode() & 0o777,
    0o700
  );
  assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
  assert_eq!(fs::read_to_string(&file)?, format!("{public}\n"));
  assert_eq!(sessions[0].name, "mobile-shell");
  let (retry, _) = bootstrap.install_device_key(&key).await?;
  retry.disconnect().await;
  assert_eq!(fs::read_to_string(&file)?, format!("{public}\n"));
  bootstrap.disconnect().await;
  verified.disconnect().await;
  assert_eq!(verified.sessions().await?[0].name, "mobile-shell");
  assert_eq!(saved.sessions().await?[0].name, "mobile-shell");
  verified.disconnect().await;
  saved.disconnect().await;
  server.abort();
  let _ = server.await;
  daemon.shutdown().await
}

#[tokio::test]
async fn copy_id_preserves_other_keys_and_never_bypasses_restrictions() -> Result<()> {
  let (mut daemon, port, secret, server) = start().await?;
  let address = "127.0.0.1".to_owned();
  let pin = api::host_fingerprint(address.clone(), port).await?;
  let host = api::open_host(address, port, "mobile".into(), pin, secret, None, false).await?;
  host.sessions().await?;
  let key = device_key()?;
  let public = key.public_key()?;
  let ssh = daemon.directory.join("home/.ssh");
  fs::create_dir(&ssh)?;
  let file = ssh.join("authorized_keys");
  let existing =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA existing";
  fs::write(&file, existing)?;
  let (installed, _) = host.install_device_key(&key).await?;
  installed.disconnect().await;
  assert_eq!(
    fs::read_to_string(&file)?,
    format!("{existing}\n{public}\n")
  );
  let restricted = format!(
    "restrict,command=\"echo hello\" {}\r\n",
    public.trim_end_matches(" ctl-mobile")
  );
  fs::write(&file, &restricted)?;
  assert!(host.install_device_key(&key).await.is_err());
  assert_eq!(fs::read_to_string(&file)?, restricted);
  let other = daemon.directory.join("other");
  fs::rename(&file, &other)?;
  fs::write(&other, existing)?;
  std::os::unix::fs::symlink(&other, &file)?;
  assert!(host.install_device_key(&key).await.is_err());
  assert_eq!(fs::read_to_string(&other)?, existing);
  assert_eq!(host.sessions().await?[0].name, "mobile-shell");
  host.disconnect().await;
  server.abort();
  let _ = server.await;
  daemon.shutdown().await
}

#[tokio::test]
async fn watch_acquire_handoff_copy_and_reconnect() -> Result<()> {
  let (mut daemon, port, secret, server) = start().await?;
  let address = "127.0.0.1".to_owned();
  let pin = api::host_fingerprint(address.clone(), port).await?;
  let connect = |fingerprint| {
    api::open_host(
      address.clone(),
      port,
      "mobile".into(),
      fingerprint,
      secret.clone(),
      None,
      false,
    )
  };
  let rejected = connect("SHA256:changed".into()).await?;
  let error = rejected.transport.connect().await.err().unwrap();
  assert!(error.to_string().contains("host key changed"));
  assert!(!rejected.transport.is_retryable(&error));
  let host = connect(pin.clone()).await?;
  let item = host.sessions().await?.pop().unwrap();
  assert_eq!(item.name, "mobile-shell");
  let terminals = host.terminals(item.id).await?;
  assert_eq!(terminals.len(), 1);
  let viewer = host.attach(item.root).await?;
  viewer.resize(720, 960)?;
  let watch = wait(&viewer, |s| s.connected).await?;
  assert_eq!(watch.input, InputMode::Watch);
  viewer.input(watch.epoch, watch.revision, "blocked".into(), None, false)?;
  wait(&viewer, |s| s.message.is_some()).await?;
  viewer.action(Action::Acquire, watch.epoch, None)?;
  let owner = wait(&viewer, |s| s.input == InputMode::Owner).await?;
  viewer.input(owner.epoch, owner.revision, "hello\r".into(), None, false)?;
  timeout(Duration::from_secs(5), async {
    loop {
      viewer.action(Action::Live, owner.epoch, None).unwrap();
      viewer.find("mobile:hello".into(), false).unwrap();
      if viewer.selection().await.unwrap() == "mobile:hello" {
        break;
      }
      tokio::time::sleep(Duration::from_millis(30)).await;
    }
  })
  .await?;
  viewer.action(Action::Live, owner.epoch, None)?;
  let peer = connect(pin).await?;
  let second = peer.attach(terminals.into_iter().next().unwrap()).await?;
  second.action(Action::Acquire, 1, None)?;
  let request = wait(&viewer, |s| s.input == InputMode::Incoming).await?;
  viewer.action(Action::Decline, request.epoch, request.request_id)?;
  wait(&second, |s| {
    s.input == InputMode::Watch && s.message.is_some()
  })
  .await?;
  second.action(Action::Acquire, 1, None)?;
  let next = wait(&viewer, |s| {
    s.input == InputMode::Incoming && s.request_id != request.request_id
  })
  .await?;
  viewer.action(Action::Allow, next.epoch, next.request_id)?;
  wait(&second, |s| s.input == InputMode::Owner).await?;
  wait(&viewer, |s| s.input == InputMode::Watch).await?;
  peer.disconnect().await;
  let resumed = wait(&second, |s| s.connected && s.epoch > 1).await?;
  assert_eq!(resumed.input, InputMode::Watch);
  second.input(owner.epoch, owner.revision, "stale".into(), None, false)?;
  wait(&second, |s| {
    s.message.as_deref() == Some("Input dropped after reconnect")
  })
  .await?;
  viewer.close();
  second.close();
  host.disconnect().await;
  peer.disconnect().await;
  server.abort();
  let _ = server.await;
  daemon.shutdown().await
}

#[tokio::test]
async fn owner_typing_declines_a_borrow_and_lender_can_reclaim() -> Result<()> {
  let (mut daemon, port, secret, server) = start().await?;
  let address = "127.0.0.1".to_owned();
  let pin = api::host_fingerprint(address.clone(), port).await?;
  let host = api::open_host(address, port, "mobile".into(), pin, secret, None, false).await?;
  let item = host.sessions().await?.pop().unwrap();
  let mut agent = Pane::open(
    host.transport.as_ref(),
    &item.root.id,
    ctmux_proto::TerminalSize {
      columns: item.root.columns,
      rows: item.root.rows,
      ..Default::default()
    },
    ReconnectLeases::new(false, false),
    None,
    ConnectionMode::Startup,
  )
  .await?;
  let viewer = host.attach(item.root).await?;
  viewer.action(Action::Acquire, 1, None)?;
  let owner = wait(&viewer, |s| s.input == InputMode::Owner).await?;
  // The command is revision-bound. Wait until the agent has seen the grant.
  timeout(Duration::from_secs(3), async {
    while agent.control.state().leases().input.input_revision() != owner.revision {
      agent.wait_for_activity().await;
      agent.drain().await.unwrap();
    }
  })
  .await?;
  let loan = ctmux_proto::BorrowTimeout::IdleMs(30_000);
  agent.control.borrow_input(loan).await?;
  let request = wait(&viewer, |s| s.input == InputMode::Incoming).await?;
  assert_eq!(
    request.request.as_deref(),
    Some("borrow input until idle for 30s")
  );
  viewer.input(
    request.epoch,
    request.revision,
    "active\r".into(),
    None,
    false,
  )?;
  let active = wait(&viewer, |s| s.input == InputMode::Owner).await?;
  assert_eq!(active.revision, owner.revision);

  agent.control.borrow_input(loan).await?;
  let request = wait(&viewer, |s| s.input == InputMode::Incoming).await?;
  viewer.action(Action::Allow, request.epoch, request.request_id)?;
  let lent = wait(&viewer, |s| s.input == InputMode::Lent).await?;
  viewer.input(owner.epoch, owner.revision, "ignored".into(), None, false)?;
  wait(&viewer, |s| {
    s.input == InputMode::Lent && s.message.is_some()
  })
  .await?;
  viewer.action(Action::Acquire, lent.epoch, None)?;
  let reclaimed = wait(&viewer, |s| s.input == InputMode::Owner).await?;
  assert_ne!(reclaimed.revision, owner.revision);
  viewer.action(Action::Release, reclaimed.epoch, None)?;
  wait(&viewer, |s| s.input == InputMode::Watch).await?;
  viewer.close();
  agent.close().await;
  host.disconnect().await;
  server.abort();
  let _ = server.await;
  daemon.shutdown().await
}
