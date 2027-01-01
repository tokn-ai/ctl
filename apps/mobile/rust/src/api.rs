//! Commands and small state updates only. Frames stay on the native side.
use crate::{frb_generated::StreamSink, runtime, ssh};
use ctmux_client::{
  session::{CreateSessionRequest, SessionClient, SessionId},
  view::ViewClient,
};
use ctmux_proto::{SessionInfo, SessionStatus, TerminalSize};
use ctmux_terminal::transport::Transport;
use flutter_rust_bridge::{DartFnFuture, frb};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

#[frb(opaque)]
pub struct Host {
  pub(crate) transport: Arc<ssh::Ssh>,
}

#[frb(opaque)]
pub struct DeviceKey {
  inner: ssh::DeviceKey,
}

pub fn device_key(
  point: &[u8],
  sign: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>> + Send + Sync + 'static,
) -> Result<DeviceKey, String> {
  let inner = ssh::DeviceKey::new(point, sign).map_err(|e| e.to_string())?;
  Ok(DeviceKey { inner })
}

impl DeviceKey {
  pub fn public_key(&self) -> Result<String, String> {
    self.inner.public.to_openssh().map_err(|e| e.to_string())
  }

  pub fn open_host(
    &self,
    host: String,
    port: u16,
    user: String,
    fingerprint: String,
    windows: bool,
  ) -> Result<Host, String> {
    validate_host(&host, port, &user, &fingerprint)?;
    let transport = Arc::new(ssh::Ssh::new(
      host,
      port,
      user,
      ssh::Credentials::Device(self.inner.clone()),
      fingerprint,
      windows,
    ));
    Ok(Host { transport })
  }
}

pub struct Session {
  pub id: String,
  pub name: String,
  pub running: bool,
  pub viewers: Option<u32>,
  pub root: Terminal,
}

pub struct Terminal {
  pub id: String,
  pub name: String,
  pub columns: u16,
  pub rows: u16,
}

fn session(info: SessionInfo, viewers: Option<u32>) -> Session {
  Session {
    id: info.session_id,
    name: info.name.clone(),
    running: info.status == SessionStatus::Running,
    viewers,
    root: Terminal {
      id: info.terminal_id,
      name: info.name,
      columns: info.terminal_size.columns,
      rows: info.terminal_size.rows,
    },
  }
}

pub async fn host_fingerprint(host: String, port: u16) -> Result<String, String> {
  ssh::probe(&host, port).await.map_err(|e| e.to_string())
}

fn validate_host(host: &str, port: u16, user: &str, fingerprint: &str) -> Result<(), String> {
  if host.trim().is_empty() || user.trim().is_empty() || port == 0 || fingerprint.is_empty() {
    return Err("Enter a host, valid port and username, then verify the SSH fingerprint".into());
  }
  Ok(())
}

pub async fn open_host(
  host: String,
  port: u16,
  user: String,
  fingerprint: String,
  password: String,
  private_key: Option<String>,
  windows: bool,
) -> Result<Host, String> {
  validate_host(&host, port, &user, &fingerprint)?;
  let credentials =
    tokio::task::spawn_blocking(move || ssh::Credentials::parse(password, private_key))
      .await
      .map_err(|e| e.to_string())?
      .map_err(|e| e.to_string())?;
  let transport = Arc::new(ssh::Ssh::new(
    host,
    port,
    user,
    credentials,
    fingerprint,
    windows,
  ));
  Ok(Host { transport })
}

async fn exchange<T>(job: impl Future<Output = ctmux_terminal::Result<T>>) -> Result<T, String> {
  timeout(Duration::from_secs(30), job)
    .await
    .map_err(|_| "The remote host did not respond in time".to_owned())?
    .map_err(|e| e.to_string())
}

impl Host {
  /// Return a device session only after a new, pinned SSH connection can
  /// sign in with the key and list sessions on the same ctl-agent.
  pub async fn install_device_key(&self, key: &DeviceKey) -> Result<(Host, Vec<Session>), String> {
    let transport = exchange(self.transport.install_device_key(&key.inner)).await?;
    let device = Host {
      transport: Arc::new(transport),
    };
    match device.sessions().await {
      Ok(sessions) => Ok((device, sessions)),
      Err(error) => {
        device.disconnect().await;
        Err(error)
      }
    }
  }

  pub async fn sessions(&self) -> Result<Vec<Session>, String> {
    exchange(async {
      let client = SessionClient::new(
        self.transport.connect().await?,
        self.transport.client_identity(),
      );
      Ok(
        client
          .list_with_clients()
          .await?
          .into_iter()
          .map(|usage| {
            let viewers = usage
              .clients
              .map(|clients| clients.len().try_into().unwrap_or(u32::MAX));
            session(usage.session, viewers)
          })
          .collect(),
      )
    })
    .await
  }

  pub async fn create(&self, name: String) -> Result<Session, String> {
    exchange(async {
      let client = SessionClient::new(
        self.transport.connect().await?,
        self.transport.client_identity(),
      );
      let info = client
        .create(CreateSessionRequest {
          name: Some(name),
          cwd: None,
          command: Vec::new(),
          terminal_size: TerminalSize {
            columns: 80,
            rows: 24,
            ..Default::default()
          },
        })
        .await?;
      Ok(session(info, Some(0)))
    })
    .await
  }

  pub async fn terminals(&self, session_id: String) -> Result<Vec<Terminal>, String> {
    exchange(async {
      let client = ViewClient::new(
        self.transport.connect().await?,
        self.transport.client_identity(),
      );
      let view = client.get(SessionId(session_id)).await?;
      Ok(
        view
          .terminals
          .into_iter()
          .map(|terminal| Terminal {
            id: terminal.terminal_id,
            name: terminal.name,
            columns: terminal.terminal_size.columns,
            rows: terminal.terminal_size.rows,
          })
          .collect(),
      )
    })
    .await
  }

  pub async fn attach(&self, terminal: Terminal) -> Result<Viewer, String> {
    let inner = exchange(runtime::open(self.transport.clone(), terminal)).await?;
    Ok(Viewer { inner })
  }

  pub async fn disconnect(&self) {
    self.transport.reset().await;
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
  Watch,
  Requesting,
  Owner,
  Incoming,
  Lent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
  clippy::struct_excessive_bools,
  reason = "orthogonal connection and selection flags for Flutter"
)]
pub struct ViewerState {
  pub connected: bool,
  pub ended: bool,
  pub input: InputMode,
  pub requester: Option<String>,
  pub request: Option<String>,
  pub request_id: Option<u64>,
  pub remaining_ms: u32,
  pub revision: u64,
  pub epoch: u32,
  pub reviewing: bool,
  pub has_selection: bool,
  pub history: Option<String>,
  pub message: Option<String>,
  pub surface_error: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
  Acquire,
  Allow,
  Decline,
  Cancel,
  Release,
  Live,
  Reconnect,
}

#[derive(Clone, Copy, Debug)]
pub enum Touch {
  Start,
  Extend,
  Finish,
}

#[derive(Clone, Copy, Debug)]
pub enum Key {
  Esc,
  Tab,
  Enter,
  Backspace,
  Up,
  Down,
  Left,
  Right,
  Home,
  End,
  Delete,
  PageUp,
  PageDown,
}

#[frb(opaque)]
pub struct Viewer {
  pub(crate) inner: runtime::Handle,
}

impl Viewer {
  #[frb(sync)]
  pub fn id(&self) -> u32 {
    self.inner.id
  }

  pub async fn states(&self, sink: StreamSink<ViewerState>) {
    let mut rx = self.inner.state.clone();
    loop {
      let update = rx.borrow_and_update().clone();
      if sink.add(update).is_err() || rx.changed().await.is_err() {
        break;
      }
    }
  }

  #[frb(sync)]
  pub fn action(&self, action: Action, epoch: u32, request_id: Option<u64>) -> Result<(), String> {
    self
      .inner
      .send(runtime::Command::Action(action, epoch, request_id))
  }

  #[frb(sync)]
  pub fn input(
    &self,
    epoch: u32,
    revision: u64,
    text: String,
    key: Option<Key>,
    paste: bool,
  ) -> Result<(), String> {
    if text.len() > 64 * 1024 {
      return Err("Paste up to 64 KiB at a time".into());
    }
    self.inner.send(runtime::Command::Input {
      epoch,
      revision,
      text,
      key,
      paste,
    })
  }

  #[frb(sync)]
  pub fn resize(&self, width: u32, height: u32) -> Result<(), String> {
    self.inner.send(runtime::Command::Resize(width, height))
  }

  #[frb(sync)]
  pub fn gesture(&self, dx: f32, dy: f32, scale: f32) -> Result<(), String> {
    self.inner.send(runtime::Command::Gesture { dx, dy, scale })
  }

  #[frb(sync)]
  pub fn select(&self, phase: Touch, x: f32, y: f32) -> Result<(), String> {
    self.inner.send(runtime::Command::Select(phase, x, y))
  }

  #[frb(sync)]
  pub fn find(&self, text: String, previous: bool) -> Result<(), String> {
    self.inner.send(runtime::Command::Find(text, previous))
  }

  pub async fn selection(&self) -> Result<String, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    self.inner.send(runtime::Command::Copy(tx))?;
    rx.await.map_err(|_| "Viewer closed".to_owned())
  }

  #[frb(sync)]
  pub fn close(&self) {
    self.inner.close();
  }
}
