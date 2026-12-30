use crate::TerminalSize;
use serde::{Deserialize, Serialize};

/// Maximum number of physical rows in a capture, before joining soft wraps.
pub const MAX_CAPTURE_LINES: u16 = 10_000;
/// The decoded UTF-8 text, including separators, fits comfortably in one frame.
pub const MAX_CAPTURE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBuffer {
  Primary,
  Alternate,
}

/// Rendered text at one terminal output boundary. Only LF may separate rows.
/// The active alternate screen never includes the shell's primary history.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneCapture {
  pub session_id: String,
  pub view_id: String,
  pub terminal_id: String,
  pub next_sequence: u64,
  pub terminal_size: TerminalSize,
  pub buffer: CaptureBuffer,
  /// Physical rows included, excluding unused blank rows below the text.
  pub row_count: u16,
  /// Older rows were omitted from the requested range by a capture limit.
  pub truncated: bool,
  /// UTF-8 with no trailing separator or terminal control sequences.
  pub text: String,
}

// A mismatched response can end up in a client diagnostic. Never dump the
// user's screen there, even when the capture was sent in error.
impl std::fmt::Debug for PaneCapture {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("PaneCapture")
      .field("buffer", &self.buffer)
      .field("row_count", &self.row_count)
      .field("truncated", &self.truncated)
      .field("text_bytes", &self.text.len())
      .finish_non_exhaustive()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{ClientMessage, ServerMessage};
  use serde_json::json;

  #[test]
  fn capture_defaults_to_the_screen_and_keeps_text_out_of_diagnostics() {
    let minimal = json!({"type": "capture_pane", "session": "work"});
    let request = ClientMessage::CapturePane {
      session: "work".into(),
      lines: None,
      join_wrapped: false,
    };
    assert_eq!(serde_json::to_value(&request).unwrap(), minimal);
    assert_eq!(
      serde_json::from_value::<ClientMessage>(minimal).unwrap(),
      request
    );

    let reply = ServerMessage::PaneCaptured {
      capture: PaneCapture {
        session_id: "s".into(),
        view_id: "v".into(),
        terminal_id: "t".into(),
        next_sequence: 28,
        terminal_size: TerminalSize::default(),
        buffer: CaptureBuffer::Alternate,
        row_count: 1,
        truncated: false,
        text: "private screen".into(),
      },
    };
    let value = serde_json::to_value(&reply).unwrap();
    assert_eq!(value["type"], "pane_captured");
    assert_eq!(value["capture"]["buffer"], "alternate");
    assert_eq!(value["capture"]["text"], "private screen");
    assert_eq!(
      serde_json::from_value::<ServerMessage>(value).unwrap(),
      reply
    );
    assert!(!format!("{reply:?}").contains("private screen"));
  }
}
