//! One owner serializes registration, expiry and listener shutdown. A new
//! registration either joins the live listener or arrives after it has closed.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hyper::body::Bytes;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tauri::Url;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::{AbortHandle, Id, JoinSet};
use tokio::time::{Instant, sleep_until};

use super::{Asset, LIFETIME, PagePath, Preview, denied};
use crate::error::{CommandErrorDto, CommandResult};

const MAX_SESSIONS: usize = 8;
const MAX_CONNECTIONS: usize = 4;
// Browsers request several assets in parallel. Allow one extra batch to
// queue per page so a single hot page cannot occupy every accepted socket.
const MAX_PENDING: usize = 2 * MAX_CONNECTIONS;
const MAX_SOCKETS: usize = MAX_SESSIONS * MAX_CONNECTIONS;
const MAX_REQUESTS: usize = 128;
const HEADER_TIME: Duration = Duration::from_secs(45);

type Read =
  Box<dyn Fn(String) -> Pin<Box<dyn Future<Output = CommandResult<Asset>> + Send>> + Send + Sync>;

pub(crate) struct PreviewServer {
  slots: Arc<Semaphore>,
  control: OnceLock<mpsc::UnboundedSender<Command>>,
}

impl Default for PreviewServer {
  fn default() -> Self {
    Self {
      slots: Arc::new(Semaphore::new(MAX_SESSIONS)),
      control: OnceLock::new(),
    }
  }
}

impl PreviewServer {
  pub(super) fn reserve(&self) -> CommandResult<OwnedSemaphorePermit> {
    self.slots.clone().try_acquire_owned().map_err(|_| {
      CommandErrorDto::new(
        "ssh_html_busy",
        "Too many active browser previews. Try again in a few minutes.",
      )
    })
  }

  pub(super) async fn publish<F>(
    &self,
    slot: OwnedSemaphorePermit,
    page: PagePath,
    html: Bytes,
    read: impl Fn(String) -> F + Send + Sync + 'static,
  ) -> CommandResult<Launch>
  where
    F: Future<Output = CommandResult<Asset>> + Send + 'static,
  {
    let control = self.control.get_or_init(|| {
      let (sender, receiver) = mpsc::unbounded_channel();
      tokio::spawn(run(receiver));
      sender
    });
    let (reply, result) = oneshot::channel();
    let open = Open {
      slot,
      page,
      html,
      read: Box::new(move |path| Box::pin(read(path))),
      control: control.clone(),
      reply,
    };
    control
      .send(Command::Open(open))
      .map_err(|_| unavailable())?;
    result.await.map_err(|_| unavailable())?
  }
}

fn unavailable() -> CommandErrorDto {
  CommandErrorDto::new(
    "ssh_html_server_closed",
    "The local preview server stopped.",
  )
}

// A cancelled file request or a failed OS handoff drops this guard. Once the
// launch succeeds, the browser can outlive the originating source window.
pub(super) struct Launch {
  pub(super) url: Url,
  revoke: Option<mpsc::UnboundedSender<Command>>,
}

impl Launch {
  pub(super) fn keep(mut self) {
    self.revoke = None;
  }
}

impl Drop for Launch {
  fn drop(&mut self) {
    if let Some(sender) = self.revoke.take() {
      let _ = sender.send(Command::Revoke(self.url.path().into()));
    }
  }
}

enum Command {
  Open(Open),
  Revoke(String),
}

struct Open {
  slot: OwnedSemaphorePermit,
  page: PagePath,
  html: Bytes,
  read: Read,
  control: mpsc::UnboundedSender<Command>,
  reply: oneshot::Sender<CommandResult<Launch>>,
}

struct Site {
  preview: Preview,
  read: Read,
  connections: Arc<Semaphore>,
}

struct Session {
  _slot: OwnedSemaphorePermit,
  site: Arc<Site>,
  expires: Instant,
  remaining: usize,
  active: Vec<Id>,
}

impl Open {
  fn register(self, host: &str, sessions: &mut Vec<Session>) {
    let result = Preview::new(host, self.page, self.html).map(|preview| {
      let url = preview.url.clone();
      sessions.push(Session {
        _slot: self.slot,
        site: Arc::new(Site {
          preview,
          read: self.read,
          connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        }),
        expires: Instant::now() + LIFETIME,
        remaining: MAX_REQUESTS,
        active: Vec::new(),
      });
      Launch {
        url,
        revoke: Some(self.control),
      }
    });
    let _ = self.reply.send(result);
  }
}

async fn run(mut control: mpsc::UnboundedReceiver<Command>) {
  while let Some(command) = control.recv().await {
    let Command::Open(first) = command else {
      continue;
    };
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await {
      Ok(listener) => listener,
      Err(error) => {
        let _ = first.reply.send(Err(CommandErrorDto::new(
          "ssh_html_bind",
          format!("Could not start the local preview server. {error}"),
        )));
        continue;
      }
    };
    let host = match listener.local_addr() {
      Ok(addr) => addr.to_string(),
      Err(error) => {
        let _ = first.reply.send(Err(CommandErrorDto::backend(error)));
        continue;
      }
    };
    serve(listener, &host, first, &mut control).await;
  }
}

// HTTP handlers request a route only after receiving the request line.
// No SSH work, socket writes or browser launches run in the listener loop.
struct Lookup {
  path: String,
  id: Id,
  reply: oneshot::Sender<Arc<Site>>,
}

async fn serve(
  listener: TcpListener,
  host: &str,
  first: Open,
  control: &mut mpsc::UnboundedReceiver<Command>,
) {
  let mut sessions = Vec::new();
  first.register(host, &mut sessions);
  let (router, mut requests) = mpsc::unbounded_channel::<Lookup>();
  let mut tasks = JoinSet::new();
  let mut connections = HashMap::<Id, AbortHandle>::new();
  let mut retry_at = Instant::now();
  loop {
    let now = Instant::now();
    sessions.retain(|session| {
      if session.expires <= now {
        for id in &session.active {
          if let Some(handle) = connections.get(id) {
            handle.abort();
          }
        }
        return false;
      }
      session.remaining > 0 || !session.active.is_empty()
    });
    let Some(next) = sessions.iter().map(|session| session.expires).min() else {
      // Dropping the listener and JoinSet also closes unassigned sockets.
      return;
    };
    tokio::select! {
      biased;
      () = sleep_until(next) => {}
      command = control.recv() => match command {
        Some(Command::Open(open)) => open.register(host, &mut sessions),
        Some(Command::Revoke(path)) => {
          if let Some(session) = sessions.iter_mut().find(|s| s.site.preview.url.path() == path) {
            session.expires = Instant::now();
          }
        }
        None => return,
      },
      Some(done) = tasks.join_next_with_id(), if !tasks.is_empty() => {
        let id = match done { Ok((id, ())) => id, Err(error) => error.id() };
        connections.remove(&id);
        for session in &mut sessions {
          session.active.retain(|active| *active != id);
        }
      }
      Some(lookup) = requests.recv() => {
        if !connections.contains_key(&lookup.id) || lookup.reply.is_closed() {
          continue;
        }
        if let Some(session) = sessions.iter_mut().find(|session|
          session.remaining > 0 && session.active.len() < MAX_PENDING
            && lookup.path.starts_with(&session.site.preview.prefix)
        ) {
          session.remaining -= 1;
          session.active.push(lookup.id);
          let _ = lookup.reply.send(session.site.clone());
        }
      }
      accepted = async {
        if now < retry_at { sleep_until(retry_at).await; }
        listener.accept().await
      }, if tasks.len() < MAX_SOCKETS => {
        // A single failed accept must not tear down unrelated previews.
        let Ok((socket, _)) = accepted else {
          retry_at = Instant::now() + Duration::from_millis(100);
          continue;
        };
        let handle = tasks.spawn(connection(socket, host.to_owned(), router.clone()));
        connections.insert(handle.id(), handle);
      }
    }
  }
}

async fn connection(socket: TcpStream, host: String, router: mpsc::UnboundedSender<Lookup>) {
  // Keep the per-page slot until the HTTP body finishes streaming.
  let slot = OnceLock::new();
  let service = service_fn(|request: hyper::Request<hyper::body::Incoming>| async {
    if !super::valid_request(&host, &request) {
      return Ok(denied());
    }
    let (reply, result) = oneshot::channel();
    let _ = router.send(Lookup {
      path: request.uri().path().into(),
      id: tokio::task::id(),
      reply,
    });
    let Ok(site) = result.await else {
      return Ok::<_, Infallible>(denied());
    };
    let Ok(permit) = site.connections.clone().acquire_owned().await else {
      return Ok(denied());
    };
    if slot.set(permit).is_err() {
      return Ok(denied());
    }
    Ok(site.preview.reply(request, &*site.read).await)
  });
  let _ = http1::Builder::new()
    .keep_alive(false)
    .timer(TokioTimer::new())
    .header_read_timeout(HEADER_TIME)
    .serve_connection(TokioIo::new(socket), service)
    .await;
}

#[cfg(test)]
mod tests {
  use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
  use tokio::time::{advance, pause, resume, timeout};

  use super::*;
  use crate::browser::ssh_html::tests::get;

  async fn page(server: &PreviewServer) -> Url {
    let launch = server
      .register(
        PagePath::new("/site/report.html").unwrap(),
        Bytes::from_static(b"report"),
        |_| async { panic!("unexpected SSH read") },
      )
      .await
      .unwrap();
    let url = launch.url.clone();
    launch.keep();
    url
  }

  async fn elapsed(duration: Duration) {
    // Keep the real clock running during network operations so the runtime
    // cannot auto-advance the expiry timer while waiting for TCP.
    pause();
    advance(duration).await;
    resume();
  }

  async fn wait_until_idle(server: &PreviewServer) {
    timeout(Duration::from_secs(3), async {
      while server.slots.available_permits() != MAX_SESSIONS {
        tokio::task::yield_now().await;
      }
    })
    .await
    .expect("the last preview did not expire");
  }

  #[tokio::test]
  async fn expires_each_path_independently_then_closes_and_rebinds() {
    let server = PreviewServer::default();
    assert!(server.control.get().is_none());
    let first = page(&server).await;
    let addr = first.socket_addrs(|| None).unwrap()[0];
    elapsed(LIFETIME / 2).await;
    let second = page(&server).await;
    assert_eq!(first.origin(), second.origin());
    assert!(get(addr, first.path(), "").await.ends_with("report"));
    elapsed(LIFETIME / 2 + Duration::from_secs(1)).await;
    assert!(
      get(addr, first.path(), "")
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(get(addr, second.path(), "").await.ends_with("report"));

    elapsed(LIFETIME / 2).await;
    wait_until_idle(&server).await;
    assert!(TcpStream::connect(addr).await.is_err());
    let fresh = page(&server).await;
    let fresh_addr = fresh.socket_addrs(|| None).unwrap()[0];
    assert!(
      get(fresh_addr, first.path(), "")
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(get(fresh_addr, fresh.path(), "").await.ends_with("report"));
  }

  #[tokio::test]
  async fn counts_only_requests_for_each_live_route_and_delivers_the_last_response() {
    let server = PreviewServer::default();
    let first = page(&server).await;
    let second = page(&server).await;
    let addr = first.socket_addrs(|| None).unwrap()[0];
    assert!(
      get(addr, first.path(), "Origin: https://other.invalid\r\n")
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(
      get(addr, "/unknown/report.html", "")
        .await
        .starts_with("HTTP/1.1 404")
    );
    for _ in 0..MAX_REQUESTS {
      assert!(get(addr, first.path(), "").await.ends_with("report"));
    }
    assert!(
      get(addr, first.path(), "")
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(get(addr, second.path(), "").await.ends_with("report"));
  }

  #[tokio::test]
  async fn expiring_a_busy_preview_cancels_its_reads_and_leaves_its_neighbor_live() {
    let server = PreviewServer::default();
    let (tx, mut started) = mpsc::unbounded_channel();
    let launch = server
      .register(
        PagePath::new("/site/index.html").unwrap(),
        Bytes::from_static(b"busy"),
        move |_| {
          let pending = tx.clone();
          async move {
            pending.send(()).unwrap();
            std::future::pending().await
          }
        },
      )
      .await
      .unwrap();
    let asset = launch.url.join("busy.js").unwrap();
    launch.keep();
    let addr = asset.socket_addrs(|| None).unwrap()[0];
    let mut clients = vec![];
    for _ in 0..MAX_PENDING {
      let mut socket = TcpStream::connect(addr).await.unwrap();
      socket
        .write_all(format!("GET {} HTTP/1.1\r\nHost: {addr}\r\n\r\n", asset.path()).as_bytes())
        .await
        .unwrap();
      clients.push(socket);
    }
    for _ in 0..MAX_CONNECTIONS {
      assert_eq!(
        timeout(Duration::from_secs(3), started.recv())
          .await
          .unwrap(),
        Some(())
      );
    }
    elapsed(LIFETIME / 2).await;
    let other = page(&server).await;
    assert!(get(addr, other.path(), "").await.ends_with("report"));
    assert!(started.try_recv().is_err());
    elapsed(LIFETIME / 2 + Duration::from_secs(1)).await;
    assert!(get(addr, other.path(), "").await.ends_with("report"));
    assert_eq!(
      timeout(Duration::from_secs(3), started.recv())
        .await
        .unwrap(),
      None
    );
    for mut client in clients {
      let read = timeout(Duration::from_secs(3), client.read_u8())
        .await
        .unwrap();
      assert!(read.is_err());
    }
  }

  #[tokio::test]
  async fn failed_last_launch_releases_the_listener_and_session_slot() {
    let server = PreviewServer::default();
    let launch = server
      .register(
        PagePath::new("/site/index.htm").unwrap(),
        Bytes::new(),
        |_| async { panic!() },
      )
      .await
      .unwrap();
    let addr = launch.url.socket_addrs(|| None).unwrap()[0];
    drop(launch);
    wait_until_idle(&server).await;
    assert!(TcpStream::connect(addr).await.is_err());
  }
}
