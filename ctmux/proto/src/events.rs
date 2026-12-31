//! Dedicated, read-only event streams. A terminal's ID survives layout changes.
use crate::{ProgramStatus, ProgramStatusRecord};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A session selector is resolved once. A terminal selector always requires an ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EventScope {
  Host,
  Session { session: String },
  Terminal { terminal_id: String },
}

/// Membership accompanies each feed. Lifecycle alone requests only membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventTopic {
  Lifecycle,
  Status,
  Layout,
  Presence,
}

/// Counts of logical attachments on one terminal. Observers do not count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalPresence {
  pub connected: usize,
  pub reconnecting: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusRemoval {
  Clear,
  Expired,
  Evicted,
  Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalRemoval {
  /// Closed with a recovery window. This does not imply process exit.
  Closed,
  Exited,
  Moved,
}

/// One snapshot is fenced by begin/end and split by terminal to bound frame size.
/// A gap discards the subscriber's old state and always precedes a new snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SubscriptionEvent {
  SnapshotBegin,
  /// A complete entry, also used when a terminal joins the selected scope.
  TerminalSnapshot {
    session_id: String,
    session_name: String,
    terminal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    program_status: Option<Arc<ProgramStatus>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence: Option<TerminalPresence>,
  },
  SnapshotEnd,
  Gap,
  TerminalMoved {
    terminal_id: String,
    session_id: String,
    session_name: String,
  },
  SessionRenamed {
    session_id: String,
    session_name: String,
  },
  TerminalRemoved {
    terminal_id: String,
    reason: TerminalRemoval,
    exit_code: Option<u32>,
  },
  ProgramStatusChanged {
    terminal_id: String,
    record: ProgramStatusRecord,
    completion_count: u32,
  },
  ProgramStatusRemoved {
    terminal_id: String,
    /// A null ID is the root report.
    ids: Vec<Option<String>>,
    reason: StatusRemoval,
  },
  ViewChanged {
    session_id: String,
    view_id: String,
    revision: u64,
  },
  PresenceChanged {
    terminal_id: String,
    presence: TerminalPresence,
  },
  /// The selected session or terminal no longer exists.
  ScopeEnded,
}

/// Sequence numbers start at one on each connection and cover only matching events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFrame {
  pub seq: u64,
  #[serde(flatten)]
  pub event: Arc<SubscriptionEvent>,
}
