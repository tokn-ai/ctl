//! Keep the command stream live while the peer drains a history page.

use super::{
  AttachmentControl, AttachmentExit, AttachmentIo, ClientMessage, ConnectionError, ControlEffect,
  ServerMessage, traffic, write_before_deadline, write_server_before_deadline,
};
use ctl_core::protocol::ProtocolVersion;
use ctmux_proto::HistoryCompression;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout_at};

// Stop reading if a client keeps asking for replies without draining them.
// Replies may echo client IDs. Once the requests for queued replies reach
// the byte threshold, finish the page before reading another frame.
const MAX_DEFERRED_REPLIES: usize = 8;
const REPLY_REQUEST_BUDGET: usize = 64 * 1024;

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> AttachmentIo<R, W> {
  pub(super) async fn write_history_page(
    &mut self,
    page: &ServerMessage,
    repeated_bytes: usize,
    version: ProtocolVersion,
    compression: HistoryCompression,
    deadline: Instant,
    control: &mut impl AttachmentControl,
  ) -> Result<ControlEffect, ConnectionError> {
    let mut replies = Vec::new();
    let mut budget = REPLY_REQUEST_BUDGET;
    let mut after_page = ControlEffect::Continue;
    {
      // Poll the same write first on every turn. It may already have written
      // part of the length prefix or body, so it must never be restarted.
      let send =
        write_server_before_deadline(&mut self.writer, page, version, compression, deadline);
      tokio::pin!(send);
      loop {
        let detached = matches!(after_page, ControlEffect::Exit(AttachmentExit::Detached));
        tokio::select! {
          biased;
          written = &mut send => {
            if written?.is_none() {
              return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
            }
            break;
          }
          _ = self.superseded.changed(), if !detached => {
            return Ok(ControlEffect::Exit(AttachmentExit::Superseded));
          }
          incoming = self.reader.read_sized_frame::<ClientMessage>(),
            if !detached && replies.len() < MAX_DEFERRED_REPLIES && budget > 0 => {
            let Some((message, bytes)) = incoming? else {
              return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
            };
            traffic::record_received(&message, bytes);
            // An earlier heartbeat can renew the attachment while the page
            // keeps its original deadline. Don't start a late mutation.
            if Instant::now() >= deadline {
              return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
            }
            let Ok(effect) = timeout_at(deadline, control.process_client_message(message)).await else {
              return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
            };
            match effect? {
              ControlEffect::Continue => {}
              ControlEffect::Reply(reply) => {
                replies.push(reply);
                budget = budget.saturating_sub(bytes);
              }
              effect @ (ControlEffect::Output | ControlEffect::Exit(AttachmentExit::Detached)) => after_page = effect,
              exit @ ControlEffect::Exit(_) => return Ok(exit),
            }
          }
        }
      }
    }
    if repeated_bytes != 0 {
      traffic::record_history_resend(repeated_bytes);
    }
    for reply in replies {
      if write_before_deadline(&mut self.writer, &reply, deadline)
        .await?
        .is_none()
      {
        return Ok(ControlEffect::Exit(AttachmentExit::Disconnected));
      }
    }
    Ok(after_page)
  }
}

#[cfg(test)]
mod tests;
