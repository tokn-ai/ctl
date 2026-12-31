use super::{CommandError, Connector, client_identity, connect};
use clap::{Args, ValueEnum};
use ctl_core::presence::display_label;
use ctmux_client::events::EventStream;
use ctmux_proto::{
  EventScope, EventTopic, ProgramStatusRecord, SubscriptionEvent as Event, TerminalPresence,
};
use std::io::{self, Write};

#[derive(Debug, Args)]
pub struct Events {
  /// Watch membership of one session by name or ID, including hidden terminals.
  #[arg(conflicts_with_all = ["session", "terminal"], value_name = "SESSION")]
  target: Option<String>,

  /// Session name or ID, equivalent to the positional SESSION.
  #[arg(short, long, conflicts_with = "terminal")]
  session: Option<String>,

  /// Follow a stable terminal ID, including moves between sessions.
  #[arg(long, value_name = "ID")]
  terminal: Option<String>,

  #[command(flatten)]
  options: EventOptions,
}

/// A pane-oriented event feed treats a positional argument as a terminal ID.
#[derive(Debug, Args)]
pub struct WatchPane {
  /// Follow this terminal across moves. Omit to watch every pane on the host.
  terminal_id: Option<String>,
  #[command(flatten)]
  options: EventOptions,
}

impl From<WatchPane> for Events {
  fn from(watch: WatchPane) -> Self {
    Self {
      target: None,
      session: None,
      terminal: watch.terminal_id,
      options: watch.options,
    }
  }
}

#[derive(Debug, Args)]
struct EventOptions {
  /// Comma-separated topics. Terminal membership accompanies every feed.
  #[arg(
    long = "topic",
    value_enum,
    value_delimiter = ',',
    default_value = "status"
  )]
  topics: Vec<Topic>,

  /// Print one JSON object per line, flushed immediately.
  #[arg(long)]
  json: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Topic {
  Status,
  Lifecycle,
  Layout,
  Presence,
}

impl Events {
  pub(super) async fn run<C: Connector>(self, connector: &C) -> Result<(), CommandError> {
    let scope = if let Some(terminal_id) = self.terminal {
      EventScope::Terminal { terminal_id }
    } else if let Some(session) = self.session.or(self.target) {
      EventScope::Session { session }
    } else {
      EventScope::Host
    };
    let mut topics = Vec::new();
    for topic in self.options.topics {
      let topic = match topic {
        Topic::Status => EventTopic::Status,
        Topic::Lifecycle => EventTopic::Lifecycle,
        Topic::Layout => EventTopic::Layout,
        Topic::Presence => EventTopic::Presence,
      };
      if !topics.contains(&topic) {
        topics.push(topic);
      }
    }
    let stream = connect(connector).await?;
    let mut subscription =
      EventStream::subscribe(stream, &client_identity(connector), scope, topics).await?;
    while let Some(frame) = subscription.next().await? {
      let line = if self.options.json {
        serde_json::to_string(&frame)?
      } else {
        format!("{}\t{}", frame.seq, summary(&frame.event))
      };
      let mut stdout = io::stdout().lock();
      if let Err(error) = writeln!(stdout, "{line}").and_then(|()| stdout.flush()) {
        if error.kind() == io::ErrorKind::BrokenPipe {
          return Ok(());
        }
        return Err(CommandError::EventOutput(error));
      }
    }
    Ok(())
  }
}

fn status(record: &ProgramStatusRecord) -> String {
  format!("{} {}", record.id.as_deref().unwrap_or("/"), record.label())
}

fn counts(value: TerminalPresence) -> String {
  format!(
    "{} connected, {} reconnecting",
    value.connected, value.reconnecting
  )
}

fn summary(event: &Event) -> String {
  let text = match event {
    Event::SnapshotBegin => "snapshot begin".into(),
    Event::SnapshotEnd => "snapshot end".into(),
    Event::Gap => "gap, refreshing snapshot".into(),
    Event::ScopeEnded => "scope ended".into(),
    Event::TerminalSnapshot {
      session_name,
      terminal_id,
      program_status,
      presence,
      ..
    } => {
      let mut fields = vec![format!("terminal {terminal_id} in {session_name}")];
      if let Some(snapshot) = program_status {
        fields.extend(snapshot.records.iter().map(status));
      }
      if let Some(presence) = presence {
        fields.push(counts(*presence));
      }
      fields.join(" | ")
    }
    Event::TerminalMoved {
      terminal_id,
      session_name,
      ..
    } => format!("moved {terminal_id} to {session_name}"),
    Event::SessionRenamed {
      session_id,
      session_name,
    } => format!("renamed {session_id} to {session_name}"),
    Event::TerminalRemoved {
      terminal_id,
      reason,
      exit_code,
    } => {
      let code = exit_code
        .map(|code| format!(" ({code})"))
        .unwrap_or_default();
      format!("removed {terminal_id} {reason:?}{code}")
    }
    Event::ProgramStatusChanged {
      terminal_id,
      record,
      ..
    } => format!("{terminal_id} {}", status(record)),
    Event::ProgramStatusRemoved {
      terminal_id,
      ids,
      reason,
    } => {
      let ids = ids
        .iter()
        .map(|id| id.as_deref().unwrap_or("/"))
        .collect::<Vec<_>>()
        .join(", ");
      format!("{terminal_id} {reason:?} {ids}")
    }
    Event::ViewChanged {
      session_id,
      revision,
      ..
    } => format!("view {session_id} revision {revision}"),
    Event::PresenceChanged {
      terminal_id,
      presence,
    } => format!("{terminal_id} {}", counts(*presence)),
  };
  display_label(&text)
}
