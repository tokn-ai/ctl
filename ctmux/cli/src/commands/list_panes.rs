use super::{CommandError, Connector, ProtocolError, client_identity, connect};
use clap::Args;
use ctl_core::presence::display_label;
use ctmux_client::events::EventStream;
use ctmux_proto::{EventScope, EventTopic, SubscriptionEvent as Event, TerminalPresence};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{self, Write as _};

#[derive(Debug, Args)]
pub struct ListPanes {
  /// Restrict the list to one session by name or ID.
  session: Option<String>,
  /// Include session IDs, view IDs and revisions for guarded pane edits.
  #[arg(long)]
  json: bool,
}

#[derive(Serialize)]
struct Pane {
  session_id: String,
  session_name: String,
  terminal_id: String,
  presence: TerminalPresence,
  #[serde(flatten)]
  view: View,
}

#[derive(Clone, Serialize)]
struct View {
  view_id: String,
  revision: u64,
}

impl ListPanes {
  pub(super) async fn run<C: Connector>(self, connector: &C) -> Result<(), CommandError> {
    let scope = self
      .session
      .map_or(EventScope::Host, |session| EventScope::Session { session });
    let mut feed = EventStream::subscribe(
      connect(connector).await?,
      &client_identity(connector),
      scope,
      vec![EventTopic::Layout, EventTopic::Presence],
    )
    .await?;

    // One fenced snapshot includes detached members and the revision of
    // each view. Avoid opening one more SSH channel per session.
    let mut views = HashMap::new();
    let mut members = Vec::new();
    loop {
      let frame = feed
        .next()
        .await?
        .ok_or(ProtocolError::InvalidEventStream)?;
      match frame.event.as_ref() {
        Event::SnapshotBegin => {}
        Event::SnapshotEnd => break,
        Event::ViewChanged {
          session_id,
          view_id,
          revision,
        } => {
          views.insert(
            session_id.clone(),
            View {
              view_id: view_id.clone(),
              revision: *revision,
            },
          );
        }
        Event::TerminalSnapshot {
          session_id,
          session_name,
          terminal_id,
          presence: Some(presence),
          ..
        } => {
          members.push((
            session_id.clone(),
            session_name.clone(),
            terminal_id.clone(),
            *presence,
          ));
        }
        _ => return Err(ProtocolError::InvalidEventStream.into()),
      }
    }
    drop(feed);
    let mut rows = Vec::with_capacity(members.len());
    for (session_id, session_name, terminal_id, presence) in members {
      let view = views
        .get(&session_id)
        .ok_or(ProtocolError::InvalidEventStream)?
        .clone();
      rows.push(Pane {
        session_id,
        session_name,
        terminal_id,
        presence,
        view,
      });
    }
    rows.sort_unstable_by(|a, b| {
      (&a.session_name, &a.terminal_id).cmp(&(&b.session_name, &b.terminal_id))
    });
    let output = if self.json {
      serde_json::to_string(&rows)?
    } else {
      display(&rows)
    };
    match writeln!(io::stdout().lock(), "{output}") {
      Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
        Err(CommandError::PaneListOutput(error))
      }
      _ => Ok(()),
    }
  }
}

fn display(rows: &[Pane]) -> String {
  use std::fmt::Write as _;
  if rows.is_empty() {
    return "no panes".into();
  }
  let mut table = String::from("SESSION\tTERMINAL_ID\tCONNECTED\tRECONNECTING");
  for row in rows {
    write!(
      table,
      "\n{}\t{}\t{}\t{}",
      display_label(&row.session_name),
      display_label(&row.terminal_id),
      row.presence.connected,
      row.presence.reconnecting
    )
    .expect("writing to a string");
  }
  table
}
