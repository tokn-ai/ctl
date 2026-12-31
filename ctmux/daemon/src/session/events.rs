//! Ordered, metadata-only subscriptions. The hub is the last lock in the
//! publication path. It never takes a registry, terminal or attachment lock,
//! waits for a reader, serializes a frame or performs I/O.
use super::{
  AttachmentRecord, LayoutExt, Session, SessionManager, SessionManagerError, SessionRegistry,
  Terminal, lock, program_status::Change,
};
use ctmux_proto::{
  EventScope, EventTopic, ProgramStatus, SubscriptionEvent as Event, TerminalPresence,
  TerminalRemoval,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::broadcast;

const CAPACITY: usize = 256;

/// Only the latest metadata is needed to take a consistent snapshot. The
/// program records are shared with the ordinary shell-state snapshot.
#[derive(Default)]
pub(super) struct Hub {
  state: Mutex<State>,
}

#[derive(Default)]
struct State {
  terminals: BTreeMap<String, Entry>,
  feeds: Vec<Weak<Feed>>,
}

struct Entry {
  session_id: String,
  session_name: String,
  view_id: String,
  revision: u64,
  status: Option<Arc<ProgramStatus>>,
  presence: TerminalPresence,
}

impl Entry {
  fn snapshot(&self, id: &str, feed: &Feed) -> Event {
    Event::TerminalSnapshot {
      terminal_id: id.into(),
      session_id: self.session_id.clone(),
      session_name: self.session_name.clone(),
      program_status: feed
        .topics
        .contains(&EventTopic::Status)
        .then(|| self.status.clone().unwrap_or_default()),
      presence: feed
        .topics
        .contains(&EventTopic::Presence)
        .then_some(self.presence),
    }
  }

  fn view(&self) -> Event {
    Event::ViewChanged {
      session_id: self.session_id.clone(),
      view_id: self.view_id.clone(),
      revision: self.revision,
    }
  }
}

struct Feed {
  scope: EventScope,
  topics: Vec<EventTopic>,
  sender: broadcast::Sender<Arc<Event>>,
}

impl Feed {
  fn matches(&self, id: &str, session_id: &str) -> bool {
    match &self.scope {
      EventScope::Host => true,
      EventScope::Session { session } => session == session_id,
      EventScope::Terminal { terminal_id } => terminal_id == id,
    }
  }

  fn send(&self, event: Event) {
    let _ = self.sender.send(Arc::new(event));
  }
}

pub(crate) struct Subscription {
  // Only live subscriptions retain the index. Terminals and the manager
  // hold weak links, so an idle daemon has no event queues or second index.
  hub: Arc<Hub>,
  feed: Arc<Feed>,
  initial: VecDeque<Arc<Event>>,
  receiver: broadcast::Receiver<Arc<Event>>,
}

impl Subscription {
  /// Start the receiver under the same lock as the snapshot. No update
  /// can fall between the snapshot and the start of live delivery.
  fn snapshot(&mut self, state: &State) {
    self.initial.push_back(Arc::new(Event::SnapshotBegin));
    let mut views = HashSet::new();
    let mut found = false;
    for (id, entry) in &state.terminals {
      if !self.feed.matches(id, &entry.session_id) {
        continue;
      }
      found = true;
      self
        .initial
        .push_back(Arc::new(entry.snapshot(id, &self.feed)));
      if self.feed.topics.contains(&EventTopic::Layout) && views.insert(&entry.view_id) {
        self.initial.push_back(Arc::new(entry.view()));
      }
    }
    self.initial.push_back(Arc::new(Event::SnapshotEnd));
    if !found && self.feed.scope != EventScope::Host {
      self.initial.push_back(Arc::new(Event::ScopeEnded));
    }
  }

  pub(crate) async fn next(&mut self, sessions: &SessionManager) -> Arc<Event> {
    if let Some(event) = self.initial.pop_front() {
      return event;
    }
    match self.receiver.recv().await {
      Ok(event) => event,
      Err(broadcast::error::RecvError::Lagged(_)) => {
        // Wait for a complete topology transaction before rebuilding.
        let _registry = lock(&sessions.inner.registry);
        let hub = Arc::clone(&self.hub);
        let state = lock(&hub.state);
        self.receiver = self.feed.sender.subscribe();
        self.snapshot(&state);
        Arc::new(Event::Gap)
      }
      Err(broadcast::error::RecvError::Closed) => Arc::new(Event::ScopeEnded),
    }
  }
}

impl SessionManager {
  pub(crate) fn subscribe_events(
    &self,
    scope: EventScope,
    topics: Vec<EventTopic>,
  ) -> Result<Subscription, SessionManagerError> {
    let registry = lock(&self.inner.registry);
    let scope = match scope {
      EventScope::Session { session } => EventScope::Session {
        session: registry.root(&session)?.id.clone(),
      },
      EventScope::Terminal { terminal_id } if !registry.terminals.contains_key(&terminal_id) => {
        return Err(SessionManagerError::NotFound {
          selector: terminal_id,
        });
      }
      scope => scope,
    };
    let (sender, receiver) = broadcast::channel(CAPACITY);
    let feed = Arc::new(Feed {
      scope,
      topics,
      sender,
    });
    // Subscription creation and topology changes share the registry lock.
    // A first subscriber seeds the index from the live terminals, including
    // any status retained across a viewer disconnect or a daemon handoff.
    let current = lock(&self.inner.events).upgrade();
    let hub = current.unwrap_or_else(|| {
      let hub = Arc::new(Hub::default());
      *lock(&self.inner.events) = Arc::downgrade(&hub);
      for id in registry.sessions.keys() {
        registry.publish_event_view(id);
      }
      hub
    });
    let mut state = lock(&hub.state);
    state.feeds.retain(|weak| weak.strong_count() > 0);
    state.feeds.push(Arc::downgrade(&feed));
    let mut subscription = Subscription {
      hub: Arc::clone(&hub),
      feed,
      receiver,
      initial: VecDeque::new(),
    };
    subscription.snapshot(&state);
    Ok(subscription)
  }
}

fn presence(attachments: &HashMap<String, AttachmentRecord>) -> TerminalPresence {
  let reconnecting = attachments
    .values()
    .filter(|a| a.reconnect_deadline.is_some())
    .count();
  TerminalPresence {
    connected: attachments.len() - reconnecting,
    reconnecting,
  }
}

impl Terminal {
  pub(super) fn publish_presence(&self, attachments: &HashMap<String, AttachmentRecord>) {
    let Some(manager) = self.manager.upgrade() else {
      return;
    };
    let Some(hub) = lock(&manager.events).upgrade() else {
      return;
    };
    let mut state = lock(&hub.state);
    let State { terminals, feeds } = &mut *state;
    let Some(entry) = terminals.get_mut(&self.id) else {
      return;
    };
    let current = presence(attachments);
    if current == entry.presence {
      return;
    }
    entry.presence = current;
    for feed in feeds.iter().filter_map(Weak::upgrade) {
      if feed.matches(&self.id, &entry.session_id) && feed.topics.contains(&EventTopic::Presence) {
        feed.send(Event::PresenceChanged {
          terminal_id: self.id.clone(),
          presence: current,
        });
      }
    }
  }

  pub(super) fn publish_status(&self, terminal: &mut super::TerminalState) {
    if terminal.program_status.changes.is_empty() {
      return;
    }
    let changes = terminal.program_status.changes.drain(..);
    let Some(hub) = terminal.program_status.hub.upgrade() else {
      return;
    };
    let mut state = lock(&hub.state);
    let State { terminals, feeds } = &mut *state;
    let Some(entry) = terminals.get_mut(&self.id) else {
      return;
    };
    entry
      .status
      .clone_from(&terminal.shell_state.program_status);
    for change in changes {
      let mut matching = feeds
        .iter()
        .filter_map(Weak::upgrade)
        .filter(|feed| {
          feed.matches(&self.id, &entry.session_id) && feed.topics.contains(&EventTopic::Status)
        })
        .peekable();
      if matching.peek().is_none() {
        return;
      }
      let event = Arc::new(match change {
        Change::Replace(record, completion_count) => Event::ProgramStatusChanged {
          terminal_id: self.id.clone(),
          record,
          completion_count,
        },
        Change::Remove(ids, reason) => Event::ProgramStatusRemoved {
          terminal_id: self.id.clone(),
          ids,
          reason,
        },
      });
      for feed in matching {
        let _ = feed.sender.send(Arc::clone(&event));
      }
    }
  }
}

impl SessionRegistry {
  /// Called under the registry lock after membership or layout commits.
  pub(super) fn publish_event_view(&self, session_id: &str) {
    let Some(root) = self.sessions.get(session_id) else {
      return;
    };
    let Some(manager) = self
      .terminals
      .get(root.view.layout.first_terminal())
      .and_then(|terminal| terminal.manager.upgrade())
    else {
      return;
    };
    let Some(hub) = lock(&manager.events).upgrade() else {
      return;
    };
    let ids = root.view.layout.terminal_ids();
    let mut state = lock(&hub.state);
    let mut changed = false;
    let mut renamed = false;
    for id in &ids {
      if let Some(entry) = state.terminals.get_mut(id) {
        if entry.session_id == root.id {
          if entry.session_name != root.name {
            entry.session_name.clone_from(&root.name);
            renamed = true;
          }
          if entry.revision != root.view.revision {
            entry.revision = root.view.revision;
            changed = true;
          }
        } else {
          state.moved(id, root);
          changed = true;
        }
      } else if let Some(terminal) = self.terminals.get(id) {
        // Workers may already have reported status during startup or restore.
        // Take their locks before the hub so the first report cannot be lost.
        drop(state);
        let mut terminal_state = lock(&terminal.state);
        terminal_state.program_status.hub = Arc::downgrade(&hub);
        let attachments = lock(&terminal.attachments);
        state = lock(&hub.state);
        let entry = Entry {
          session_id: root.id.clone(),
          session_name: root.name.clone(),
          view_id: root.view.id.clone(),
          revision: root.view.revision,
          status: terminal_state.shell_state.program_status.clone(),
          presence: presence(&attachments),
        };
        for feed in state.feeds.iter().filter_map(Weak::upgrade) {
          if feed.matches(id, session_id) {
            feed.send(entry.snapshot(id, &feed));
          }
        }
        state.terminals.insert(id.clone(), entry);
        changed = true;
      }
    }
    if changed || renamed {
      for feed in state.feeds.iter().filter_map(Weak::upgrade) {
        if !ids.iter().any(|id| feed.matches(id, session_id)) {
          continue;
        }
        if renamed {
          feed.send(Event::SessionRenamed {
            session_id: root.id.clone(),
            session_name: root.name.clone(),
          });
        }
        if feed.topics.contains(&EventTopic::Layout) {
          feed.send(Event::ViewChanged {
            session_id: root.id.clone(),
            view_id: root.view.id.clone(),
            revision: root.view.revision,
          });
        }
      }
    }
  }
}

impl State {
  fn moved(&mut self, id: &str, root: &Session) {
    let entry = self.terminals.get_mut(id).expect("tracked terminal");
    let previous = std::mem::replace(&mut entry.session_id, root.id.clone());
    entry.session_name.clone_from(&root.name);
    entry.view_id.clone_from(&root.view.id);
    entry.revision = root.view.revision;
    for feed in self.feeds.iter().filter_map(Weak::upgrade) {
      match (feed.matches(id, &previous), feed.matches(id, &root.id)) {
        (true, true) => feed.send(Event::TerminalMoved {
          terminal_id: id.into(),
          session_id: root.id.clone(),
          session_name: root.name.clone(),
        }),
        (true, false) => feed.send(Event::TerminalRemoved {
          terminal_id: id.into(),
          reason: TerminalRemoval::Moved,
          exit_code: None,
        }),
        (false, true) => feed.send(entry.snapshot(id, &feed)),
        (false, false) => {}
      }
    }
    self.end_empty_session(&previous);
  }

  fn end_empty_session(&self, session_id: &str) {
    if self
      .terminals
      .values()
      .any(|entry| entry.session_id == session_id)
    {
      return;
    }
    for feed in self.feeds.iter().filter_map(Weak::upgrade) {
      if matches!(&feed.scope, EventScope::Session { session } if session == session_id) {
        feed.send(Event::ScopeEnded);
      }
    }
  }
}

impl Hub {
  pub(super) fn removed(&self, id: &str, reason: TerminalRemoval, exit_code: Option<u32>) {
    let mut state = lock(&self.state);
    let Some(entry) = state.terminals.remove(id) else {
      return;
    };
    for feed in state.feeds.iter().filter_map(Weak::upgrade) {
      if feed.matches(id, &entry.session_id) {
        feed.send(Event::TerminalRemoved {
          terminal_id: id.into(),
          reason,
          exit_code,
        });
        if matches!(feed.scope, EventScope::Terminal { .. }) {
          feed.send(Event::ScopeEnded);
        }
      }
    }
    state.end_empty_session(&entry.session_id);
  }
}
