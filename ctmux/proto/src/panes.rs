use serde::{Deserialize, Serialize};

/// One mutation, addressed by stable terminal ID. Interactive clients supply
/// the views they observed. A CLI can resolve both IDs under the daemon lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneEdit {
  pub terminal_id: String,
  pub action: PaneAction,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub source: Option<PaneGuard>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub destination: Option<PaneGuard>,
}

/// The token proves ownership when a layout lease is held. It never claims one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneGuard {
  pub view_id: String,
  pub expected_revision: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub attachment_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneAction {
  /// Split a tiled anchor, assigning this percentage of the split to the mover.
  Move {
    anchor_id: String,
    side: PaneSide,
    percent: u8,
  },
  /// Float or reposition a member, raising it to the top of the stack.
  Float {
    bounds: FloatBounds,
  },
  Detach,
  /// Return to the right edge of the grid, or start a new grid.
  Dock,
  Close,
  Undo {
    ticket: String,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneSide {
  Left,
  Right,
  Above,
  Below,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneReceipt {
  pub terminal_id: String,
  pub session_id: String,
  pub view_id: String,
  pub revision: u64,
  /// Only the direct reply to a close contains a single-use recovery ticket.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub undo: Option<PaneUndo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneUndo {
  pub ticket: String,
  pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatingPane {
  pub terminal_id: String,
  pub bounds: FloatBounds,
}

/// Integer percentages of the shared canvas, measured from the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatBounds {
  pub left: u8,
  pub top: u8,
  pub width: u8,
  pub height: u8,
}

impl Default for FloatBounds {
  fn default() -> Self {
    Self {
      left: 15,
      top: 15,
      width: 70,
      height: 70,
    }
  }
}

impl FloatBounds {
  #[must_use]
  pub fn is_valid(self) -> bool {
    self.width > 0
      && self.height > 0
      && self.left.saturating_add(self.width) <= 100
      && self.top.saturating_add(self.height) <= 100
  }
}
