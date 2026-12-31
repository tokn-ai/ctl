//! Typed one-shot view and terminal actions over an explicitly selected transport.

use crate::{ClientError, ClientIdentity, request, session::SessionId, unexpected};
use ctmux_proto::{
  CaptureBuffer, ClientMessage, CommandSpec, MAX_CAPTURE_BYTES, MAX_CAPTURE_LINES, PaneCapture,
  ServerMessage, SplitAxis, TerminalSize, ViewInfo, ViewLayout,
};
use tokio::io::{AsyncRead, AsyncWrite};

/// A terminal selector resolved by the calling adapter in this target's scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalId(pub String);

/// Parameters for creating a terminal beside an existing terminal.
#[derive(Debug, Clone)]
pub struct SplitTerminalRequest {
  pub terminal_id: TerminalId,
  pub axis: SplitAxis,
  pub command: Vec<String>,
  pub cwd: Option<String>,
  pub terminal_size: TerminalSize,
}

/// A layout replacement guarded by the revision observed by the caller.
#[derive(Debug, Clone)]
pub struct UpdateViewRequest {
  pub session_id: SessionId,
  pub expected_revision: u64,
  pub layout: ViewLayout,
}

/// One typed exchange on an already selected target's stream.
///
/// Consuming this client closes the one-shot transport after its response.
/// Target resolution and authentication belong to the caller's connector;
/// mutations are never retried or replayed after transport loss.
pub struct ViewClient<S> {
  stream: S,
  identity: ClientIdentity,
}

impl<S: AsyncRead + AsyncWrite + Unpin> ViewClient<S> {
  #[must_use]
  pub fn new(stream: S, identity: ClientIdentity) -> Self {
    Self { stream, identity }
  }

  /// Inspect a session's current view without attaching.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors.
  pub async fn get(self, session_id: SessionId) -> Result<ViewInfo, ClientError> {
    self
      .view_request(ClientMessage::GetView {
        session: session_id.0,
      })
      .await
  }

  /// Send literal input to an exact terminal without taking its input lease.
  /// With `if_idle`, the daemon refuses the write while an input lease is held.
  ///
  /// # Errors
  /// Reports invalid input, unsupported contracts, rejection or transport errors.
  /// A lost reply leaves delivery uncertain. The request is never retried.
  pub async fn send_pane(
    self,
    terminal_id: TerminalId,
    data: ctmux_proto::PaneInput,
    if_idle: bool,
  ) -> Result<ctmux_proto::PaneSent, ClientError> {
    let size = data.0.len();
    let response = request(
      self.stream,
      &self.identity,
      ClientMessage::SendPane {
        terminal_id: terminal_id.0.clone(),
        data,
        if_idle,
      },
    )
    .await?;
    match response {
      ServerMessage::PaneSent { receipt } => {
        if receipt.terminal_id != terminal_id.0 || receipt.bytes_written != size {
          return Err(ClientError::InvalidPaneReceipt);
        }
        Ok(receipt)
      }
      response => Err(unexpected("pane_sent", &response)),
    }
  }

  /// Read rendered text by terminal ID or session selector, without acquiring a lease.
  /// With no line count, only the active screen is returned.
  ///
  /// # Errors
  /// Returns a negotiation, transport, daemon or capture validation error.
  pub async fn capture_pane(
    mut self,
    session: impl Into<String>,
    lines: Option<u16>,
    join_wrapped: bool,
  ) -> Result<PaneCapture, ClientError> {
    if lines.is_some_and(|n| !(1..=MAX_CAPTURE_LINES).contains(&n)) {
      return Err(ClientError::InvalidCaptureLimit);
    }
    let version = crate::handshake(&mut self.stream, &self.identity)
      .await?
      .protocol_version;
    if !ctmux_proto::supports_pane_capture(version) {
      return Err(ClientError::UnsupportedPaneCapture(version));
    }
    ctmux_proto::write_frame(
      &mut self.stream,
      &ClientMessage::CapturePane {
        session: session.into(),
        lines,
        join_wrapped,
      },
    )
    .await?;
    match crate::read_response(&mut self.stream).await? {
      ServerMessage::PaneCaptured { capture } => {
        validate_capture(&capture, lines, join_wrapped)?;
        Ok(capture)
      }
      response => Err(unexpected("pane_captured", &response)),
    }
  }

  /// Create a terminal beside the selected terminal and return its view.
  /// An empty command selects the daemon's default shell.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors; never retries.
  pub async fn split(self, parameters: SplitTerminalRequest) -> Result<ViewInfo, ClientError> {
    let mut argv = parameters.command.into_iter();
    let command = argv.next().map(|program| CommandSpec {
      program,
      arguments: argv.collect(),
    });
    self
      .view_request(ClientMessage::SplitTerminal {
        terminal_id: parameters.terminal_id.0,
        axis: parameters.axis,
        command,
        working_directory: parameters.cwd,
        terminal_size: parameters.terminal_size,
      })
      .await
  }

  /// Replace a view's layout only if its revision still matches.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors; never retries.
  pub async fn update(self, parameters: UpdateViewRequest) -> Result<ViewInfo, ClientError> {
    self
      .view_request(ClientMessage::UpdateView {
        session: parameters.session_id.0,
        expected_revision: parameters.expected_revision,
        layout: parameters.layout,
      })
      .await
  }

  /// Edit an existing terminal in place, without attaching or replaying mutations.
  /// # Errors
  /// Returns negotiation, transport or daemon errors, including stale observations.
  pub async fn edit_pane(
    mut self,
    edit: ctmux_proto::PaneEdit,
  ) -> Result<ctmux_proto::PaneReceipt, ClientError> {
    let version = crate::handshake(&mut self.stream, &self.identity)
      .await?
      .protocol_version;
    if !ctmux_proto::supports_pane_lifecycle(version) {
      return Err(ClientError::UnsupportedPaneEdit(version));
    }
    ctmux_proto::write_frame(
      &mut self.stream,
      &ClientMessage::EditPane {
        edit: Box::new(edit),
      },
    )
    .await?;
    match crate::read_response(&mut self.stream).await? {
      ServerMessage::PaneEdited { receipt } => Ok(receipt),
      response => Err(unexpected("pane_edited", &response)),
    }
  }

  /// Move a terminal into a new session and return the new view.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors; never retries.
  pub async fn promote(
    self,
    terminal_id: TerminalId,
    name: Option<String>,
  ) -> Result<ViewInfo, ClientError> {
    self
      .view_request(ClientMessage::PromoteTerminal {
        terminal_id: terminal_id.0,
        name,
      })
      .await
  }

  /// Move all terminals from the source session into the destination view.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors; never retries.
  pub async fn merge(
    self,
    source: SessionId,
    destination: SessionId,
  ) -> Result<ViewInfo, ClientError> {
    self
      .view_request(ClientMessage::MergeSessions {
        source: source.0,
        destination: destination.0,
      })
      .await
  }

  /// Terminate a terminal, not merely this client's attachment.
  /// # Errors
  /// Returns handshake, transport, or daemon response errors; never retries.
  pub async fn terminate_terminal(self, terminal_id: TerminalId) -> Result<(), ClientError> {
    match request(
      self.stream,
      &self.identity,
      ClientMessage::KillTerminal {
        terminal_id: terminal_id.0,
      },
    )
    .await?
    {
      ServerMessage::Success => Ok(()),
      response => Err(unexpected("success", &response)),
    }
  }

  async fn view_request(self, message: ClientMessage) -> Result<ViewInfo, ClientError> {
    match request(self.stream, &self.identity, message).await? {
      ServerMessage::ViewSnapshot { view } => Ok(view),
      response => Err(unexpected("view_snapshot", &response)),
    }
  }
}

// A remote capture can be printed directly to a terminal. Never replay
// escape sequences or other control characters from a malformed response.
fn validate_capture(
  capture: &PaneCapture,
  lines: Option<u16>,
  join_wrapped: bool,
) -> Result<(), ClientError> {
  let screen_only = lines.is_none() || capture.buffer == CaptureBuffer::Alternate;
  if capture.text.len() > MAX_CAPTURE_BYTES
    || capture.row_count > lines.unwrap_or(MAX_CAPTURE_LINES)
    || (screen_only && capture.row_count > capture.terminal_size.rows)
    || capture.text.chars().any(|c| c != '\n' && c.is_control())
  {
    return Err(ClientError::InvalidPaneCapture);
  }
  let count = capture.text.split_terminator('\n').count();
  let rows = usize::from(capture.row_count);
  if capture.text.ends_with('\n')
    || count > rows
    || (!join_wrapped && count != rows)
    || (capture.text.is_empty() && rows != 0)
  {
    return Err(ClientError::InvalidPaneCapture);
  }
  Ok(())
}
