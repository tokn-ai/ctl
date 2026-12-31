use super::model::{Details, Inventory};
use crate::{
  Result, Stream, Transport,
  deadline::{self, ConnectionMode},
  pane::identity,
};
use ctmux_client::{ClientError, events::EventStream, get_shell_state, session::SessionClient};
use ctmux_proto::{EventScope, EventTopic, SessionStatus, SubscriptionEvent as Event};
use std::{
  future::{Future, poll_fn},
  pin::{Pin, pin},
  task::Poll,
  time::Duration,
};
use tokio::time::Instant;

#[derive(Default)]
pub(super) enum State {
  #[default]
  Saved,
  Failed(String),
  Live,
  Snapshot,
}

#[derive(Default)]
pub(super) struct Host {
  pub name: String,
  pub state: State,
  pub inventory: Inventory,
  pub(super) stream: Option<EventStream<Stream>>,
  pub(super) replacement: Option<Inventory>,
}

impl Host {
  pub fn ready(&self) -> bool {
    matches!(self.state, State::Live | State::Snapshot)
  }

  pub fn failed(&mut self, error: &crate::Error) {
    self.inventory = Inventory::default();
    self.stream = None;
    self.replacement = None;
    self.state = State::Failed(error.to_string());
  }

  pub async fn observe(&mut self, transport: &dyn Transport, mode: ConnectionMode) -> Result<()> {
    let stream = deadline::connect(transport, "observe sessions", mode).await?;
    let subscription = deadline::request(transport, "observe sessions", async {
      Ok(
        EventStream::subscribe(
          stream,
          &identity(),
          EventScope::Host,
          vec![EventTopic::Status],
        )
        .await?,
      )
    })
    .await;
    let mut inventory = Inventory::default();
    match subscription {
      Ok(mut events) => {
        deadline::request(transport, "workspace snapshot", async {
          while let Some(frame) = events.next().await? {
            if matches!(*frame.event, Event::SnapshotEnd) {
              return Ok(());
            }
            inventory.apply(&frame.event);
          }
          Err("workspace snapshot ended early".into())
        })
        .await?;
        self.state = State::Live;
        self.stream = Some(events);
      }
      Err(error)
        if matches!(
          error.downcast_ref::<ClientError>(),
          Some(ClientError::UnsupportedEvents(_))
        ) =>
      {
        // A compatible pre-subscription daemon still supports explicit refresh.
        let stream = deadline::connect(transport, "list sessions", mode).await?;
        let list = deadline::request(transport, "list sessions", async {
          Ok(SessionClient::new(stream, identity()).list().await?)
        })
        .await?;
        for session in list
          .into_iter()
          .filter(|session| session.status == SessionStatus::Running)
        {
          inventory.insert(
            &session.session_id,
            &session.name,
            &session.terminal_id,
            std::sync::Arc::default(),
          );
        }
        self.state = State::Snapshot;
        self.stream = None;
      }
      Err(error) => return Err(error),
    }
    self.inventory = inventory;
    self.replacement = None;
    Ok(())
  }

  fn receive(&mut self, event: &Event) {
    match event {
      Event::Gap | Event::SnapshotBegin => self.replacement = Some(Inventory::default()),
      Event::SnapshotEnd => {
        if let Some(inventory) = self.replacement.take() {
          self.inventory = inventory;
        }
      }
      _ => self
        .replacement
        .as_mut()
        .unwrap_or(&mut self.inventory)
        .apply(event),
    }
  }
}

/// Poll the cancellation-safe subscriptions in rotation. They stay open while
/// a session has focus, with no reader tasks to outlive the workspace.
pub(super) async fn next_update(hosts: &mut [Host], next: &mut usize) {
  poll_fn(|cx| {
    for n in 0..hosts.len() {
      let i = (*next + n) % hosts.len();
      let host = &mut hosts[i];
      let Some(stream) = &mut host.stream else {
        continue;
      };
      let result = {
        let mut read = pin!(stream.next());
        read.as_mut().poll(cx)
      };
      match result {
        Poll::Pending => continue,
        Poll::Ready(Ok(Some(frame))) if !matches!(*frame.event, Event::ScopeEnded) => {
          host.receive(&frame.event);
        }
        Poll::Ready(Err(error)) => host.failed(&error.into()),
        Poll::Ready(Ok(_)) => host.failed(&"session feed closed".into()),
      }
      *next = (i + 1) % hosts.len();
      return Poll::Ready(());
    }
    Poll::Pending
  })
  .await;
}

type Inspection<'a> = Pin<Box<dyn Future<Output = Result<Details>> + Send + 'a>>;

/// CWD isn't in the event stream. Limit separate one-shot inspections to the
/// viewport and never poll an SSH route every frame or connect to a saved host.
#[derive(Default)]
pub(super) struct Inspections<'a> {
  jobs: Vec<(usize, String, Inspection<'a>)>,
}

impl<'a> Inspections<'a> {
  pub fn schedule(
    &mut self,
    host: usize,
    id: &str,
    transport: &'a dyn Transport,
    checked: Option<Instant>,
  ) {
    if self.jobs.len() >= 4
      || checked
        .is_some_and(|time| !transport.is_local() || time.elapsed() < Duration::from_secs(5))
      || self
        .jobs
        .iter()
        .any(|(h, session, _)| *h == host && session == id)
    {
      return;
    }
    let session = id.to_owned();
    self.jobs.push((
      host,
      id.to_owned(),
      Box::pin(async move {
        let stream =
          deadline::connect(transport, "session details", ConnectionMode::Runtime).await?;
        deadline::request(transport, "session details", async {
          let snapshot = get_shell_state(stream, &identity(), &session).await?;
          if snapshot.session.session_id != session {
            return Err("session changed during inspection".into());
          }
          Ok(Details::from_shell(&snapshot.shell_state))
        })
        .await
      }),
    ));
  }

  pub async fn next(&mut self) -> (usize, String, Option<Details>) {
    poll_fn(|cx| {
      for (i, (_, _, job)) in self.jobs.iter_mut().enumerate() {
        if let Poll::Ready(result) = job.as_mut().poll(cx) {
          let (host, id, _) = self.jobs.swap_remove(i);
          return Poll::Ready((host, id, result.ok()));
        }
      }
      Poll::Pending
    })
    .await
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ConnectFuture;
  use ctmux_proto::{
    CONTRACT_V1_5_30, ClientMessage, ServerMessage, SessionInfo, TerminalSize, read_frame,
    write_frame,
  };
  use std::sync::{Arc, Mutex};
  use tokio::io::DuplexStream;

  struct Endpoint(Mutex<Vec<DuplexStream>>);

  impl Transport for Endpoint {
    fn connect(&self) -> ConnectFuture<'_> {
      Box::pin(async move {
        let stream = self.0.lock().unwrap().pop().expect("unexpected connection");
        Ok(Box::new(stream) as Stream)
      })
    }

    fn label(&self) -> &'static str {
      "test"
    }
    fn archive_key(&self) -> String {
      self.label().into()
    }
    fn is_local(&self) -> bool {
      false
    }
  }

  async fn accept_legacy(peer: &mut DuplexStream) {
    assert!(matches!(
      read_frame::<_, ClientMessage>(peer).await.unwrap(),
      Some(ClientMessage::Handshake { .. })
    ));
    let version = CONTRACT_V1_5_30;
    write_frame(
      peer,
      &ServerMessage::HandshakeAccepted {
        protocol_version: version,
        protocols: vec![ctl_core::component::ProtocolInfo::new(
          "ctmux",
          version.build,
          version,
          &[version],
        )],
        server_version: "fixture".into(),
        build: None,
        heartbeat_interval_ms: 1000,
        attachment_liveness_timeout_ms: 3000,
      },
    )
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn pre_subscription_daemons_use_an_explicit_list_without_attaching() {
    let (first, mut negotiation) = tokio::io::duplex(4096);
    let (second, mut listing) = tokio::io::duplex(4096);
    let endpoint = Endpoint(Mutex::new(vec![second, first]));
    let mut host = Host::default();
    let server = async {
      accept_legacy(&mut negotiation).await;
      assert!(
        read_frame::<_, ClientMessage>(&mut negotiation)
          .await
          .unwrap()
          .is_none()
      );
      accept_legacy(&mut listing).await;
      assert!(matches!(
        read_frame::<_, ClientMessage>(&mut listing).await.unwrap(),
        Some(ClientMessage::ListSessions)
      ));
      let live = SessionInfo {
        view_id: "view".into(),
        terminal_id: "term".into(),
        session_id: "live".into(),
        name: "existing".into(),
        status: SessionStatus::Running,
        created_at_ms: 1,
        next_sequence: 1,
        terminal_size: TerminalSize::default(),
      };
      let exited = SessionInfo {
        session_id: "ended".into(),
        status: SessionStatus::Exited,
        ..live.clone()
      };
      write_frame(
        &mut listing,
        &ServerMessage::SessionList {
          sessions: vec![live, exited],
        },
      )
      .await
      .unwrap();
    };
    let (result, ()) = tokio::join!(host.observe(&endpoint, ConnectionMode::Startup), server);
    result.unwrap();
    assert!(matches!(host.state, State::Snapshot));
    assert_eq!(host.inventory.sessions.len(), 1);
    assert_eq!(host.inventory.sessions["live"].name, "existing");
    assert!(host.stream.is_none());
  }

  #[test]
  fn gap_replaces_whole_inventory_without_merging_partial_rows() {
    let mut host = Host::default();
    host.inventory.insert("old", "old", "t1", Arc::default());
    host.receive(&Event::Gap);
    host.receive(&Event::SnapshotBegin);
    host.receive(&Event::TerminalSnapshot {
      session_id: "new".into(),
      session_name: "new".into(),
      terminal_id: "t2".into(),
      program_status: None,
      presence: None,
    });
    assert!(host.inventory.sessions.contains_key("old"));
    assert!(!host.inventory.sessions.contains_key("new"));
    host.receive(&Event::SnapshotEnd);
    assert!(!host.inventory.sessions.contains_key("old"));
    assert!(host.inventory.sessions.contains_key("new"));
  }

  #[tokio::test(start_paused = true)]
  async fn remote_inspections_are_deduplicated_bounded_and_cached_until_refresh() {
    let endpoint = Endpoint(Mutex::default());
    let mut jobs = Inspections::default();
    let checked = Instant::now();
    tokio::time::advance(Duration::from_secs(300)).await;
    jobs.schedule(0, "cached", &endpoint, Some(checked));
    assert_eq!(jobs.jobs.len(), 0);
    jobs.schedule(0, "same", &endpoint, None);
    jobs.schedule(0, "same", &endpoint, None);
    jobs.schedule(1, "same", &endpoint, None);
    assert_eq!(jobs.jobs.len(), 2);
    for id in 0..50 {
      jobs.schedule(0, &id.to_string(), &endpoint, None);
    }
    assert_eq!(jobs.jobs.len(), 4);
  }
}
