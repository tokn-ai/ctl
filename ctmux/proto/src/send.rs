use serde::{Deserialize, Serialize};
use std::fmt;

/// Maximum UTF-8 payload of one explicit write, including any final carriage return.
pub const MAX_PANE_INPUT_BYTES: usize = 64 * 1024;

/// PTY input can contain secrets. Keep it out of debug output, including the
/// enclosing message and any diagnostic for an unexpected frame.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneInput(pub String);

impl PaneInput {
  #[must_use]
  pub fn is_valid(&self) -> bool {
    (1..=MAX_PANE_INPUT_BYTES).contains(&self.0.len())
  }
}

impl fmt::Debug for PaneInput {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("PaneInput")
      .field("bytes", &self.0.len())
      .finish_non_exhaustive()
  }
}

/// The PTY accepted the entire write. The foreground process may still be reading it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSent {
  pub terminal_id: String,
  pub bytes_written: usize,
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{ClientMessage, ServerMessage};
  use serde_json::json;

  #[test]
  fn input_is_literal_and_private_in_diagnostics() {
    let wire = json!({"type":"send_pane","terminal_id":"t","data":"hiddenλ\r"});
    let message: ClientMessage = serde_json::from_value(wire.clone()).unwrap();
    assert!(
      matches!(&message, ClientMessage::SendPane { if_idle: false, data, .. }
      if data.0 == "hiddenλ\r")
    );
    assert!(!format!("{message:?}").contains("hidden"));
    assert_eq!(serde_json::to_value(&message).unwrap(), wire);
    let reply = ServerMessage::PaneSent {
      receipt: PaneSent {
        terminal_id: "t".into(),
        bytes_written: 9,
      },
    };
    assert_eq!(
      serde_json::to_value(reply).unwrap(),
      json!({"type":"pane_sent","receipt":{"terminal_id":"t","bytes_written":9}})
    );
  }

  #[test]
  fn bounds_apply_to_utf8_bytes() {
    let limit = "λ".repeat(MAX_PANE_INPUT_BYTES / 2);
    assert!(!PaneInput(String::new()).is_valid());
    assert!(PaneInput(limit.clone()).is_valid());
    assert!(!PaneInput(limit + "\r").is_valid());
  }
}
