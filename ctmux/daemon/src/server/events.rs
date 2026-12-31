use super::{
  ClientMessage, ConnectionError, ErrorCode, FrameReader, ServerMessage, SessionManager, Stream,
  send_error, send_session_manager_error, traffic, write_data_frame,
};
use ctmux_proto::{EventFrame, EventScope, EventTopic, SubscriptionEvent};

pub(super) async fn serve(
  mut stream: Stream,
  sessions: &SessionManager,
  version: ctl_core::protocol::ProtocolVersion,
  scope: EventScope,
  topics: Vec<EventTopic>,
) -> Result<(), ConnectionError> {
  if !ctmux_proto::supports_event_subscriptions(version) {
    send_error(
      &mut stream,
      ErrorCode::InvalidRequest,
      "event subscriptions require contract 1.5.31",
    )
    .await?;
    return Ok(());
  }
  if topics.is_empty()
    || topics
      .iter()
      .enumerate()
      .any(|(i, topic)| topics[..i].contains(topic))
  {
    send_error(
      &mut stream,
      ErrorCode::InvalidRequest,
      "select one or more distinct event topics",
    )
    .await?;
    return Ok(());
  }
  let mut subscription = match sessions.subscribe_events(scope, topics) {
    Ok(subscription) => subscription,
    Err(error) => {
      send_session_manager_error(&mut stream, &error).await?;
      return Ok(());
    }
  };
  let (reader, mut writer) = tokio::io::split(stream);
  let mut reader = FrameReader::new(reader);
  let mut seq = 0;
  loop {
    // Observe EOF even on a quiet host. No attachment, leases, input, output
    // acknowledgements or heartbeat traffic are required on this connection.
    let event = tokio::select! {
      biased;
      request = reader.read_sized_frame::<ClientMessage>() => {
        if let Some((message, bytes)) = request? {
          traffic::record_received(&message, bytes);
          send_error(&mut writer, ErrorCode::InvalidRequest, "event subscriptions are read-only").await?;
        }
        return Ok(());
      }
      event = subscription.next(sessions) => event,
    };
    let mut event = event;
    if !ctmux_proto::supports_pane_lifecycle(version)
      && let SubscriptionEvent::TerminalRemoved {
        terminal_id,
        reason: ctmux_proto::TerminalRemoval::Closed,
        ..
      } = event.as_ref()
    {
      // Legacy feeds understand removal without exit as a move out of scope.
      event = std::sync::Arc::new(SubscriptionEvent::TerminalRemoved {
        terminal_id: terminal_id.clone(),
        reason: ctmux_proto::TerminalRemoval::Moved,
        exit_code: None,
      });
    }
    seq += 1;
    let ended = matches!(*event, SubscriptionEvent::ScopeEnded);
    write_data_frame(
      &mut writer,
      &ServerMessage::Event {
        frame: EventFrame { seq, event },
      },
    )
    .await?;
    if ended {
      return Ok(());
    }
  }
}
