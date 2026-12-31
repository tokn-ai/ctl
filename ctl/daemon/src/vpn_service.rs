//! Owns independent VPN leases and serializes changes to their registry.

use std::collections::{BTreeMap, HashSet};
use std::future::{Future, poll_fn};
use std::io;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::task::{Context, Poll};

use ctl_ipc::{VpnConnection, VpnProvider, VpnSettings, VpnSnapshot, VpnState, VpnStatus};
use sha2::{Digest as _, Sha256};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::openconnect::{self, Metadata};
use crate::{tailscale, vpnd};

type Reply = oneshot::Sender<Result<VpnStatus, String>>;
const MAX_CONNECTIONS: usize = 16;
const MAX_WAITING_REPLIES: usize = 16;
enum Request {
  Start {
    source: Source,
    reply: Reply,
  },
  Stop {
    vpn_id: Option<String>,
    allow_openvpn: bool,
    reply: Reply,
  },
  List(oneshot::Sender<Result<VpnSnapshot, String>>),
  TailscaleSources(oneshot::Sender<Result<Vec<tailscale::PeerSource>, String>>),
  ForgetTailscaleIdentity {
    connection_id: String,
    reply: oneshot::Sender<Result<(), String>>,
  },
}

#[derive(Clone)]
pub(super) struct VpnService {
  requests: mpsc::Sender<Request>,
}

impl VpnService {
  #[cfg(test)]
  pub(super) async fn start(&self, env_file: PathBuf) -> Result<VpnStatus, String> {
    self.start_source(Source::EnvFile(env_file)).await
  }

  #[cfg(test)]
  pub(super) async fn start_connection(
    &self,
    connection: VpnConnection,
  ) -> Result<VpnStatus, String> {
    self.start_source(Source::Connection(connection)).await
  }

  async fn start_source(&self, source: Source) -> Result<VpnStatus, String> {
    let (reply, result) = oneshot::channel();
    self.request(Request::Start { source, reply }, result).await
  }

  pub(super) async fn start_and_list(
    &self,
    source: Source,
  ) -> Result<(VpnStatus, VpnSnapshot), String> {
    let status = self.start_source(source).await?;
    let snapshot = self.list().await?;
    let current = snapshot
      .connections
      .iter()
      .find(|item| item.vpn_id == status.vpn_id)
      .cloned()
      .ok_or_else(|| "VPN stopped during startup".to_owned())?;
    Ok((current, snapshot))
  }

  #[cfg(test)]
  pub(super) async fn stop(&self) -> Result<VpnStatus, String> {
    self
      .stop_for_contract(None, true)
      .await
      .map(|(status, _)| status)
  }

  #[cfg(test)]
  pub(super) async fn stop_id(&self, vpn_id: String) -> Result<VpnStatus, String> {
    self
      .stop_for_contract(Some(vpn_id), true)
      .await
      .map(|(status, _)| status)
  }

  pub(super) async fn stop_for_contract(
    &self,
    vpn_id: Option<String>,
    allow_openvpn: bool,
  ) -> Result<(VpnStatus, VpnSnapshot), String> {
    let (reply, result) = oneshot::channel();
    let released = self
      .request(
        Request::Stop {
          vpn_id,
          allow_openvpn,
          reply,
        },
        result,
      )
      .await?;
    Ok((released, self.list().await?))
  }

  #[cfg(test)]
  pub(super) async fn status(&self) -> Result<VpnStatus, String> {
    Ok(
      self
        .list()
        .await?
        .connections
        .into_iter()
        .next()
        .unwrap_or_default(),
    )
  }

  pub(super) async fn active_local_count(&self) -> Result<usize, String> {
    Ok(
      self
        .list()
        .await?
        .connections
        .iter()
        .filter(|status| {
          status.state != VpnState::Stopped && status.locally_connected != Some(false)
        })
        .count(),
    )
  }

  pub(super) async fn list(&self) -> Result<VpnSnapshot, String> {
    let (reply, result) = oneshot::channel();
    self.request(Request::List(reply), result).await
  }

  pub(super) async fn tailscale_sources(&self) -> Result<Vec<tailscale::PeerSource>, String> {
    let (reply, result) = oneshot::channel();
    self.request(Request::TailscaleSources(reply), result).await
  }

  pub(super) async fn forget_tailscale_identity(
    &self,
    connection_id: String,
  ) -> Result<(), String> {
    let (reply, result) = oneshot::channel();
    self
      .request(
        Request::ForgetTailscaleIdentity {
          connection_id,
          reply,
        },
        result,
      )
      .await
  }

  async fn request<T>(
    &self,
    request: Request,
    result: oneshot::Receiver<Result<T, String>>,
  ) -> Result<T, String> {
    self
      .requests
      .send(request)
      .await
      .map_err(|_| unavailable())?;
    result.await.map_err(|_| unavailable())?
  }
}

pub(super) struct VpnOwner {
  shutdown: Option<oneshot::Sender<()>>,
  task: Option<JoinHandle<()>>,
}

impl VpnOwner {
  pub(super) async fn shutdown(&mut self) {
    if let Some(shutdown) = self.shutdown.take() {
      let _ = shutdown.send(());
    }
    // Keep the handle owned while awaiting: cancelling this method must still
    // allow Drop to abort the actor and release every VPN lease.
    if let Some(task) = &mut self.task {
      let _ = task.await;
    }
    self.task = None;
  }
}

impl Drop for VpnOwner {
  fn drop(&mut self) {
    if let Some(task) = &self.task {
      task.abort();
    }
  }
}

pub(super) fn spawn() -> (VpnService, VpnOwner) {
  spawn_with(vpnd::start)
}

pub(super) struct Config {
  pub(super) settings: VpnSettings,
  pub(super) connection_id: Option<String>,
  pub(super) metadata: Metadata,
  pub(super) cancellation: Option<oneshot::Receiver<()>>,
}

impl Config {
  fn cancellation(&mut self) -> oneshot::Sender<()> {
    let (cancel, cancellation) = oneshot::channel();
    self.cancellation = Some(cancellation);
    cancel
  }

  pub(super) fn provider(&self) -> VpnProvider {
    match self.settings {
      VpnSettings::Openconnect { .. } => VpnProvider::Openconnect,
      VpnSettings::Openvpn { .. } => VpnProvider::Openvpn,
      VpnSettings::Tailscale { .. } => VpnProvider::Tailscale,
    }
  }
}

fn unavailable() -> String {
  "ctld VPN service is shutting down".to_owned()
}

pub(super) trait Lease: Send {
  fn status(&self) -> VpnStatus;
  fn tailscale_source(&self) -> Option<tailscale::PeerSource> {
    None
  }
  fn exited(&mut self) -> impl Future<Output = io::Result<()>> + Send;
  fn shutdown(&mut self) -> impl Future<Output = ()> + Send;
}

pub(super) enum Source {
  EnvFile(PathBuf),
  Connection(VpnConnection),
}

#[derive(PartialEq, Eq)]
enum Identity {
  EnvFile(PathBuf),
  Cleanup(String),
  Connection {
    connection_id: String,
    fingerprint: String,
  },
}

impl Identity {
  fn connection_id(&self) -> Option<String> {
    match self {
      Self::EnvFile(_) => None,
      Self::Cleanup(connection_id) | Self::Connection { connection_id, .. } => {
        Some(connection_id.clone())
      }
    }
  }
}

struct Prepared {
  identity: Identity,
  config: Config,
}

type Preparation = Pin<Box<dyn Future<Output = Result<Prepared, String>> + Send>>;
type Cleanup = Pin<Box<dyn Future<Output = ()> + Send>>;

enum Phase<L, S> {
  Preparing(Preparation),
  Starting(Pin<Box<S>>),
  Connected(L),
  Stopping(Cleanup),
}

struct Entry<L, S> {
  identity: Option<Identity>,
  env_paths: HashSet<PathBuf>,
  metadata: Metadata,
  provider: VpnProvider,
  cancellation: Option<oneshot::Sender<()>>,
  phase: Phase<L, S>,
  replies: Vec<Reply>,
}

impl<L: Lease, S> Entry<L, S> {
  fn status(&self, vpn_id: &str) -> VpnStatus {
    let mut status = match &self.phase {
      Phase::Connected(lease) => lease.status(),
      Phase::Preparing(_) | Phase::Starting(_) => VpnStatus {
        state: VpnState::Starting,
        ..VpnStatus::default()
      },
      Phase::Stopping(_) => VpnStatus {
        state: VpnState::Stopping,
        ..VpnStatus::default()
      },
    };
    status.vpn_id.get_or_insert_with(|| vpn_id.to_owned());
    status.connection_id = self.identity.as_ref().and_then(Identity::connection_id);
    status.locally_connected = Some(!matches!(self.phase, Phase::Stopping(_)));
    status.provider = self.provider;
    if self.provider == VpnProvider::Openconnect {
      status.vpn_url.clone_from(&self.metadata.vpn_url);
      status.username.clone_from(&self.metadata.username);
    }
    status
  }

  fn join_start(&mut self, vpn_id: &str, replies: Vec<Reply>) {
    for reply in replies {
      match self.phase {
        Phase::Connected(_) => {
          let _ = reply.send(Ok(self.status(vpn_id)));
        }
        Phase::Stopping(_) => {
          let _ = reply.send(Err("VPN is stopping; wait before starting it again".into()));
        }
        _ => push_reply(&mut self.replies, reply),
      }
    }
  }
}

enum Event<L> {
  Prepared(Result<Box<Prepared>, String>),
  Started(io::Result<L>),
  Exited(io::Result<()>),
  Stopped,
}

struct Registry<L, F, S> {
  entries: BTreeMap<String, Entry<L, S>>,
  start: F,
}

impl<L, F, S> Registry<L, F, S>
where
  L: Lease + 'static,
  F: Fn(Config) -> S,
  S: Future<Output = io::Result<L>> + Send + 'static,
{
  fn new(start: F) -> Self {
    Self {
      entries: BTreeMap::new(),
      start,
    }
  }

  fn snapshot(&self) -> VpnSnapshot {
    VpnSnapshot {
      connections: self
        .entries
        .iter()
        .map(|(id, entry)| entry.status(id))
        .collect(),
      supports_multiple: true,
      ..VpnSnapshot::default()
    }
  }

  fn start(&mut self, source: Source, reply: Reply) {
    match source {
      Source::Connection(connection) => match prepare_connection(connection) {
        Ok(prepared) => self.start_prepared(prepared, reply),
        Err(error) => {
          let _ = reply.send(Err(error));
        }
      },
      Source::EnvFile(path) => {
        if let Some((id, entry)) = self
          .entries
          .iter_mut()
          .find(|(_, entry)| entry.env_paths.contains(&path))
        {
          entry.join_start(id, vec![reply]);
          return;
        }
        if self.entries.len() >= MAX_CONNECTIONS {
          let _ = reply.send(Err(
            "At most 16 VPN connections can be active or starting".into(),
          ));
          return;
        }
        let id = format!("env-{}", uuid::Uuid::new_v4().simple());
        let env_paths = HashSet::from([path.clone()]);
        let future = Box::pin(async move {
          let (path, config) = openconnect::read_file(path)
            .await
            .map_err(|error| error.to_string())?;
          Ok(Prepared {
            identity: Identity::EnvFile(path),
            config,
          })
        });
        self.entries.insert(
          id,
          Entry {
            identity: None,
            env_paths,
            metadata: Metadata::default(),
            provider: VpnProvider::Openconnect,
            cancellation: None,
            phase: Phase::Preparing(future),
            replies: vec![reply],
          },
        );
      }
    }
  }

  fn start_prepared(&mut self, mut prepared: Prepared, reply: Reply) {
    let id = prepared
      .identity
      .connection_id()
      .expect("saved connection has an ID");
    if let Some(entry) = self.entries.get_mut(&id) {
      if matches!(entry.phase, Phase::Stopping(_))
        || entry.identity.as_ref() == Some(&prepared.identity)
      {
        entry.join_start(&id, vec![reply]);
      } else {
        let _ = reply.send(Err(
          "VPN settings changed; stop this connection before starting it again".into(),
        ));
      }
      return;
    }
    if self.entries.len() >= MAX_CONNECTIONS {
      let _ = reply.send(Err(
        "At most 16 VPN connections can be active or starting".into(),
      ));
      return;
    }
    let metadata = prepared.config.metadata.clone();
    let provider = prepared.config.provider();
    let cancellation = Some(prepared.config.cancellation());
    self.entries.insert(
      id,
      Entry {
        identity: Some(prepared.identity),
        env_paths: HashSet::new(),
        metadata,
        provider,
        cancellation,
        phase: Phase::Starting(Box::pin((self.start)(prepared.config))),
        replies: vec![reply],
      },
    );
  }

  fn stop(&mut self, vpn_id: Option<String>, allow_openvpn: bool, reply: Reply) {
    let id = if let Some(id) = vpn_id {
      id
    } else {
      let mut visible = self
        .entries
        .iter()
        .filter(|(_, entry)| allow_openvpn || entry.provider != VpnProvider::Openvpn);
      let first = visible.next().map(|(id, _)| id.clone());
      if visible.next().is_some() {
        let _ = reply.send(Err(
          "Multiple VPN connections are active; specify a VPN ID to disconnect".into(),
        ));
        return;
      }
      first.unwrap_or_default()
    };
    let id = if self.entries.contains_key(&id) {
      id
    } else {
      self
        .entries
        .iter()
        .find(|(key, entry)| entry.status(key).vpn_id.as_deref() == Some(&id))
        .map_or(id.clone(), |(key, _)| key.clone())
    };
    if !allow_openvpn
      && self
        .entries
        .get(&id)
        .is_some_and(|entry| entry.provider == VpnProvider::Openvpn)
    {
      let _ = reply.send(Err("OpenVPN requires an updated ctld client".into()));
      return;
    }
    self.stop_entry(&id, Some(reply));
  }

  fn forget_identity<C, T>(
    &mut self,
    connection_id: String,
    reply: oneshot::Sender<Result<(), String>>,
    forget: &C,
  ) where
    C: Fn(String) -> T,
    T: Future<Output = Result<(), String>> + Send + 'static,
  {
    if self.entries.contains_key(&connection_id) {
      let _ = reply.send(Err(
        "Stop the Tailscale connection before forgetting its identity".into(),
      ));
      return;
    }
    if self.entries.len() >= MAX_CONNECTIONS {
      let _ = reply.send(Err(
        "At most 16 VPN operations can be active at once".into(),
      ));
      return;
    }
    let cleanup = (forget)(connection_id.clone());
    self.entries.insert(
      connection_id.clone(),
      Entry {
        identity: Some(Identity::Cleanup(connection_id)),
        env_paths: HashSet::new(),
        metadata: Metadata::default(),
        provider: VpnProvider::Tailscale,
        cancellation: None,
        phase: Phase::Stopping(Box::pin(async move {
          let _ = reply.send(cleanup.await);
        })),
        replies: Vec::new(),
      },
    );
  }

  fn stop_entry(&mut self, id: &str, reply: Option<Reply>) {
    let Some(mut entry) = self.entries.remove(id) else {
      if let Some(reply) = reply {
        let _ = reply.send(Ok(VpnStatus::default()));
      }
      return;
    };
    match entry.phase {
      Phase::Connected(mut lease) => {
        entry.phase = Phase::Stopping(Box::pin(async move {
          lease.shutdown().await;
        }));
        if let Some(reply) = reply {
          push_reply(&mut entry.replies, reply);
        }
        self.entries.insert(id.to_owned(), entry);
      }
      Phase::Stopping(future) => {
        entry.phase = Phase::Stopping(future);
        if let Some(reply) = reply {
          push_reply(&mut entry.replies, reply);
        }
        self.entries.insert(id.to_owned(), entry);
      }
      Phase::Starting(future) if entry.cancellation.is_some() => {
        let _ = entry.cancellation.take().unwrap().send(());
        answer(&mut entry.replies, Err("VPN startup was cancelled".into()));
        entry.phase = Phase::Stopping(Box::pin(async move {
          if let Ok(mut lease) = future.await {
            lease.shutdown().await;
          }
        }));
        if let Some(reply) = reply {
          push_reply(&mut entry.replies, reply);
        }
        self.entries.insert(id.to_owned(), entry);
      }
      Phase::Preparing(_) | Phase::Starting(_) => {
        answer(&mut entry.replies, Err("VPN startup was cancelled".into()));
        if let Some(reply) = reply {
          let _ = reply.send(Ok(VpnStatus::default()));
        }
      }
    }
  }

  fn poll_event(&mut self, cx: &mut Context<'_>) -> Poll<(String, Event<L>)> {
    for (id, entry) in &mut self.entries {
      let event = match &mut entry.phase {
        Phase::Preparing(future) => future
          .as_mut()
          .poll(cx)
          .map(|result| Event::Prepared(result.map(Box::new))),
        Phase::Starting(future) => future.as_mut().poll(cx).map(Event::Started),
        Phase::Stopping(future) => future.as_mut().poll(cx).map(|()| Event::Stopped),
        Phase::Connected(lease) => pin!(lease.exited()).poll(cx).map(Event::Exited),
      };
      if let Poll::Ready(event) = event {
        return Poll::Ready((id.clone(), event));
      }
    }
    Poll::Pending
  }

  fn event(&mut self, id: String, event: Event<L>) {
    let mut entry = self
      .entries
      .remove(&id)
      .expect("completed operation has an owner");
    match event {
      Event::Prepared(Ok(mut prepared)) => {
        if let Some((other_id, other)) = self
          .entries
          .iter_mut()
          .find(|(_, other)| other.identity.as_ref() == Some(&prepared.identity))
        {
          other.join_start(other_id, entry.replies);
          return;
        }
        if let Identity::EnvFile(path) = &prepared.identity {
          entry.env_paths.insert(path.clone());
        }
        entry.identity = Some(prepared.identity);
        entry.metadata = prepared.config.metadata.clone();
        entry.provider = prepared.config.provider();
        entry.cancellation = Some(prepared.config.cancellation());
        entry.phase = Phase::Starting(Box::pin((self.start)(prepared.config)));
      }
      Event::Prepared(Err(error)) => {
        answer(&mut entry.replies, Err(error));
        return;
      }
      Event::Started(Ok(lease)) => {
        entry.cancellation = None;
        entry.phase = Phase::Connected(lease);
        let status = entry.status(&id);
        answer(&mut entry.replies, Ok(status));
      }
      Event::Started(Err(error)) => {
        answer(
          &mut entry.replies,
          Err(format!("could not start VPN: {error}")),
        );
        return;
      }
      Event::Exited(result) => {
        if result.is_err() {
          ctl_core::observability::diagnostic_event(
            "4b96d310-88bf-45e1-9dfd-6ed911d56c1a",
            ctl_core::observability::Event::VpnMonitor,
            ctl_core::observability::Level::Warn,
            ctl_core::observability::Context::default(),
            ctl_core::observability::Outcome::Failed,
            None,
            None,
          );
        }
        self.entries.insert(id.clone(), entry);
        self.stop_entry(&id, None);
        return;
      }
      Event::Stopped => {
        answer(&mut entry.replies, Ok(VpnStatus::default()));
        return;
      }
    }
    self.entries.insert(id, entry);
  }

  async fn shutdown(mut self) {
    let ids: Vec<_> = self.entries.keys().cloned().collect();
    for id in ids {
      self.stop_entry(&id, None);
    }
    while !self.entries.is_empty() {
      let (id, event) = poll_fn(|cx| self.poll_event(cx)).await;
      self.event(id, event);
    }
  }
}

fn prepare_connection(connection: VpnConnection) -> Result<Prepared, String> {
  connection.validate()?;
  // Editing credentials or the display name does not invalidate a live
  // connection. Changes affecting the route require a stop before reuse.
  let (metadata, routing) = match &connection.settings {
    VpnSettings::Openconnect {
      url,
      username,
      auth_method,
      target_ip,
      ..
    } => {
      let metadata = Metadata::new(url, username).map_err(|error| error.to_string())?;
      let gateway = if url.starts_with("https://") {
        url.clone()
      } else {
        format!("https://{url}")
      };
      (
        metadata,
        serde_json::json!(["openconnect", gateway, username, auth_method, target_ip]),
      )
    }
    VpnSettings::Openvpn { config, .. } => {
      let public = ctl_ipc::openvpn_profile::public_settings(config)?;
      (Metadata::default(), serde_json::json!(["openvpn", public]))
    }
    VpnSettings::Tailscale {
      hostname,
      accept_routes,
    } => (
      Metadata::default(),
      serde_json::json!(["tailscale", hostname, accept_routes]),
    ),
  };
  let identity = Identity::Connection {
    connection_id: connection.connection_id.clone(),
    fingerprint: hex::encode(Sha256::digest(routing.to_string())),
  };
  let config = Config {
    settings: connection.settings,
    connection_id: Some(connection.connection_id),
    metadata,
    cancellation: None,
  };
  Ok(Prepared { identity, config })
}

fn answer(replies: &mut Vec<Reply>, result: Result<VpnStatus, String>) {
  if let Some(last) = replies.pop() {
    for reply in replies.drain(..) {
      let _ = reply.send(result.clone());
    }
    let _ = last.send(result);
  }
}

fn push_reply(replies: &mut Vec<Reply>, reply: Reply) {
  if replies.len() < MAX_WAITING_REPLIES {
    replies.push(reply);
  } else {
    let _ = reply.send(Err(
      "Too many pending requests for this VPN connection".into(),
    ));
  }
}

fn spawn_with<L, F, S>(start: F) -> (VpnService, VpnOwner)
where
  L: Lease + 'static,
  F: Fn(Config) -> S + Send + 'static,
  S: Future<Output = io::Result<L>> + Send + 'static,
{
  spawn_with_forget(start, |connection_id: String| async move {
    tailscale::forget_identity(&connection_id)
      .await
      .map_err(|error| error.to_string())
  })
}

fn spawn_with_forget<L, F, S, C, T>(start: F, forget: C) -> (VpnService, VpnOwner)
where
  L: Lease + 'static,
  F: Fn(Config) -> S + Send + 'static,
  S: Future<Output = io::Result<L>> + Send + 'static,
  C: Fn(String) -> T + Send + 'static,
  T: Future<Output = Result<(), String>> + Send + 'static,
{
  let (requests, mut receiver) = mpsc::channel(16);
  let (shutdown, mut shutdown_receiver) = oneshot::channel();
  let task = tokio::spawn(async move {
    let mut registry = Registry::new(start);
    loop {
      tokio::select! {
        biased;
        _ = &mut shutdown_receiver => break,
        (id, event) = poll_fn(|cx| registry.poll_event(cx)) => registry.event(id, event),
        request = receiver.recv() => match request {
          Some(Request::Start { source, reply }) => registry.start(source, reply),
          Some(Request::Stop { vpn_id, allow_openvpn, reply }) => registry.stop(vpn_id, allow_openvpn, reply),
          Some(Request::List(reply)) => {
            let _ = reply.send(Ok(registry.snapshot()));
          }
          Some(Request::TailscaleSources(reply)) => {
            let sources = registry.entries.values().filter_map(|entry| match &entry.phase {
              Phase::Connected(lease) => lease.tailscale_source(),
              _ => None,
            }).collect();
            let _ = reply.send(Ok(sources));
          }
          Some(Request::ForgetTailscaleIdentity { connection_id, reply }) => {
            registry.forget_identity(connection_id, reply, &forget);
          }
          None => break,
        }
      }
    }
    registry.shutdown().await;
  });
  (
    VpnService { requests },
    VpnOwner {
      shutdown: Some(shutdown),
      task: Some(task),
    },
  )
}

#[cfg(test)]
mod tests;
