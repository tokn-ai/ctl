//! Owns independent VPN leases and serializes changes to their registry.

use std::collections::{BTreeMap, HashSet};
use std::future::{Future, poll_fn};
use std::io;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use ctl_ipc::{VpnConnection, VpnProvider, VpnSettings, VpnSnapshot, VpnState, VpnStatus};
use tokio::sync::{OnceCell, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::openconnect::{self, Metadata};
use crate::vpn_engine::{self, ContainerEngine};
use crate::{openvpn, tailscale};

type Reply = oneshot::Sender<Result<VpnStatus, String>>;
type PendingDiscovery = OnceCell<Result<crate::vpn_container::Inventory<VpnStatus>, String>>;
type LocalSnapshot = (VpnSnapshot, Arc<PendingDiscovery>);
const MAX_CONNECTIONS: usize = 16;
const MAX_WAITING_REPLIES: usize = 16;
// Leave time to return a warning inside the five-second status request even
// when the first scan must probe several Windows and WSL engines.
const DISCOVERY_TIMEOUT: Duration = Duration::from_millis(4750);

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
  List(oneshot::Sender<Result<LocalSnapshot, String>>),
  TailscaleSources(oneshot::Sender<Result<Vec<tailscale::PeerSource>, String>>),
  ForgetTailscaleIdentity {
    connection_id: String,
    reply: oneshot::Sender<Result<(), String>>,
  },
}

#[derive(Clone)]
pub(super) struct VpnService {
  requests: mpsc::Sender<Request>,
  discover_containers: bool,
  #[cfg(test)]
  fixture_engine: Option<ContainerEngine>,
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
    let mut status = self.start_source(source).await?;
    let snapshot = self.list().await?;
    // Rejoining an existing lease can return its cached startup state. Always
    // use the current probe of the same container for the action reply too.
    if let Some(id) = &status.container_id {
      if let Some(observed) = snapshot
        .connections
        .iter()
        .find(|item| item.container_id.as_ref() == Some(id))
      {
        status.clone_from(observed);
      } else {
        mark_unverified(&mut status);
      }
    }
    Ok((status, snapshot))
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

  #[cfg(all(test, unix))]
  pub(super) fn disable_discovery_for_test(&mut self) {
    self.discover_containers = false;
  }

  pub(super) async fn stop_for_contract(
    &self,
    vpn_id: Option<String>,
    allow_openvpn: bool,
  ) -> Result<(VpnStatus, VpnSnapshot), String> {
    let (mut local, _) = self.local_list().await?;
    local
      .connections
      .retain(|status| allow_openvpn || status.provider != VpnProvider::Openvpn);
    let selected = vpn_id.clone().or_else(|| {
      (local.connections.len() == 1)
        .then(|| local.connections[0].vpn_id.clone())
        .flatten()
    });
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
    // One post-release scan supplies the action reply and the wire snapshot.
    // Releasing one daemon's interest does not promise global disconnection.
    let snapshot = self.list().await?;
    if self.discover_containers
      && let Some(id) = selected
    {
      if let Some(status) = snapshot.connections.iter().find(|status| {
        status.vpn_id.as_deref() == Some(&id)
          && (allow_openvpn || status.provider != VpnProvider::Openvpn)
      }) {
        let mut status = status.clone();
        if status.locally_connected == Some(false) && status.state != VpnState::Stopped {
          status.message = Some(
            "This ctld no longer keeps the VPN active. The shared container can run until the last heartbeat expires.".into(),
          );
        }
        return Ok((status, snapshot));
      }
      if !snapshot.discovery_warnings.is_empty() {
        return Ok((released_without_inventory(&local, &id)?, snapshot));
      }
    }
    Ok((released, snapshot))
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

  // A daemon restart releases only this owner's leases. Passive component
  // checks should never have to wake WSL or wait for a container engine.
  pub(super) async fn active_local_count(&self) -> Result<usize, String> {
    let (snapshot, _) = self.local_list().await?;
    Ok(
      snapshot
        .connections
        .iter()
        .filter(|status| {
          status.state != VpnState::Stopped && status.locally_connected != Some(false)
        })
        .count(),
    )
  }

  pub(super) async fn list(&self) -> Result<VpnSnapshot, String> {
    let (mut snapshot, discovery) = self.local_list().await?;
    if !self.discover_containers {
      return Ok(snapshot);
    }
    let discovered = discovery
      .get_or_init(|| async {
        tokio::time::timeout(DISCOVERY_TIMEOUT, self.discover(&snapshot.connections))
          .await
          .map_err(|_| "Checking Docker or Podman timed out. Refresh to retry.".to_owned())?
      })
      .await;
    // Only a fresh observation of the same immutable container can establish
    // readiness. Failed inspections leave just those leases unverified.
    for status in &mut snapshot.connections {
      if status.container_id.is_some() {
        mark_unverified(status);
      }
    }
    match discovered {
      Ok(inventory) => {
        if inventory.incomplete {
          snapshot
            .discovery_warnings
            .push("Some VPN containers could not be checked. Refresh to retry.".into());
        }
        merge_discovered(&mut snapshot, inventory.items.clone());
      }
      Err(error) => snapshot
        .discovery_warnings
        .push(format!("Could not discover shared VPN containers: {error}")),
    }
    Ok(snapshot)
  }

  async fn engine(&self) -> io::Result<ContainerEngine> {
    #[cfg(test)]
    if let Some(engine) = &self.fixture_engine {
      return Ok(engine.clone());
    }
    vpn_engine::find_engine().await
  }

  async fn discover(
    &self,
    local: &[VpnStatus],
  ) -> Result<crate::vpn_container::Inventory<VpnStatus>, String> {
    let engine = self.engine().await.map_err(|error| error.to_string())?;
    let mut inventory = crate::vpn_container::list(&engine, local, observe_container)
      .await
      .map_err(|error| error.to_string())?;
    inventory.items.sort_by(|left, right| {
      left
        .vpn_id
        .cmp(&right.vpn_id)
        .then_with(|| left.container_id.cmp(&right.container_id))
    });
    Ok(inventory)
  }

  async fn local_list(&self) -> Result<LocalSnapshot, String> {
    let (reply, result) = oneshot::channel();
    self.request(Request::List(reply), result).await
  }

  // Copy only active leases. Peer queries run outside the actor and never
  // enumerate unrelated engines, start a container, or acquire an interest.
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

fn mark_unverified(status: &mut VpnStatus) {
  // Retain the lease identity and last known phase for the UI. A cached
  // endpoint or login link must never authorize a new connection.
  status.status_unavailable = true;
  status.running = false;
  status.endpoint = None;
  status.auth_url = None;
  status.message = None;
}

fn released_without_inventory(local: &VpnSnapshot, id: &str) -> Result<VpnStatus, String> {
  let Some(previous) = local
    .connections
    .iter()
    .find(|status| status.vpn_id.as_deref() == Some(id))
  else {
    return Err(
      "This ctld has no connection to release; shared VPN status could not be checked".into(),
    );
  };
  let mut status = previous.clone();
  status.locally_connected = Some(false);
  mark_unverified(&mut status);
  status.message = Some(
    "This ctld released the VPN. Refresh when the container engine is available to check whether the VPN is still shared.".into(),
  );
  Ok(status)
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
    // allow Drop to abort the actor and release every container lease.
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
  let (mut service, owner) = spawn_with(start_provider);
  service.discover_containers = true;
  (service, owner)
}

enum Config {
  Tun(openconnect::Config),
  Tailscale(tailscale::Config),
}

impl Config {
  fn cancellation(&mut self) -> oneshot::Sender<()> {
    match self {
      Self::Tun(config) => {
        let (cancel, cancellation) = oneshot::channel();
        config.cancellation = Some(cancellation);
        cancel
      }
      Self::Tailscale(config) => {
        let (cancel, cancellation) = oneshot::channel();
        config.cancellation = Some(cancellation);
        cancel
      }
    }
  }
  fn metadata(&self) -> Metadata {
    match self {
      Self::Tun(config) => config.metadata.clone(),
      Self::Tailscale(_) => Metadata::default(),
    }
  }

  fn provider(&self) -> VpnProvider {
    match self {
      Self::Tun(config) => config.runtime.provider,
      Self::Tailscale(_) => VpnProvider::Tailscale,
    }
  }
}

enum ManagedVpn {
  Tun(Box<openconnect::ManagedVpn>),
  Tailscale(Box<tailscale::ManagedVpn>),
}

async fn start_provider(config: Config) -> io::Result<ManagedVpn> {
  match config {
    Config::Tun(config) => openconnect::start(config)
      .await
      .map(|vpn| ManagedVpn::Tun(Box::new(vpn))),
    Config::Tailscale(config) => tailscale::start(config)
      .await
      .map(|vpn| ManagedVpn::Tailscale(Box::new(vpn))),
  }
}

fn unavailable() -> String {
  "ctld VPN service is shutting down".to_owned()
}

pub(super) async fn observe_container(
  container: crate::vpn_container::ContainerDescriptor,
) -> VpnStatus {
  let mut status = match container.metadata.provider {
    VpnProvider::Openconnect | VpnProvider::Openvpn => {
      openconnect::discovered_status(&container).await
    }
    VpnProvider::Tailscale => container.basic_status(),
  };
  if container.running
    && container.metadata.provider == VpnProvider::Tailscale
    && let Some(port) = container.port
  {
    let observed =
      tailscale::discovered_status(&container.engine, &container.id, &container.name, port).await;
    status.running = observed.running;
    status.state = observed.state;
    status.endpoint = observed.endpoint;
    status.auth_url = observed.auth_url;
    status.hostname = observed.hostname;
    status.tailnet = observed.tailnet;
    status.username = observed.username;
    status.message = observed.message;
  }
  status.locally_connected = Some(false);
  status
}

fn merge_discovered(snapshot: &mut VpnSnapshot, discovered: Vec<VpnStatus>) {
  for status in discovered {
    let existing = snapshot.connections.iter_mut().find(|local| {
      status
        .container_id
        .as_ref()
        .is_some_and(|id| local.container_id.as_ref() == Some(id))
        || ((status.container_id.is_none() || local.container_id.is_none())
          && status
            .vpn_id
            .as_ref()
            .is_some_and(|id| local.vpn_id.as_ref() == Some(id)))
    });
    if let Some(local) = existing {
      // A live container inspection is fresher than a provider's cached startup
      // result. Keep this daemon's interest and its profile association.
      if status.container_id.is_some() && status.container_id == local.container_id {
        let locally_connected = local.locally_connected;
        let connection_id = local.connection_id.clone();
        *local = status;
        local.locally_connected = locally_connected;
        local.connection_id = connection_id;
      }
    } else {
      snapshot.connections.push(status);
    }
  }
}

// The private lease boundary lets lifecycle tests exercise the actor without
// starting Docker or making a real VPN connection.
trait Lease: Send {
  fn status(&self) -> VpnStatus;
  fn tailscale_source(&self) -> Option<tailscale::PeerSource> {
    None
  }
  fn exited(&mut self) -> impl Future<Output = io::Result<()>> + Send;
  fn shutdown(&mut self) -> impl Future<Output = ()> + Send;
}

impl Lease for ManagedVpn {
  fn tailscale_source(&self) -> Option<tailscale::PeerSource> {
    match self {
      Self::Tailscale(lease) => lease.peer_source(),
      Self::Tun(_) => None,
    }
  }

  fn status(&self) -> VpnStatus {
    match self {
      Self::Tun(lease) => lease.status(),
      Self::Tailscale(lease) => lease.status(),
    }
  }

  async fn exited(&mut self) -> io::Result<()> {
    match self {
      Self::Tun(lease) => lease.exited().await.map(|_| ()),
      Self::Tailscale(lease) => lease.exited().await.map(|_| ()),
    }
  }

  async fn shutdown(&mut self) {
    match self {
      Self::Tun(lease) => lease.shutdown().await,
      Self::Tailscale(lease) => lease.shutdown().await,
    }
  }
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
            config: Config::Tun(config),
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
    let metadata = prepared.config.metadata();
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
        entry.metadata = prepared.config.metadata();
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
  let config = match &connection.settings {
    VpnSettings::Openconnect { .. } => {
      openconnect::Config::from_connection(&connection).map(Config::Tun)
    }
    VpnSettings::Openvpn { .. } => openvpn::prepare(&connection).map(Config::Tun),
    VpnSettings::Tailscale { .. } => {
      tailscale::Config::from_connection(&connection).map(Config::Tailscale)
    }
  }
  .map_err(|error| error.to_string())?;
  let runtime = crate::vpn_container::RuntimeMetadata::for_connection(&connection)
    .map_err(|error| error.to_string())?;
  let identity = Identity::Connection {
    connection_id: connection.connection_id,
    fingerprint: runtime.settings_key,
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
    let mut pending = Weak::<PendingDiscovery>::new();
    loop {
      tokio::select! {
        biased;
        _ = &mut shutdown_receiver => break,
        (id, event) = poll_fn(|cx| registry.poll_event(cx)) => registry.event(id, event),
        request = receiver.recv() => match request {
          Some(Request::Start { source, reply }) => registry.start(source, reply),
          Some(Request::Stop { vpn_id, allow_openvpn, reply }) => registry.stop(vpn_id, allow_openvpn, reply),
          Some(Request::List(reply)) => {
            // Overlapping reads share a scan. Never reuse a completed scan or
            // one begun before a lease changed, even for back-to-back requests.
            let discovery = pending.upgrade().filter(|scan| !scan.initialized()).unwrap_or_default();
            pending = Arc::downgrade(&discovery);
            let _ = reply.send(Ok((registry.snapshot(), discovery)));
            continue;
          }
          Some(Request::TailscaleSources(reply)) => {
            let sources = registry.entries.values().filter_map(|entry| match &entry.phase {
              Phase::Connected(lease) => lease.tailscale_source(),
              _ => None,
            }).collect();
            let _ = reply.send(Ok(sources));
            continue;
          }
          Some(Request::ForgetTailscaleIdentity { connection_id, reply }) => {
            registry.forget_identity(connection_id, reply, &forget);
          }
          None => break,
        }
      }
      pending = Weak::new();
    }
    registry.shutdown().await;
  });
  (
    VpnService {
      requests,
      discover_containers: false,
      #[cfg(test)]
      fixture_engine: None,
    },
    VpnOwner {
      shutdown: Some(shutdown),
      task: Some(task),
    },
  )
}

#[cfg(test)]
mod tests;
