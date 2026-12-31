use ctl_core::protocol::{ProtocolOffer, ProtocolVersion};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
mod capture;
mod events;
pub use capture::{CaptureBuffer, MAX_CAPTURE_BYTES, MAX_CAPTURE_LINES, PaneCapture};
mod frame_type;
pub use events::{
  EventFrame, EventScope, EventTopic, StatusRemoval, SubscriptionEvent, TerminalPresence,
  TerminalRemoval,
};
mod history_style;
mod input;
pub use input::{
  BorrowTimeout, BorrowedInput, INPUT_VETO_MS, InputControl, InputDecision, InputOutcome,
  InputRequest, PendingInput,
};
mod layout;
mod panes;
pub use panes::{
  FloatBounds, FloatingPane, PaneAction, PaneEdit, PaneGuard, PaneReceipt, PaneSide, PaneUndo,
};
mod program_status;
mod screen_delta;
mod send;
pub use send::{MAX_PANE_INPUT_BYTES, PaneInput, PaneSent};
mod server_frame;
pub use frame_type::{ClientFrameType, ServerFrameType};
pub use history_style::{
  TerminalColor, TerminalHistoryStyleSpan, TerminalStyle, validate_history_row,
};
pub use program_status::{BlockReason, ProgramState, ProgramStatus, ProgramStatusRecord};
pub use screen_delta::{
  DeliveryMode, PaintEnd, screen_glyph, screen_paint, valid_screen_delta,
  valid_screen_delta_for_grid,
};
pub use server_frame::{
  HistoryCompression, write_server_frame, write_sized_server_frame,
  write_sized_server_frame_with_compression,
};
use std::io;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Internal protocol build; incrementing this does not publish a new contract.
pub const PROTOCOL_BUILD: u16 = 36;
/// First published wire contract. Keep this identity immutable.
pub const CONTRACT_V1_0_13: ProtocolVersion = ProtocolVersion::new(1, 0, 13);
/// Published compatible addition: paged history and checkpoint recovery.
pub const CONTRACT_V1_1_14: ProtocolVersion = ProtocolVersion::new(1, 1, 14);
/// Server-owned view zoom with attachment layout ownership.
pub const CONTRACT_V1_1_15: ProtocolVersion = ProtocolVersion::new(1, 1, 15);
/// Proportional split geometry and leased pane resizing.
pub const CONTRACT_V1_1_16: ProtocolVersion = ProtocolVersion::new(1, 1, 16);
/// Exact divider targeting and marked unsolicited layout ownership updates.
pub const CONTRACT_V1_1_17: ProtocolVersion = ProtocolVersion::new(1, 1, 17);
/// Application-requested modified keys with checkpoint mode restoration.
pub const CONTRACT_V1_1_18: ProtocolVersion = ProtocolVersion::new(1, 1, 18);
/// Atomic attached pane moves guarded by layout ownership and view revision.
pub const CONTRACT_V1_1_19: ProtocolVersion = ProtocolVersion::new(1, 1, 19);
/// In-place session rename preserving terminals, attachments, and layout.
pub const CONTRACT_V1_1_20: ProtocolVersion = ProtocolVersion::new(1, 1, 20);
/// Typed foreground/background colors and attributes in paged history rows.
pub const CONTRACT_V1_2_21: ProtocolVersion = ProtocolVersion::new(1, 2, 21);
/// Current session-retained history statistics on attached heartbeats.
pub const CONTRACT_V1_2_22: ProtocolVersion = ProtocolVersion::new(1, 2, 22);
/// Per-session client presence, including optional process identity on attach and resume.
pub const CONTRACT_V1_3_23: ProtocolVersion = ProtocolVersion::new(1, 3, 23);
/// Binary terminal output and history pages with a larger page limit.
pub const CONTRACT_V1_4_24: ProtocolVersion = ProtocolVersion::new(1, 4, 24);
/// On-demand compressed read-only session archives.
pub const CONTRACT_V1_4_25: ProtocolVersion = ProtocolVersion::new(1, 4, 25);
/// Incremental history transfers against a verified scrollback baseline.
pub const CONTRACT_V1_4_26: ProtocolVersion = ProtocolVersion::new(1, 4, 26);
/// Negotiated background presentation with sequence-fenced screen updates.
pub const CONTRACT_V1_4_27: ProtocolVersion = ProtocolVersion::new(1, 4, 27);
/// AVT-derived deltas with absolute addressing, styled text and single-column glyphs.
pub const CONTRACT_V1_4_28: ProtocolVersion = ProtocolVersion::new(1, 4, 28);
/// Per-terminal OSC 7501 program status in shell-state snapshots.
pub const CONTRACT_V1_5_29: ProtocolVersion = ProtocolVersion::new(1, 5, 29);
/// Compact and opt-in Zstandard history transfers with canonical JSONL offsets.
pub const CONTRACT_V1_5_30: ProtocolVersion = ProtocolVersion::new(1, 5, 30);
/// Read-only event subscriptions with scoped snapshots and ordered changes.
pub const CONTRACT_V1_5_31: ProtocolVersion = ProtocolVersion::new(1, 5, 31);
/// Atomic pane placement, shared floating and detached layers, and undoable close.
pub const CONTRACT_V1_5_32: ProtocolVersion = ProtocolVersion::new(1, 5, 32);
/// Bounded, read-only snapshots of a live terminal's rendered text.
pub const CONTRACT_V1_5_33: ProtocolVersion = ProtocolVersion::new(1, 5, 33);
/// One-shot PTY input addressed by stable terminal ID.
pub const CONTRACT_V1_5_34: ProtocolVersion = ProtocolVersion::new(1, 5, 34);
/// Negotiated input handoffs and timed borrowing.
pub const CONTRACT_V1_5_35: ProtocolVersion = ProtocolVersion::new(1, 5, 35);
/// Per-attachment scrollback windows and on-demand expansion.
pub const CONTRACT_V1_5_36: ProtocolVersion = ProtocolVersion::new(1, 5, 36);
pub const PROTOCOL_VERSION: ProtocolVersion = CONTRACT_V1_5_36;
pub const SUPPORTED_PROTOCOL_VERSIONS: &[ProtocolVersion] = &[
  CONTRACT_V1_0_13,
  CONTRACT_V1_1_14,
  CONTRACT_V1_1_15,
  CONTRACT_V1_1_16,
  CONTRACT_V1_1_17,
  CONTRACT_V1_1_18,
  CONTRACT_V1_1_19,
  CONTRACT_V1_1_20,
  CONTRACT_V1_2_21,
  CONTRACT_V1_2_22,
  CONTRACT_V1_3_23,
  CONTRACT_V1_4_24,
  CONTRACT_V1_4_25,
  CONTRACT_V1_4_26,
  CONTRACT_V1_4_27,
  CONTRACT_V1_4_28,
  CONTRACT_V1_5_29,
  CONTRACT_V1_5_30,
  CONTRACT_V1_5_31,
  CONTRACT_V1_5_32,
  CONTRACT_V1_5_33,
  CONTRACT_V1_5_34,
  CONTRACT_V1_5_35,
  CONTRACT_V1_5_36,
];

#[must_use]
pub const fn supports_view_zoom(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_15
      | CONTRACT_V1_1_16
      | CONTRACT_V1_1_17
      | CONTRACT_V1_1_18
      | CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_pane_resize(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_16
      | CONTRACT_V1_1_17
      | CONTRACT_V1_1_18
      | CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_divider_resize(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_17
      | CONTRACT_V1_1_18
      | CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_layout_lease_notifications(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_17
      | CONTRACT_V1_1_18
      | CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_extended_keys(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_18
      | CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_pane_moves(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_19
      | CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_session_rename(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_1_20
      | CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_styled_history(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_2_21
      | CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_session_statistics(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_2_22
      | CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_client_presence(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_3_23
      | CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

const fn uses_binary_server_frames(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_4_24
      | CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_session_archive(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_4_25
      | CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_incremental_history(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_4_26
      | CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_state_delivery(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_4_27
      | CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_avt_deltas(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_4_28
      | CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_program_status(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_29
      | CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_compact_history(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_30
      | CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_event_subscriptions(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_31
      | CONTRACT_V1_5_32
      | CONTRACT_V1_5_33
      | CONTRACT_V1_5_34
      | CONTRACT_V1_5_35
      | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_pane_lifecycle(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_32 | CONTRACT_V1_5_33 | CONTRACT_V1_5_34 | CONTRACT_V1_5_35 | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_pane_capture(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_33 | CONTRACT_V1_5_34 | CONTRACT_V1_5_35 | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_pane_send(version: ProtocolVersion) -> bool {
  matches!(
    version,
    CONTRACT_V1_5_34 | CONTRACT_V1_5_35 | CONTRACT_V1_5_36
  )
}

#[must_use]
pub const fn supports_input_handoff(version: ProtocolVersion) -> bool {
  matches!(version, CONTRACT_V1_5_35 | CONTRACT_V1_5_36)
}

#[must_use]
pub const fn supports_history_window(version: ProtocolVersion) -> bool {
  matches!(version, CONTRACT_V1_5_36)
}

/// An attachment may request fewer physical rows than the terminal retains.
pub const MAX_HISTORY_ROWS: u64 = 10_000;

#[must_use]
pub fn initial_history_rows(viewport_rows: u16) -> u64 {
  (u64::from(viewport_rows) * 2).clamp(64, MAX_HISTORY_ROWS)
}

#[must_use]
pub fn valid_history_window(version: ProtocolVersion, rows: u64) -> bool {
  supports_history_window(version) && (1..=MAX_HISTORY_ROWS).contains(&rows)
}

#[must_use]
pub fn protocol_offer() -> ProtocolOffer {
  ProtocolOffer::new(
    PROTOCOL_BUILD,
    PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
  )
}

pub const CONTRACT: ctl_core::component::ProtocolContract =
  ctl_core::component::ProtocolContract::new(
    "ctmux",
    PROTOCOL_BUILD,
    PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
  );

#[must_use]
pub fn protocol_info() -> ctl_core::component::ProtocolInfo {
  CONTRACT.info()
}
pub const MAX_FRAME_SIZE: usize = 8 * 1024 * 1024;
pub const MAX_ARCHIVE_TRANSFER_BYTES: usize = 129 * 1024 * 1024;
pub const ARCHIVE_CHUNK_BYTES: usize = 256 * 1024;
/// Default maximum raw terminal bytes sent beyond a renderer-applied cursor.
///
/// The daemon additionally charges a minimum cost per output frame, so this
/// byte window bounds both memory and event count for fragmented PTY reads.
pub const DEFAULT_PRESENTATION_WINDOW_BYTES: u64 = 256 * 1024;
pub const TERMINAL_CHECKPOINT_FORMAT: &str = "ctmux_vt_state";
pub const TERMINAL_CHECKPOINT_FORMAT_VERSION: u16 = 1;
pub const TERMINAL_HISTORY_FORMAT: &str = "ctmux_logical_lines";
pub const TERMINAL_HISTORY_FORMAT_VERSION: u16 = 1;
/// Largest history page for contracts before 1.4.24.
pub const MAX_HISTORY_PAGE_BYTES: usize = 16 * 1024;

#[must_use]
pub const fn history_page_bytes(version: ProtocolVersion) -> usize {
  if uses_binary_server_frames(version) {
    64 * 1024
  } else {
    MAX_HISTORY_PAGE_BYTES
  }
}
/// Maximum encoded physical history retained in a snapshot or local projection.
pub const MAX_ENCODED_HISTORY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum copy ranges in an incremental history manifest.
pub const MAX_HISTORY_DELTA_COPIES: usize = 1024;
pub const MAX_NORMALIZED_HISTORY_BYTES: usize = 4 * 1024 * 1024;
/// Maximum UTF-8 byte length of a shell-reported running-command summary.
///
/// This is intentionally much smaller than the editable command-line bound:
/// it is presentation metadata for titles, not an alternate command buffer.
pub const MAX_RUNNING_COMMAND_BYTES: usize = 256;
pub const MAX_PANE_RESIZE_REQUEST_ID_BYTES: usize = 256;
pub const MAX_PANE_MOVE_REQUEST_ID_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
  pub columns: u16,
  pub rows: u16,
  pub pixel_width: u16,
  pub pixel_height: u16,
}

impl Default for TerminalSize {
  fn default() -> Self {
    Self {
      columns: 80,
      rows: 24,
      pixel_width: 0,
      pixel_height: 0,
    }
  }
}

/// An independently controlled capability of an attached terminal client.
///
/// Input and PTY layout intentionally have separate owners. For example, a
/// phone may view and type into a desktop-sized session without changing its
/// layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseKind {
  Input,
  Layout,
}

/// Lease state as observed by one attached client.
///
/// The daemon deliberately does not expose another attachment's identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseStatus {
  pub held: bool,
  pub owned_by_client: bool,
  /// Input handoff state on connections negotiating 1.5.35 or later.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub input_control: Option<Box<InputControl>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalCheckpoint {
  pub format: String,
  pub format_version: u16,
  pub sequence: u64,
  pub terminal_size: TerminalSize,
  pub payload: Vec<u8>,
  pub input_prefix: Vec<u8>,
}

impl TerminalCheckpoint {
  #[must_use]
  pub fn is_supported(&self) -> bool {
    self.format == TERMINAL_CHECKPOINT_FORMAT
      && self.format_version == TERMINAL_CHECKPOINT_FORMAT_VERSION
  }
}

/// Bounded, normalized logical lines above an authoritative live checkpoint.
///
/// These lines contain no terminal controls. Revisions replace the rolling
/// window, including after resize. A new generation clears the previous window.
/// With a manifest, `lines` is only the small recent tail at `first_line`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalHistorySnapshot {
  pub format: String,
  pub format_version: u16,
  /// Raw-output boundary shared with the accompanying terminal checkpoint.
  pub sequence: u64,
  pub generation: u64,
  pub revision: u64,
  pub retained_bytes: u64,
  pub truncated: bool,
  pub lines: Vec<String>,
}

impl TerminalHistorySnapshot {
  #[must_use]
  pub fn is_supported(&self) -> bool {
    self.format == TERMINAL_HISTORY_FORMAT && self.format_version == TERMINAL_HISTORY_FORMAT_VERSION
  }
}

/// A physical primary-scrollback row, preserving its continuation boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalHistoryRow {
  pub text: String,
  pub wrapped: bool,
  /// Character-indexed styles, omitted for legacy contracts and plain rows.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub styles: Vec<TerminalHistoryStyleSpan>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde skip predicates borrow the field.
fn is_zero(value: &u64) -> bool {
  *value == 0
}

/// Identifies one frozen, bounded history window paired with a live checkpoint.
/// Canonical content is UTF-8 JSONL of `TerminalHistoryRow`, including a final
/// newline. Byte pages can split rows and UTF-8 characters. SHA-256 checks this
/// content; it is not a permanent line identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalHistoryManifest {
  pub snapshot_id: String,
  pub sequence: u64,
  pub generation: u64,
  pub revision: u64,
  pub total_rows: u64,
  /// Transferable rows preceding this window. Independent of source truncation.
  #[serde(default, skip_serializing_if = "is_zero")]
  pub deferred_rows: u64,
  pub total_bytes: u64,
  pub total_lines: u64,
  pub first_line: u64,
  pub truncated: bool,
  pub content_hash: String,
  pub scrollback_limit: u64,
  /// Alternate transfer for clients with the named baseline, since 1.4.26.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub delta: Option<HistoryDeltaManifest>,
}

/// Reconstructs a full snapshot from an earlier verified snapshot and literal bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryDeltaManifest {
  /// SHA-256 of the baseline's complete encoded JSONL.
  pub baseline_hash: String,
  /// Bytes from the target outside the copy ranges, in target order.
  pub literal_bytes: u64,
  /// Nonempty copy ranges in target order with no target overlap.
  pub copies: Vec<HistoryDeltaCopy>,
}

/// Copies unchanged encoded JSONL rows from the baseline into the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryDeltaCopy {
  pub baseline_offset: u64,
  pub target_offset: u64,
  pub bytes: u64,
}

/// Normalize complete logical lines, excluding a wrapped prefix which still
/// continues in the live grid. Keep the bounded window's newest complete lines.
#[must_use]
pub fn normalize_history_rows(rows: &[TerminalHistoryRow]) -> Vec<String> {
  let mut lines = std::collections::VecDeque::new();
  let mut pending = String::new();
  let mut retained_bytes = 0;
  for row in rows {
    pending.push_str(&row.text);
    if !row.wrapped {
      let line = pending.trim_end().to_owned();
      pending.clear();
      retained_bytes += line.len() + 1;
      lines.push_back(line);
      while retained_bytes > MAX_NORMALIZED_HISTORY_BYTES {
        if let Some(old) = lines.pop_front() {
          retained_bytes -= old.len() + 1;
        }
      }
    }
  }
  lines.into()
}

/// Number of UTF-8 text bytes in every pane's retained complete history lines.
/// This excludes live grids, styles, framing and incomplete wrapped prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHistoryStatistics {
  pub session_id: String,
  pub retained_bytes: u64,
}

/// Count all retained complete logical lines, without the normalized-tail cap.
/// Each line contributes its UTF-8 text with trailing whitespace removed and
/// one line-feed byte. A wrapped prefix continuing into the live grid is omitted.
#[must_use]
pub fn retained_history_text_bytes(rows: &[TerminalHistoryRow]) -> u64 {
  let mut bytes = 0_u64;
  let mut pending = String::new();
  for row in rows {
    pending.push_str(&row.text);
    if !row.wrapped {
      bytes = bytes.saturating_add(pending.trim_end().len() as u64 + 1);
      pending.clear();
    }
  }
  bytes
}

/// The shell program that most recently reported session awareness metadata.
///
/// `Unknown` means no supported shell integration has reported its identity;
/// it does not attempt to infer a shell from rendered terminal output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellType {
  Bash,
  Fish,
  Pwsh,
  Zsh,
  Cmd,
  Sh,
  #[default]
  Unknown,
}

/// Shell-awareness features advertised by a shell integration.
///
/// A capability only says that the integration can report a value. The value
/// may still be absent when it is not meaningful, unavailable, or withheld by
/// a daemon visibility policy.
#[allow(
  clippy::struct_excessive_bools,
  reason = "the wire format deliberately exposes independent named capabilities"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellCapabilities {
  pub reports_cwd: bool,
  pub reports_command_line: bool,
  pub reports_cursor: bool,
  pub reports_prompt_phase: bool,
  /// The integration can report a bounded, non-editable command summary
  /// while the shell is waiting for that command to finish.
  #[serde(default)]
  pub reports_running_command: bool,
}

/// Describes the shell integration currently associated with a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellDescriptor {
  pub shell_type: ShellType,
  /// Version of the shell-integration report format, if one reported it.
  pub integration_version: Option<u16>,
  pub capabilities: ShellCapabilities,
}

impl Default for ShellDescriptor {
  fn default() -> Self {
    Self {
      shell_type: ShellType::Unknown,
      integration_version: None,
      capabilities: ShellCapabilities::default(),
    }
  }
}

/// The shell's high-level interaction phase.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPhase {
  /// No supported integration has reported a prompt phase.
  #[default]
  Unknown,
  /// The shell is ready at an empty prompt.
  AtPrompt,
  /// The shell is accepting an editable command line.
  Editing,
  /// The shell has accepted a command and is waiting for it to complete.
  Running,
}

/// The current editable shell command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandLine {
  pub text: String,
  /// Optional Unicode scalar-value offset into [`Self::text`].
  pub cursor_scalar_offset: Option<u32>,
}

impl CommandLine {
  /// Returns whether `cursor_scalar_offset`, when present, is within
  /// [`Self::text`].
  #[must_use]
  pub fn has_valid_cursor(&self) -> bool {
    let Some(cursor_scalar_offset) = self.cursor_scalar_offset else {
      return true;
    };
    let Ok(cursor_scalar_offset) = usize::try_from(cursor_scalar_offset) else {
      return false;
    };

    cursor_scalar_offset <= self.text.chars().count()
  }
}

/// A presentation hint derived from terminal alternate-screen state.
///
/// This is not an authoritative classification of an application. Some TUIs
/// do not use the alternate screen, and some non-TUI programs do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuiHint {
  /// The terminal parser has not established an alternate-screen state yet.
  #[default]
  Unknown,
  /// The terminal is using its normal inline screen buffer.
  Inline,
  /// The terminal parser observed the alternate screen buffer as active.
  AlternateScreen,
}

/// Current shell-awareness metadata for one session.
///
/// `observed_sequence` is the raw-output next offset when this state was
/// observed: every raw byte below it has reached the daemon. It is metadata
/// for correlating display state with output, never a resume cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellState {
  /// Monotonically increasing, session-scoped state revision.
  pub revision: u64,
  pub observed_sequence: u64,
  pub shell: ShellDescriptor,
  /// The target-local shell working directory, reported by shell integration
  /// or observed from its OS process as a best-effort fallback.
  ///
  /// Clients may send this value back only to the same daemon for operations
  /// such as creating another session in the current directory. It is not a
  /// portable path across hosts.
  pub cwd: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cwd_source: Option<CwdSource>,
  /// Native process observations, independent of shell-integration capability
  /// and command-text visibility. Contains no arguments or environment.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub process: Option<ShellProcessState>,
  /// A daemon-derived presentation of `cwd`, with the target user's home
  /// directory abbreviated to `~` when possible.
  ///
  /// This additive field defaults to absent when reading snapshots from a
  /// daemon that predates home-relative display paths.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cwd_display: Option<String>,
  pub prompt_phase: PromptPhase,
  /// True when a visibility policy deliberately omitted the current command.
  /// When true, `current_command_line` must be `None`.
  pub command_line_redacted: bool,
  /// Omitted when no current editable line is available or visible.
  pub current_command_line: Option<CommandLine>,
  /// True when a visibility policy deliberately omitted the running-command
  /// summary. When true, `running_command` must be `None`.
  #[serde(default)]
  pub running_command_redacted: bool,
  /// A bounded shell-reported command summary while `prompt_phase` is
  /// `running`. This is never an editable buffer.
  #[serde(default)]
  pub running_command: Option<String>,
  pub tui_hint: TuiHint,
  /// Live, untrusted OSC 7501 reports for this terminal. Absent on legacy
  /// connections. Sharing avoids copying every message for each keystroke.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub program_status: Option<std::sync::Arc<ProgramStatus>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CwdSource {
  ShellIntegration,
  Process,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellProcessState {
  pub pid: u32,
  pub name: Option<String>,
  pub foreground: ForegroundProcess,
}

/// OS job control does not establish shell prompt state or a command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ForegroundProcess {
  Unknown,
  Shell,
  Child { pid: u32, name: Option<String> },
}

impl ShellState {
  /// Returns the target-derived display path, falling back to the raw working
  /// directory for snapshots produced by an older daemon.
  #[must_use]
  pub fn displayed_cwd(&self) -> Option<&str> {
    self.cwd_display.as_deref().or(self.cwd.as_deref())
  }

  /// Returns whether the command-line fields obey their privacy and cursor
  /// invariants.
  #[must_use]
  pub fn has_valid_command_line(&self) -> bool {
    match &self.current_command_line {
      Some(command_line) => {
        !self.command_line_redacted
          && matches!(
            self.prompt_phase,
            PromptPhase::AtPrompt | PromptPhase::Editing
          )
          && command_line.has_valid_cursor()
      }
      None => true,
    }
  }

  /// Returns whether the running-command fields obey their privacy,
  /// capability, phase, and bounded-text invariants.
  #[must_use]
  pub fn has_valid_running_command(&self) -> bool {
    match &self.running_command {
      Some(command) => {
        !self.running_command_redacted
          && self.shell.capabilities.reports_running_command
          && self.prompt_phase == PromptPhase::Running
          && is_valid_running_command(command)
      }
      None => true,
    }
  }

  /// Returns whether every shell-awareness field obeys its wire invariants.
  #[must_use]
  pub fn has_valid_metadata(&self) -> bool {
    let valid_process = self.process.as_ref().is_none_or(|process| {
      process.pid > 0
        && process.name.as_deref().is_none_or(is_valid_running_command)
        && match &process.foreground {
          ForegroundProcess::Unknown | ForegroundProcess::Shell => true,
          ForegroundProcess::Child { pid, name } => {
            *pid > 0 && *pid != process.pid && name.as_deref().is_none_or(is_valid_running_command)
          }
        }
    });
    self.has_valid_command_line()
      && self.has_valid_running_command()
      && valid_process
      && (self.cwd.is_some() || self.cwd_source.is_none())
  }

  /// Returns this snapshot with command metadata filtered for one viewer.
  ///
  /// Visibility is evaluated by the daemon from the attachment's explicit
  /// request and current input lease. The fields remain in every complete
  /// snapshot so clients can distinguish unavailable data from policy
  /// redaction.
  #[must_use]
  pub fn filtered_for_visibility(
    mut self,
    may_view_command_line: bool,
    may_view_running_command: bool,
  ) -> Self {
    self.command_line_redacted = false;
    if !may_view_command_line && self.current_command_line.is_some() {
      self.current_command_line = None;
      self.command_line_redacted = true;
    }
    self.running_command_redacted = false;
    if !may_view_running_command && self.running_command.is_some() {
      self.running_command = None;
      self.running_command_redacted = true;
    }
    self
  }
}

/// Returns whether a running-command title summary is safe to retain.
///
/// The summary is a bounded non-empty UTF-8 string without control
/// characters. It intentionally does not attempt to parse command syntax.
#[must_use]
pub fn is_valid_running_command(command: &str) -> bool {
  !command.is_empty()
    && command.len() <= MAX_RUNNING_COMMAND_BYTES
    && !command.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
  pub program: String,
  pub arguments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
  Running,
  Exited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
  /// Server-owned view bound exclusively to this root session.
  pub view_id: String,
  /// Terminal represented by the size and sequence fields below.
  pub terminal_id: String,
  pub session_id: String,
  pub name: String,
  pub status: SessionStatus,
  pub created_at_ms: u64,
  pub next_sequence: u64,
  pub terminal_size: TerminalSize,
}

/// One client process, or one logical attachment for clients without process metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionViewer {
  #[serde(flatten)]
  pub identity: ctl_core::presence::ClientIdentity,
  pub legacy: bool,
  pub connected_attachments: usize,
  pub reconnecting_attachments: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUsage {
  #[serde(flatten)]
  pub session: SessionInfo,
  /// None means an older daemon did not provide client presence.
  pub clients: Option<Vec<SessionViewer>>,
}

impl SessionUsage {
  #[must_use]
  pub fn unused(&self) -> Option<bool> {
    self.clients.as_ref().map(|clients| {
      clients
        .iter()
        .all(|client| client.connected_attachments == 0)
    })
  }
}

/// Optional metadata for the opening attach or resume frame.
#[derive(Debug, Serialize, Deserialize)]
pub struct OpeningRequest {
  #[serde(flatten)]
  pub request: ClientMessage,
  /// Newest physical rows to transfer at each checkpoint, since 1.5.36.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub history_rows: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub client_identity: Option<ctl_core::presence::ClientIdentity>,
}

/// A server-owned composition. Every terminal occurs exactly once in its layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewInfo {
  pub session_name: String,
  pub view_id: String,
  pub session_id: String,
  pub revision: u64,
  pub canvas_size: TerminalSize,
  /// Placed panes in paint order, before zoom. Detached members have no geometry.
  pub panes: Vec<PaneGeometry>,
  /// One visible terminal expanded to the canvas without changing the layout.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub zoomed_terminal_id: Option<String>,
  pub layout: ViewLayout,
  pub terminals: Vec<TerminalInfo>,
}

impl ViewInfo {
  /// Effective visible geometry. The saved layout remains in `panes`.
  #[must_use]
  pub fn visible_panes(&self) -> Vec<PaneGeometry> {
    if let Some(terminal_id) = &self.zoomed_terminal_id
      && self
        .panes
        .iter()
        .any(|pane| &pane.terminal_id == terminal_id)
    {
      return vec![PaneGeometry {
        terminal_id: terminal_id.clone(),
        left: 0,
        top: 0,
        columns: self.canvas_size.columns,
        rows: self.canvas_size.rows,
      }];
    }
    self.panes.clone()
  }
}

/// Cell coordinates within a view. Split dividers occupy one unallocated cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneGeometry {
  pub terminal_id: String,
  pub left: u16,
  pub top: u16,
  pub columns: u16,
  pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
  pub terminal_id: String,
  pub name: String,
  pub created_at_ms: u64,
  pub next_sequence: u64,
  pub terminal_size: TerminalSize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis {
  Horizontal,
  Vertical,
}

/// Direction in which to move the nearest matching split divider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeDirection {
  Left,
  Right,
  Up,
  Down,
}

/// Exact split divider target and absolute gap-cell position within its canvas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DividerResize {
  pub view_id: String,
  pub expected_revision: u64,
  pub split_path: Vec<u16>,
  pub boundary: u16,
  pub position: u16,
}

/// Pane identity and source topology observed before an attached move request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneTarget {
  pub session_id: String,
  pub view_id: String,
  pub expected_revision: u64,
  pub terminal_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", from = "LegacyViewLayout")]
pub enum ViewLayout {
  /// Optional root wrapper. Floating panes are ordered back to front.
  Layers {
    tiled: Option<Box<ViewLayout>>,
    floating: Vec<FloatingPane>,
    detached: Vec<String>,
  },
  Terminal {
    terminal_id: String,
  },
  Split {
    axis: SplitAxis,
    children: Vec<ViewLayout>,
    /// Positive relative child extents; omitted weights retain equal splits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    weights: Vec<u32>,
  },
}

// Decode old tab groups as splits, preserving every terminal and child order.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LegacyViewLayout {
  Layers {
    tiled: Option<Box<ViewLayout>>,
    floating: Vec<FloatingPane>,
    detached: Vec<String>,
  },
  Terminal {
    terminal_id: String,
  },
  Split {
    axis: SplitAxis,
    children: Vec<ViewLayout>,
    #[serde(default)]
    weights: Vec<u32>,
  },
  Tabs {
    children: Vec<ViewLayout>,
  },
}

impl From<LegacyViewLayout> for ViewLayout {
  fn from(layout: LegacyViewLayout) -> Self {
    match layout {
      LegacyViewLayout::Layers {
        tiled,
        floating,
        detached,
      } => Self::Layers {
        tiled,
        floating,
        detached,
      },
      LegacyViewLayout::Terminal { terminal_id } => Self::Terminal { terminal_id },
      LegacyViewLayout::Split {
        axis,
        children,
        weights,
      } => Self::Split {
        axis,
        children,
        weights,
      },
      LegacyViewLayout::Tabs { children } => Self::Split {
        axis: SplitAxis::Horizontal,
        children,
        weights: Vec::new(),
      },
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
  Handshake {
    protocol: ProtocolOffer,
    client_name: String,
    client_version: String,
  },
  CreateSession {
    name: Option<String>,
    command: Option<CommandSpec>,
    working_directory: Option<String>,
    terminal_size: TerminalSize,
  },
  ListSessions,
  ArchiveSession {
    session: String,
  },
  ListSessionClients,
  /// Rename an existing root without replacing its terminals or layout.
  RenameSession {
    session: String,
    name: String,
  },
  GetView {
    session: String,
  },
  /// Create a new terminal beside an existing terminal in its view.
  SplitTerminal {
    terminal_id: String,
    axis: SplitAxis,
    command: Option<CommandSpec>,
    working_directory: Option<String>,
    terminal_size: TerminalSize,
  },
  /// Replace layout only; membership must remain unchanged.
  UpdateView {
    session: String,
    expected_revision: u64,
    layout: ViewLayout,
  },
  /// Attached-only zoom mutation requiring this attachment's layout lease.
  /// `None` restores the saved split geometry.
  SetViewZoom {
    terminal_id: Option<String>,
  },
  /// Attached-only shared divider movement requiring this view's layout lease.
  ResizePane {
    request_id: String,
    terminal_id: String,
    direction: ResizeDirection,
    amount: u16,
  },
  /// Attached-only pointer resize of an exact divider in a previously observed view.
  ResizeDivider {
    request_id: String,
    #[serde(flatten)]
    divider: DividerResize,
  },
  /// Attached-only atomic adjacent swap with source identity/revision guards.
  SwapPane {
    request_id: String,
    target: PaneTarget,
    previous: bool,
  },
  /// Attached-only atomic promotion into a new flat session.
  BreakPane {
    request_id: String,
    target: PaneTarget,
    name: Option<String>,
  },
  EditPane {
    #[serde(flatten)]
    edit: Box<PaneEdit>,
  },
  PromoteTerminal {
    terminal_id: String,
    name: Option<String>,
  },
  MergeSessions {
    source: String,
    destination: String,
  },
  KillTerminal {
    terminal_id: String,
  },
  SubscribeEvents {
    scope: EventScope,
    topics: Vec<EventTopic>,
  },
  /// A single explicit PTY write. This request never attaches or changes a lease.
  SendPane {
    terminal_id: String,
    data: PaneInput,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    if_idle: bool,
  },
  /// Snapshot the active screen or a tail of retained rows without attaching.
  CapturePane {
    session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lines: Option<u16>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    join_wrapped: bool,
  },
  /// Retrieves the latest shell-awareness state without creating an attachment.
  GetShellState {
    session: String,
  },
  AttachSession {
    session: String,
    resume_from: Option<u64>,
    terminal_size: TerminalSize,
    /// Claim input if no other attached client currently owns it. This never
    /// takes the lease from another client.
    request_input_lease: bool,
    /// Claim PTY layout ownership if unheld. A successful request applies the
    /// terminal size in this attach request as an explicit resize.
    request_layout_lease: bool,
    /// Request the current editable command line in shell-awareness state.
    /// The daemon may redact it according to its visibility policy.
    request_command_line: bool,
    /// Request the current running-command summary in shell-awareness state.
    /// The daemon may redact it according to its visibility policy.
    #[serde(default)]
    request_running_command: bool,
    /// Maximum raw output the daemon may send beyond renderer-applied state.
    #[serde(default = "default_presentation_window_bytes")]
    presentation_window_bytes: u64,
  },
  /// Rebinds a new transport to a recently disconnected logical attachment.
  ///
  /// The opaque token is issued only in `attached`, remains memory-only, and
  /// preserves the attachment's existing input/layout lease ownership.
  ResumeAttachment {
    session: String,
    attachment_token: String,
    resume_from: Option<u64>,
    terminal_size: TerminalSize,
    request_command_line: bool,
    #[serde(default)]
    request_running_command: bool,
    /// Maximum raw output the daemon may send beyond renderer-applied state.
    #[serde(default = "default_presentation_window_bytes")]
    presentation_window_bytes: u64,
  },
  KillSession {
    session: String,
  },
  Input {
    data: Vec<u8>,
  },
  /// Carries the ownership revision observed when the bytes were queued.
  InputForLease {
    revision: u64,
    data: Vec<u8>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    terminal_reply: bool,
  },
  Resize {
    terminal_size: TerminalSize,
  },
  AcquireLease {
    lease: LeaseKind,
  },
  /// An explicit handoff. Passive attach and recovery never send this.
  RequestInput {
    request: InputRequest,
    expected_revision: u64,
  },
  RespondInput {
    request_id: u64,
    decision: InputDecision,
  },
  ReleaseLease {
    lease: LeaseKind,
  },
  /// Confirms that an attached client is still reachable without affecting
  /// terminal input or layout ownership.
  Heartbeat {
    nonce: u64,
  },
  /// Selects delivery for this transport only. Stream is always the default.
  SetDeliveryMode {
    mode: DeliveryMode,
  },
  /// Advances the daemon's per-attachment presentation window after the
  /// renderer has applied a checkpoint, contiguous output or a whole screen delta.
  PresentationApplied {
    sequence: u64,
  },
  /// Fetch one byte-bounded page from this attachment's pinned snapshot.
  HistoryRequest {
    snapshot_id: String,
    offset: u64,
    max_bytes: u64,
  },
  /// Fetch one page of literal bytes for an offered delta. The offset is in
  /// the concatenated literal stream.
  HistoryDeltaRequest {
    snapshot_id: String,
    baseline_hash: String,
    offset: u64,
    max_bytes: u64,
  },
  /// Allow Zstandard for this page. A baseline selects the delta literal stream.
  HistoryZstdRequest {
    snapshot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baseline_hash: Option<String>,
    offset: u64,
    max_bytes: u64,
  },
  /// Confirms that the client verified the full history and can use it as a baseline.
  HistoryReceived {
    snapshot_id: String,
    content_hash: String,
  },
  /// Recover a fresh checkpoint without acquiring an input or layout lease.
  RequestCheckpoint {
    /// Change the window for this attachment. Omission keeps the current depth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_rows: Option<u64>,
  },
  Detach,
}

const fn default_presentation_window_bytes() -> u64 {
  DEFAULT_PRESENTATION_WINDOW_BYTES
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
  InvalidRequest,
  InvalidSessionName,
  ProtocolVersionMismatch,
  SequenceAhead,
  SessionAlreadyExists,
  SessionNotFound,
  AttachmentResumeRejected,
  InputLeaseRequired,
  InputLeaseHeld,
  LayoutLeaseRequired,
  Internal,
}

/// Correlated pane resize acknowledgement, including unchanged boundary results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneResizeOutcome {
  Applied { view: Box<ViewInfo> },
  Rejected { code: ErrorCode, message: String },
}

/// Correlated move result. A presenter chooses whether to follow a promotion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneMoveOutcome {
  Swapped {
    view: Box<ViewInfo>,
  },
  Promoted {
    view: Box<ViewInfo>,
    source_view: Box<ViewInfo>,
  },
  Rejected {
    code: ErrorCode,
    message: String,
  },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
  PaneSent {
    receipt: PaneSent,
  },
  PaneCaptured {
    capture: PaneCapture,
  },
  PaneEdited {
    receipt: PaneReceipt,
  },
  Event {
    #[serde(flatten)]
    frame: EventFrame,
  },
  PaneMoveResult {
    request_id: String,
    outcome: PaneMoveOutcome,
  },
  PaneResizeResult {
    request_id: String,
    outcome: PaneResizeOutcome,
  },
  HandshakeAccepted {
    protocol_version: ProtocolVersion,
    protocols: Vec<ctl_core::component::ProtocolInfo>,
    server_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build: Option<ctl_core::component::ComponentBuildInfo>,
    /// Suggested cadence for attached-client heartbeats.
    heartbeat_interval_ms: u64,
    /// Maximum interval without client activity before an attachment expires.
    attachment_liveness_timeout_ms: u64,
  },
  ViewSnapshot {
    view: ViewInfo,
  },
  SessionCreated {
    session: SessionInfo,
  },
  SessionRenamed {
    session: SessionInfo,
  },
  ArchiveReady {
    compressed_bytes: u64,
  },
  ArchiveUnavailable,
  ArchiveChunk {
    data: Vec<u8>,
  },
  SessionList {
    sessions: Vec<SessionInfo>,
  },
  SessionClients {
    sessions: Vec<SessionUsage>,
  },
  ShellStateResponse {
    session: SessionInfo,
    shell_state: ShellState,
  },
  Attached {
    /// Opaque, memory-only credential for reconnecting this logical
    /// attachment through a replacement transport.
    attachment_token: String,
    session: SessionInfo,
    earliest_sequence: u64,
    next_sequence: u64,
    replay_from: u64,
    history_gap: bool,
    checkpoint: Option<TerminalCheckpoint>,
    history: Option<Box<TerminalHistorySnapshot>>,
    history_manifest: Option<Box<TerminalHistoryManifest>>,
    terminal_size_mismatch: bool,
    input_lease: LeaseStatus,
    layout_lease: LeaseStatus,
    /// Complete shell-awareness state at attach time. An unsupported shell
    /// produces the default unknown state rather than omitting this snapshot.
    shell_state: ShellState,
  },
  /// Confirms that the daemon processed an explicit detach and released the
  /// logical attachment without reconnect grace.
  Detached,
  LeaseStatus {
    lease: LeaseKind,
    status: LeaseStatus,
    /// Contract 17 unsolicited state refresh. Direct replies omit this field
    /// to preserve the historical response-only wire shape.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    notification: bool,
  },
  /// Echoes an attached client's heartbeat nonce.
  HeartbeatAck {
    nonce: u64,
    /// Current full-session history under contract 1.2.22, independent of download.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_history: Option<SessionHistoryStatistics>,
  },
  /// Replaces the attached client's shell-awareness state with a newer,
  /// complete session snapshot.
  ShellStateChanged {
    state: ShellState,
  },
  /// Reports a PTY geometry transition in presentation adapters.
  ///
  /// `observed_sequence` is the raw-output next offset at the transition.
  /// This changes a terminal renderer's grid; it neither grants layout
  /// ownership nor changes a client's viewport. Version 14 daemon delivery
  /// uses a replacing checkpoint instead, because reflow can depend on
  /// history which a client has not downloaded yet.
  PtyGeometryChanged {
    terminal_size: TerminalSize,
    observed_sequence: u64,
  },
  Checkpoint {
    checkpoint: TerminalCheckpoint,
    history: Box<TerminalHistorySnapshot>,
    history_manifest: Option<Box<TerminalHistoryManifest>>,
    history_gap: bool,
  },
  /// One page of full snapshot bytes or delta literals, depending on the request.
  HistoryPage {
    snapshot_id: String,
    offset: u64,
    data: Vec<u8>,
    next_offset: Option<u64>,
  },
  /// The requested transfer expired or was replaced. Its identity lets a
  /// client ignore an obsolete failure after adopting a newer checkpoint.
  HistorySnapshotExpired {
    snapshot_id: String,
  },
  /// The delta could not be served. The client may request the full snapshot.
  HistoryDeltaUnavailable {
    snapshot_id: String,
  },
  /// Apply these VT writes atomically to the acknowledged screen at
  /// `sequence_start`. The resulting screen is the one at `sequence_end`.
  ScreenDelta {
    sequence_start: u64,
    sequence_end: u64,
    data: Vec<u8>,
  },
  Output {
    sequence_start: u64,
    sequence_end: u64,
    data: Vec<u8>,
  },
  SessionEnded {
    session_id: String,
    exit_code: Option<u32>,
  },
  Success,
  Error {
    code: ErrorCode,
    message: String,
  },
}

#[derive(Debug, Error)]
pub enum CodecError {
  #[error("I/O error: {0}")]
  Io(#[from] io::Error),
  #[error("frame length {actual} exceeds the maximum of {maximum} bytes")]
  FrameTooLarge { actual: usize, maximum: usize },
  #[error("invalid JSON frame: {0}")]
  Json(#[from] serde_json::Error),
  #[error("invalid binary server frame: {0}")]
  InvalidBinaryFrame(&'static str),
}

/// Serializes and writes one length-prefixed protocol frame.
///
/// # Errors
///
/// Returns an error when serialization fails, the encoded message is too
/// large, or the transport cannot be written or flushed.
pub async fn write_frame<W, T>(writer: &mut W, message: &T) -> Result<(), CodecError>
where
  W: AsyncWrite + Unpin,
  T: Serialize,
{
  write_sized_frame(writer, message).await.map(|_| ())
}

/// Writes a JSON frame and returns its encoded byte length, including the length prefix.
///
/// # Errors
/// Returns errors from serialization, frame size validation, or writing and flushing.
pub async fn write_sized_frame<W, T>(writer: &mut W, message: &T) -> Result<usize, CodecError>
where
  W: AsyncWrite + Unpin,
  T: Serialize,
{
  let payload = serde_json::to_vec(message)?;
  write_frame_parts(writer, &mut [0; 4], &payload).await
}

async fn write_frame_parts<W>(
  writer: &mut W,
  prefix: &mut [u8],
  data: &[u8],
) -> Result<usize, CodecError>
where
  W: AsyncWrite + Unpin,
{
  let length = (prefix.len() - 4) + data.len();
  if length > MAX_FRAME_SIZE {
    return Err(CodecError::FrameTooLarge {
      actual: length,
      maximum: MAX_FRAME_SIZE,
    });
  }

  #[allow(clippy::cast_possible_truncation)]
  let length = length as u32;
  prefix[..4].copy_from_slice(&length.to_be_bytes());
  writer.write_all(prefix).await?;
  writer.write_all(data).await?;
  writer.flush().await?;
  Ok(prefix.len() + data.len())
}

/// Reads and deserializes one length-prefixed protocol frame.
///
/// A clean end of stream before a new frame returns `Ok(None)`.
/// Do not cancel this function and reuse the stream: use [`FrameReader`] when
/// a read competes with other events in `select!`.
///
/// # Errors
///
/// Returns an error when the transport fails mid-frame, the declared frame is
/// too large, or its payload is not valid JSON for the requested type.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>, CodecError>
where
  R: AsyncRead + Unpin,
  T: DeserializeOwned,
{
  FrameReader::new(reader).read_frame().await
}

/// Reads a JSON frame and returns its decoded message and encoded byte length,
/// including the length prefix. A clean end of stream returns `Ok(None)`.
/// Use [`FrameReader`] when other events can cancel the read.
///
/// # Errors
/// Returns errors for a partial, oversized, or invalid frame.
pub async fn read_sized_frame<R, T>(reader: &mut R) -> Result<Option<(T, usize)>, CodecError>
where
  R: AsyncRead + Unpin,
  T: DeserializeOwned,
{
  FrameReader::new(reader).read_sized_frame().await
}

/// Reads one server message with the selected contract's framing.
/// A clean end of stream before a new frame returns `Ok(None)`.
/// Do not cancel this function and reuse the stream: use
/// [`FrameReader::read_server_frame`] when reads compete with other events.
/// # Errors
/// Returns an error when the transport fails mid-frame, the declared frame is
/// too large, or its payload cannot be decoded under the selected contract.
pub async fn read_server_frame<R>(
  reader: &mut R,
  version: ProtocolVersion,
) -> Result<Option<ServerMessage>, CodecError>
where
  R: AsyncRead + Unpin,
{
  FrameReader::new(reader).read_server_frame(version).await
}

/// A framed reader that retains partial headers and bodies across cancellation.
/// Keep this value alive when selecting reads against unrelated events.
pub struct FrameReader<R> {
  reader: R,
  header: [u8; 4],
  header_read: usize,
  payload: Vec<u8>,
  payload_read: usize,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
  /// Wraps a stream without reading ahead across frame boundaries.
  #[must_use]
  pub fn new(reader: R) -> Self {
    Self {
      reader,
      header: [0; 4],
      header_read: 0,
      payload: Vec::new(),
      payload_read: 0,
    }
  }

  /// Reads a frame, preserving consumed bytes if the future is cancelled.
  ///
  /// # Errors
  /// Returns errors for incomplete, oversized, or invalid frames. Callers should
  /// close the connection on an error.
  pub async fn read_frame<T: DeserializeOwned>(&mut self) -> Result<Option<T>, CodecError> {
    Ok(self.read_sized_frame().await?.map(|(message, _)| message))
  }

  /// Reads a frame and returns its decoded message and encoded byte length,
  /// including the length prefix. Partial reads survive cancellation.
  ///
  /// # Errors
  /// Returns errors for incomplete, oversized, or invalid frames.
  pub async fn read_sized_frame<T: DeserializeOwned>(
    &mut self,
  ) -> Result<Option<(T, usize)>, CodecError> {
    let Some(payload) = self.read_payload().await? else {
      return Ok(None);
    };
    let message = serde_json::from_slice(&payload)?;
    Ok(Some((message, self.header.len() + payload.len())))
  }

  /// Reads a server message, preserving consumed bytes if the future is cancelled.
  /// Use [`Self::read_server_frame_with_compression`] when requesting Zstandard.
  /// # Errors
  /// Returns errors for incomplete, oversized, or invalid frames. Callers should
  /// close the connection on an error.
  pub async fn read_server_frame(
    &mut self,
    version: ProtocolVersion,
  ) -> Result<Option<ServerMessage>, CodecError> {
    self
      .read_server_frame_with_compression(version, HistoryCompression::None)
      .await
  }

  /// Reads a server frame with the compression allowed for requested history.
  /// Partial reads survive cancellation. Raw and compact pages remain valid
  /// when Zstandard is enabled.
  ///
  /// # Errors
  /// Returns errors for incomplete, oversized, invalid or unsolicited frames.
  pub async fn read_server_frame_with_compression(
    &mut self,
    version: ProtocolVersion,
    compression: HistoryCompression,
  ) -> Result<Option<ServerMessage>, CodecError> {
    if !uses_binary_server_frames(version) {
      return match self.read_frame().await? {
        Some(ServerMessage::ScreenDelta { .. }) => Err(CodecError::InvalidBinaryFrame(
          "screen deltas require binary framing",
        )),
        other => Ok(other),
      };
    }
    self
      .read_payload()
      .await?
      .map(|payload| server_frame::decode(payload, version, compression))
      .transpose()
  }

  async fn read_payload(&mut self) -> Result<Option<Vec<u8>>, CodecError> {
    while self.header_read < self.header.len() {
      let count = self
        .reader
        .read(&mut self.header[self.header_read..])
        .await?;
      if count == 0 {
        return if self.header_read == 0 {
          Ok(None)
        } else {
          Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into())
        };
      }
      self.header_read += count;
    }
    let length = u32::from_be_bytes(self.header) as usize;
    if length > MAX_FRAME_SIZE {
      return Err(CodecError::FrameTooLarge {
        actual: length,
        maximum: MAX_FRAME_SIZE,
      });
    }
    self.payload.resize(length, 0);
    while self.payload_read < length {
      let count = self
        .reader
        .read(&mut self.payload[self.payload_read..])
        .await?;
      if count == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
      }
      self.payload_read += count;
    }
    self.header_read = 0;
    self.payload_read = 0;
    Ok(Some(std::mem::take(&mut self.payload)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn retained_history_statistics_count_full_utf8_logical_lines_without_tail_cap() {
    let rows = vec![
      TerminalHistoryRow {
        text: "é".into(),
        wrapped: true,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "界   ".into(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: String::new(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "not complete".into(),
        wrapped: true,
        styles: Vec::new(),
      },
    ];
    assert_eq!(retained_history_text_bytes(&rows), 7);
    let bytes = MAX_NORMALIZED_HISTORY_BYTES + 5;
    let rows = vec![TerminalHistoryRow {
      text: "x".repeat(bytes),
      wrapped: false,
      styles: Vec::new(),
    }];
    assert_eq!(retained_history_text_bytes(&rows), bytes as u64 + 1);
    assert_eq!(normalize_history_rows(&rows), Vec::<String>::new());
  }

  #[test]
  fn heartbeat_statistics_are_optional_and_preserve_legacy_wire_shape() {
    let legacy = serde_json::json!({ "type": "heartbeat_ack", "nonce": 42 });
    let message: ServerMessage = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(
      message,
      ServerMessage::HeartbeatAck {
        nonce: 42,
        session_history: None
      }
    );
    assert_eq!(serde_json::to_value(message).unwrap(), legacy);
    let current = ServerMessage::HeartbeatAck {
      nonce: 42,
      session_history: Some(SessionHistoryStatistics {
        session_id: "session".into(),
        retained_bytes: 8192,
      }),
    };
    let value = serde_json::to_value(&current).unwrap();
    assert_eq!(
      value["session_history"],
      serde_json::json!({ "session_id": "session", "retained_bytes": 8192 })
    );
    assert_eq!(
      serde_json::from_value::<ServerMessage>(value).unwrap(),
      current
    );
  }

  #[test]
  fn physical_history_normalization_preserves_blanks_and_omits_live_continuation() {
    let rows = vec![
      TerminalHistoryRow {
        text: "abc".into(),
        wrapped: true,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "def   ".into(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "   ".into(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "partial".into(),
        wrapped: true,
        styles: Vec::new(),
      },
    ];
    assert_eq!(normalize_history_rows(&rows), ["abcdef", ""]);
  }

  #[test]
  fn physical_history_normalization_keeps_the_newest_bounded_window() {
    let rows = vec![
      TerminalHistoryRow {
        text: "x".repeat(MAX_NORMALIZED_HISTORY_BYTES),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "tail".into(),
        wrapped: false,
        styles: Vec::new(),
      },
    ];
    assert_eq!(normalize_history_rows(&rows), ["tail"]);
  }

  #[test]
  fn checkpoint_depth_is_optional_and_only_negotiated_for_history_windows() {
    assert_eq!(initial_history_rows(24), 64);
    assert_eq!(initial_history_rows(100), 200);
    assert_eq!(initial_history_rows(u16::MAX), MAX_HISTORY_ROWS);
    for rows in [0, 1, 64, 10_000, 10_001, u64::MAX] {
      assert!(!valid_history_window(CONTRACT_V1_5_35, rows));
      assert_eq!(
        valid_history_window(PROTOCOL_VERSION, rows),
        (1..=10_000).contains(&rows)
      );
    }
    for history_rows in [None, Some(256)] {
      let message = ClientMessage::RequestCheckpoint { history_rows };
      let mut expected = serde_json::json!({"type":"request_checkpoint"});
      if let Some(rows) = history_rows {
        expected["history_rows"] = rows.into();
      }
      assert_eq!(serde_json::to_value(&message).unwrap(), expected);
      assert_eq!(
        serde_json::from_value::<ClientMessage>(expected).unwrap(),
        message
      );
    }
  }

  #[test]
  fn history_requests_and_byte_pages_round_trip_with_snake_case_fields() {
    let request = ClientMessage::HistoryRequest {
      snapshot_id: "snapshot".into(),
      offset: 7,
      max_bytes: 16,
    };
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["type"], "history_request");
    assert_eq!(
      serde_json::from_value::<ClientMessage>(encoded).unwrap(),
      request
    );
    let page = ServerMessage::HistoryPage {
      snapshot_id: "snapshot".into(),
      offset: 7,
      data: vec![0xe7, 0x95],
      next_offset: Some(9),
    };
    let encoded = serde_json::to_value(&page).unwrap();
    assert_eq!(encoded["type"], "history_page");
    assert_eq!(encoded["next_offset"], 9);
    assert_eq!(
      serde_json::from_value::<ServerMessage>(encoded).unwrap(),
      page
    );
  }

  #[test]
  fn history_expiration_carries_the_obsolete_snapshot_identity() {
    let message = ServerMessage::HistorySnapshotExpired {
      snapshot_id: "obsolete".into(),
    };
    let encoded = serde_json::to_value(&message).unwrap();
    assert_eq!(encoded["type"], "history_snapshot_expired");
    assert_eq!(encoded["snapshot_id"], "obsolete");
    assert_eq!(
      serde_json::from_value::<ServerMessage>(encoded).unwrap(),
      message
    );
  }

  #[test]
  fn history_manifest_preserves_the_full_snapshot_shape_and_round_trips_the_delta() {
    let full = serde_json::json!({
      "snapshot_id": "snapshot",
      "sequence": 7,
      "generation": 1,
      "revision": 3,
      "total_rows": 2,
      "total_bytes": 74,
      "total_lines": 2,
      "first_line": 1,
      "truncated": false,
      "content_hash": "a".repeat(64),
      "scrollback_limit": 2000,
    });
    let mut manifest = serde_json::from_value::<TerminalHistoryManifest>(full.clone()).unwrap();
    assert_eq!(manifest.delta, None);
    assert_eq!(serde_json::to_value(&manifest).unwrap(), full);

    let baseline_hash = "b".repeat(64);
    manifest.delta = Some(HistoryDeltaManifest {
      baseline_hash: baseline_hash.clone(),
      literal_bytes: 34,
      copies: vec![HistoryDeltaCopy {
        baseline_offset: 40,
        target_offset: 0,
        bytes: 40,
      }],
    });
    let encoded = serde_json::to_value(&manifest).unwrap();
    assert_eq!(
      encoded["delta"],
      serde_json::json!({
        "baseline_hash": baseline_hash,
        "literal_bytes": 34,
        "copies": [{"baseline_offset": 40, "target_offset": 0, "bytes": 40}]
      })
    );
    assert_eq!(
      serde_json::from_value::<TerminalHistoryManifest>(encoded).unwrap(),
      manifest
    );
  }

  #[test]
  fn zstd_history_requests_select_the_full_or_literal_stream() {
    for baseline_hash in [None, Some("a".repeat(64))] {
      let request = ClientMessage::HistoryZstdRequest {
        snapshot_id: "snapshot".into(),
        baseline_hash: baseline_hash.clone(),
        offset: 7,
        max_bytes: 65_536,
      };
      let mut expected = serde_json::json!({
        "type": "history_zstd_request", "snapshot_id": "snapshot",
        "offset": 7, "max_bytes": 65_536
      });
      if let Some(hash) = baseline_hash {
        expected["baseline_hash"] = hash.into();
      }
      assert_eq!(request.frame_type().name(), "history_zstd_request");
      assert_eq!(serde_json::to_value(&request).unwrap(), expected);
      assert_eq!(request, serde_json::from_value(expected).unwrap());
    }
  }

  #[test]
  fn incremental_history_messages_have_stable_wire_fields() {
    let baseline_hash = "a".repeat(64);
    let content_hash = "b".repeat(64);
    let request = ClientMessage::HistoryDeltaRequest {
      snapshot_id: "snapshot".into(),
      baseline_hash: baseline_hash.clone(),
      offset: 7,
      max_bytes: 16,
    };
    let received = ClientMessage::HistoryReceived {
      snapshot_id: "snapshot".into(),
      content_hash: content_hash.clone(),
    };
    for (message, expected) in [
      (
        request,
        serde_json::json!({
          "type": "history_delta_request", "snapshot_id": "snapshot",
          "baseline_hash": baseline_hash, "offset": 7, "max_bytes": 16
        }),
      ),
      (
        received,
        serde_json::json!({
          "type": "history_received", "snapshot_id": "snapshot", "content_hash": content_hash
        }),
      ),
    ] {
      assert_eq!(serde_json::to_value(&message).unwrap(), expected);
      assert_eq!(message, serde_json::from_value(expected).unwrap());
    }

    let unavailable = ServerMessage::HistoryDeltaUnavailable {
      snapshot_id: "snapshot".into(),
    };
    let expected =
      serde_json::json!({"type": "history_delta_unavailable", "snapshot_id": "snapshot"});
    assert_eq!(serde_json::to_value(&unavailable).unwrap(), expected);
    assert_eq!(unavailable, serde_json::from_value(expected).unwrap());
  }

  #[tokio::test]
  async fn cancelled_fragmented_reads_preserve_framing_and_the_next_message() {
    let expected = ClientMessage::Input {
      data: b"hello".to_vec(),
    };
    // Noncanonical JSON proves this is the received frame's size.
    let payload = [b" ".as_slice(), &serde_json::to_vec(&expected).unwrap()].concat();
    let length = u32::try_from(payload.len()).unwrap().to_be_bytes();
    let bytes = [length.as_slice(), payload.as_slice()].concat();
    let (mut writer, reader) = tokio::io::duplex(1024);
    let mut reader = FrameReader::new(reader);
    for byte in &bytes[..bytes.len() - 1] {
      writer.write_all(&[*byte]).await.unwrap();
      // Poll the read until pending, then simulate an unrelated ready event.
      tokio::select! {
        biased;
        result = reader.read_sized_frame::<ClientMessage>() => panic!("premature frame: {result:?}"),
        () = std::future::ready(()) => {}
      }
    }
    writer.write_all(&bytes[bytes.len() - 1..]).await.unwrap();
    assert_eq!(
      reader.read_sized_frame::<ClientMessage>().await.unwrap(),
      Some((expected, bytes.len()))
    );
    let list_size = write_sized_frame(&mut writer, &ClientMessage::ListSessions)
      .await
      .unwrap();
    assert_eq!(
      reader.read_sized_frame::<ClientMessage>().await.unwrap(),
      Some((ClientMessage::ListSessions, list_size))
    );
    drop(writer);
    assert_eq!(
      reader.read_sized_frame::<ClientMessage>().await.unwrap(),
      None
    );
  }

  fn shell_state() -> ShellState {
    ShellState {
      revision: 7,
      observed_sequence: 123,
      shell: ShellDescriptor {
        shell_type: ShellType::Zsh,
        integration_version: Some(1),
        capabilities: ShellCapabilities {
          reports_cwd: true,
          reports_command_line: true,
          reports_cursor: true,
          reports_prompt_phase: true,
          reports_running_command: false,
        },
      },
      cwd: Some("/work/ctmux".into()),
      cwd_display: Some("~/work/ctmux".into()),
      cwd_source: Some(CwdSource::ShellIntegration),
      process: None,
      prompt_phase: PromptPhase::Editing,
      command_line_redacted: false,
      current_command_line: Some(CommandLine {
        text: "cargo test".into(),
        cursor_scalar_offset: Some(10),
      }),
      running_command_redacted: false,
      running_command: None,
      tui_hint: TuiHint::Inline,
      program_status: None,
    }
  }

  #[tokio::test]
  async fn frames_round_trip() {
    let expected = ClientMessage::AttachSession {
      session: "work".into(),
      resume_from: Some(42),
      terminal_size: TerminalSize::default(),
      request_input_lease: true,
      request_layout_lease: false,
      request_command_line: false,
      request_running_command: true,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    };
    let (mut client, mut server) = tokio::io::duplex(1024);

    let write = tokio::spawn(async move { write_frame(&mut client, &expected).await });
    let actual: ClientMessage = read_frame(&mut server).await.unwrap().unwrap();

    write.await.unwrap().unwrap();
    assert_eq!(
      actual,
      ClientMessage::AttachSession {
        session: "work".into(),
        resume_from: Some(42),
        terminal_size: TerminalSize::default(),
        request_input_lease: true,
        request_layout_lease: false,
        request_command_line: false,
        request_running_command: true,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      }
    );
  }

  #[tokio::test]
  async fn lease_status_frame_round_trips() {
    let expected = ServerMessage::LeaseStatus {
      lease: LeaseKind::Layout,
      status: LeaseStatus {
        held: true,
        owned_by_client: false,
        input_control: None,
      },
      notification: false,
    };
    let (mut server, mut client) = tokio::io::duplex(1024);

    let write = tokio::spawn(async move { write_frame(&mut server, &expected).await });
    let actual: ServerMessage = read_frame(&mut client).await.unwrap().unwrap();

    write.await.unwrap().unwrap();
    assert_eq!(
      actual,
      ServerMessage::LeaseStatus {
        lease: LeaseKind::Layout,
        status: LeaseStatus {
          held: true,
          owned_by_client: false,
          input_control: None,
        },
        notification: false,
      }
    );
  }

  #[test]
  fn lease_notifications_are_distinct_from_historical_replies() {
    let reply = serde_json::json!({
      "type": "lease_status", "lease": "layout",
      "status": { "held": false, "owned_by_client": false }
    });
    let status: ServerMessage = serde_json::from_value(reply.clone()).unwrap();
    assert!(matches!(
      status,
      ServerMessage::LeaseStatus {
        notification: false,
        ..
      }
    ));
    assert_eq!(serde_json::to_value(status).unwrap(), reply);
    let notification = ServerMessage::LeaseStatus {
      lease: LeaseKind::Layout,
      status: LeaseStatus {
        held: false,
        owned_by_client: false,
        input_control: None,
      },
      notification: true,
    };
    let value = serde_json::to_value(&notification).unwrap();
    assert_eq!(value["notification"], true);
    assert_eq!(
      serde_json::from_value::<ServerMessage>(value).unwrap(),
      notification
    );
  }

  #[tokio::test]
  async fn heartbeat_frames_round_trip() {
    let expected = ClientMessage::Heartbeat { nonce: 42 };
    let (mut client, mut server) = tokio::io::duplex(1024);

    let write = tokio::spawn(async move { write_frame(&mut client, &expected).await });
    let actual: ClientMessage = read_frame(&mut server).await.unwrap().unwrap();

    write.await.unwrap().unwrap();
    assert_eq!(actual, ClientMessage::Heartbeat { nonce: 42 });
  }

  #[tokio::test]
  async fn shell_state_changed_frame_round_trips() {
    let expected = ServerMessage::ShellStateChanged {
      state: shell_state(),
    };
    let (mut server, mut client) = tokio::io::duplex(4096);

    let write = tokio::spawn(async move { write_frame(&mut server, &expected).await });
    let actual: ServerMessage = read_frame(&mut client).await.unwrap().unwrap();

    write.await.unwrap().unwrap();
    assert_eq!(
      actual,
      ServerMessage::ShellStateChanged {
        state: shell_state(),
      }
    );
  }

  #[tokio::test]
  async fn pty_geometry_changed_frame_round_trips() {
    let expected = ServerMessage::PtyGeometryChanged {
      terminal_size: TerminalSize {
        columns: 132,
        rows: 43,
        pixel_width: 1056,
        pixel_height: 860,
      },
      observed_sequence: 456,
    };
    let (mut server, mut client) = tokio::io::duplex(1024);

    let write = tokio::spawn(async move { write_frame(&mut server, &expected).await });
    let actual: ServerMessage = read_frame(&mut client).await.unwrap().unwrap();

    write.await.unwrap().unwrap();
    assert_eq!(
      actual,
      ServerMessage::PtyGeometryChanged {
        terminal_size: TerminalSize {
          columns: 132,
          rows: 43,
          pixel_width: 1056,
          pixel_height: 860,
        },
        observed_sequence: 456,
      }
    );
  }

  #[test]
  fn shell_state_json_uses_stable_snake_case_names() {
    let encoded = serde_json::to_value(ServerMessage::ShellStateChanged {
      state: shell_state(),
    })
    .unwrap();

    assert_eq!(encoded["type"], "shell_state_changed");
    assert_eq!(encoded["state"]["shell"]["shell_type"], "zsh");
    assert_eq!(
      encoded["state"]["current_command_line"]["cursor_scalar_offset"],
      10
    );
    assert_eq!(encoded["state"]["tui_hint"], "inline");
    assert_eq!(encoded["state"]["running_command"], serde_json::Value::Null);
    assert_eq!(encoded["state"]["cwd_display"], "~/work/ctmux");
  }

  #[test]
  fn version_six_shell_state_fixture_defaults_running_command_fields() {
    let fixture = r#"
      {
        "type": "shell_state_changed",
        "state": {
          "revision": 7,
          "observed_sequence": 123,
          "shell": {
            "shell_type": "zsh",
            "integration_version": 1,
            "capabilities": {
              "reports_cwd": true,
              "reports_command_line": true,
              "reports_cursor": true,
              "reports_prompt_phase": true
            }
          },
          "cwd": "/work/ctmux",
          "prompt_phase": "editing",
          "command_line_redacted": false,
          "current_command_line": {
            "text": "cargo test",
            "cursor_scalar_offset": 10
          },
          "tui_hint": "inline"
        }
      }
    "#;

    let ServerMessage::ShellStateChanged { state } = serde_json::from_str(fixture).unwrap() else {
      panic!("fixture must decode as shell_state_changed");
    };

    assert!(!state.shell.capabilities.reports_running_command);
    assert!(!state.running_command_redacted);
    assert_eq!(state.running_command, None);
    assert_eq!(state.cwd_display, None);
    assert_eq!(state.displayed_cwd(), Some("/work/ctmux"));
  }

  #[test]
  fn legacy_attach_fixture_defaults_running_command_request() {
    let fixture = r#"
      {
        "type": "attach_session",
        "session": "work",
        "resume_from": 42,
        "terminal_size": {
          "columns": 80,
          "rows": 24,
          "pixel_width": 0,
          "pixel_height": 0
        },
        "request_input_lease": true,
        "request_layout_lease": false,
        "request_command_line": true
      }
    "#;

    let ClientMessage::AttachSession {
      request_running_command,
      presentation_window_bytes,
      ..
    } = serde_json::from_str(fixture).unwrap()
    else {
      panic!("fixture must decode as attach_session");
    };

    assert!(!request_running_command);
    assert_eq!(presentation_window_bytes, DEFAULT_PRESENTATION_WINDOW_BYTES);
  }

  #[test]
  fn history_windows_retain_all_earlier_contracts() {
    assert_eq!(PROTOCOL_VERSION, ProtocolVersion::new(1, 5, 36));
    assert_eq!(PROTOCOL_BUILD, 36);
    assert_eq!(
      SUPPORTED_PROTOCOL_VERSIONS,
      &[
        CONTRACT_V1_0_13,
        CONTRACT_V1_1_14,
        CONTRACT_V1_1_15,
        CONTRACT_V1_1_16,
        CONTRACT_V1_1_17,
        CONTRACT_V1_1_18,
        CONTRACT_V1_1_19,
        CONTRACT_V1_1_20,
        CONTRACT_V1_2_21,
        CONTRACT_V1_2_22,
        CONTRACT_V1_3_23,
        CONTRACT_V1_4_24,
        CONTRACT_V1_4_25,
        CONTRACT_V1_4_26,
        CONTRACT_V1_4_27,
        CONTRACT_V1_4_28,
        CONTRACT_V1_5_29,
        CONTRACT_V1_5_30,
        CONTRACT_V1_5_31,
        CONTRACT_V1_5_32,
        CONTRACT_V1_5_33,
        CONTRACT_V1_5_34,
        CONTRACT_V1_5_35,
        CONTRACT_V1_5_36,
      ]
    );
  }

  #[test]
  fn pane_operations_require_their_own_published_contracts() {
    for &version in SUPPORTED_PROTOCOL_VERSIONS {
      assert_eq!(
        supports_event_subscriptions(version),
        matches!(
          version,
          CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_pane_lifecycle(version),
        matches!(
          version,
          CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_pane_capture(version),
        matches!(
          version,
          CONTRACT_V1_5_33 | CONTRACT_V1_5_34 | CONTRACT_V1_5_35 | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_pane_send(version),
        matches!(
          version,
          CONTRACT_V1_5_34 | CONTRACT_V1_5_35 | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_input_handoff(version),
        matches!(version, CONTRACT_V1_5_35 | CONTRACT_V1_5_36)
      );
      assert_eq!(
        supports_history_window(version),
        version == CONTRACT_V1_5_36
      );
    }
  }

  #[test]
  fn binary_server_frame_contract_retains_historical_features() {
    for &version in SUPPORTED_PROTOCOL_VERSIONS {
      assert_eq!(
        supports_state_delivery(version),
        matches!(
          version,
          CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_avt_deltas(version),
        matches!(
          version,
          CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_program_status(version),
        matches!(
          version,
          CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_session_archive(version),
        matches!(
          version,
          CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_incremental_history(version),
        matches!(
          version,
          CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
    }
  }

  #[test]
  fn historical_feature_gates_reject_unknown_versions() {
    let unknown = ProtocolVersion::new(1, 1, 21);
    assert!(!supports_input_handoff(unknown));
    assert!(!supports_pane_send(unknown));
    assert!(!supports_pane_capture(unknown));
    assert!(!supports_pane_lifecycle(unknown));
    assert!(!supports_event_subscriptions(unknown));
    assert!(!supports_compact_history(unknown));
    assert!(!supports_program_status(unknown));
    assert!(!supports_avt_deltas(unknown));
    assert!(!supports_state_delivery(unknown));
    assert!(!supports_session_archive(unknown));
    assert!(!supports_incremental_history(unknown));
    assert!(!supports_view_zoom(unknown));
    assert!(!supports_pane_resize(unknown));
    assert!(!supports_divider_resize(unknown));
    assert!(!supports_layout_lease_notifications(unknown));
    assert!(!supports_extended_keys(unknown));
    assert!(!supports_pane_moves(unknown));
    assert!(!supports_client_presence(unknown));
    assert!(!supports_session_rename(unknown));
    assert!(!supports_session_statistics(unknown));
    assert!(!supports_styled_history(unknown));
    assert_eq!(history_page_bytes(unknown), MAX_HISTORY_PAGE_BYTES);
  }

  #[test]
  fn history_page_limits_and_encodings_preserve_each_contract() {
    for &version in SUPPORTED_PROTOCOL_VERSIONS {
      assert_eq!(
        supports_compact_history(version),
        matches!(
          version,
          CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        history_page_bytes(version),
        if matches!(
          version,
          CONTRACT_V1_4_24
            | CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        ) {
          64 * 1024
        } else {
          MAX_HISTORY_PAGE_BYTES
        }
      );
    }
  }

  #[test]
  fn historical_feature_gates_preserve_each_contract() {
    for (version, zoom, pane, divider, keys, moves) in [
      (CONTRACT_V1_0_13, false, false, false, false, false),
      (CONTRACT_V1_1_14, false, false, false, false, false),
      (CONTRACT_V1_1_15, true, false, false, false, false),
      (CONTRACT_V1_1_16, true, true, false, false, false),
      (CONTRACT_V1_1_17, true, true, true, false, false),
      (CONTRACT_V1_1_18, true, true, true, true, false),
      (CONTRACT_V1_1_19, true, true, true, true, true),
      (CONTRACT_V1_1_20, true, true, true, true, true),
      (CONTRACT_V1_2_21, true, true, true, true, true),
      (CONTRACT_V1_2_22, true, true, true, true, true),
      (CONTRACT_V1_3_23, true, true, true, true, true),
      (CONTRACT_V1_4_24, true, true, true, true, true),
      (CONTRACT_V1_4_25, true, true, true, true, true),
      (CONTRACT_V1_4_26, true, true, true, true, true),
      (CONTRACT_V1_4_27, true, true, true, true, true),
      (CONTRACT_V1_4_28, true, true, true, true, true),
      (CONTRACT_V1_5_29, true, true, true, true, true),
      (CONTRACT_V1_5_30, true, true, true, true, true),
      (CONTRACT_V1_5_31, true, true, true, true, true),
      (CONTRACT_V1_5_32, true, true, true, true, true),
      (CONTRACT_V1_5_33, true, true, true, true, true),
      (CONTRACT_V1_5_34, true, true, true, true, true),
      (CONTRACT_V1_5_35, true, true, true, true, true),
      (CONTRACT_V1_5_36, true, true, true, true, true),
    ] {
      assert_eq!(supports_view_zoom(version), zoom);
      assert_eq!(supports_pane_resize(version), pane);
      assert_eq!(supports_divider_resize(version), divider);
      assert_eq!(supports_layout_lease_notifications(version), divider);
      assert_eq!(supports_extended_keys(version), keys);
      assert_eq!(supports_pane_moves(version), moves);
    }
  }

  #[test]
  fn historical_session_features_preserve_each_contract() {
    for &version in SUPPORTED_PROTOCOL_VERSIONS {
      assert_eq!(
        supports_client_presence(version),
        matches!(
          version,
          CONTRACT_V1_3_23
            | CONTRACT_V1_4_24
            | CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_session_rename(version),
        matches!(
          version,
          CONTRACT_V1_1_20
            | CONTRACT_V1_2_21
            | CONTRACT_V1_2_22
            | CONTRACT_V1_3_23
            | CONTRACT_V1_4_24
            | CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_session_statistics(version),
        matches!(
          version,
          CONTRACT_V1_2_22
            | CONTRACT_V1_3_23
            | CONTRACT_V1_4_24
            | CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
      assert_eq!(
        supports_styled_history(version),
        matches!(
          version,
          CONTRACT_V1_2_21
            | CONTRACT_V1_2_22
            | CONTRACT_V1_3_23
            | CONTRACT_V1_4_24
            | CONTRACT_V1_4_25
            | CONTRACT_V1_4_26
            | CONTRACT_V1_4_27
            | CONTRACT_V1_4_28
            | CONTRACT_V1_5_29
            | CONTRACT_V1_5_30
            | CONTRACT_V1_5_31
            | CONTRACT_V1_5_32
            | CONTRACT_V1_5_33
            | CONTRACT_V1_5_34
            | CONTRACT_V1_5_35
            | CONTRACT_V1_5_36
        )
      );
    }
  }

  #[test]
  fn session_rename_messages_have_snake_case_shapes() {
    let request = ClientMessage::RenameSession {
      session: "session-id".into(),
      name: "renamed".into(),
    };
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
      value,
      serde_json::json!({"type": "rename_session", "session": "session-id", "name": "renamed"})
    );
    assert_eq!(request, serde_json::from_value(value).unwrap());
    let session = SessionInfo {
      view_id: "view-id".into(),
      terminal_id: "terminal-id".into(),
      session_id: "session-id".into(),
      name: "renamed".into(),
      status: SessionStatus::Running,
      created_at_ms: 1,
      next_sequence: 0,
      terminal_size: TerminalSize::default(),
    };
    let response = ServerMessage::SessionRenamed { session };
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["type"], "session_renamed");
    assert_eq!(value["session"]["session_id"], "session-id");
    assert_eq!(value["session"]["name"], "renamed");
    assert_eq!(response, serde_json::from_value(value).unwrap());
  }

  #[test]
  fn view_zoom_preserves_membership_and_saved_geometry() {
    let canvas_size = TerminalSize::default();
    let layout = ViewLayout::Split {
      axis: SplitAxis::Horizontal,
      weights: Vec::new(),
      children: vec![
        ViewLayout::Terminal {
          terminal_id: "first".into(),
        },
        ViewLayout::Terminal {
          terminal_id: "second".into(),
        },
      ],
    };
    let mut view = ViewInfo {
      session_name: "work".into(),
      session_id: "session".into(),
      view_id: "view".into(),
      revision: 0,
      panes: layout.pane_geometry(&canvas_size).unwrap(),
      canvas_size,
      zoomed_terminal_id: None,
      layout,
      terminals: Vec::new(),
    };
    let saved = view.panes.clone();
    let old = serde_json::to_value(&view).unwrap();
    assert!(old.get("zoomed_terminal_id").is_none());
    let decoded: ViewInfo = serde_json::from_value(old).unwrap();
    assert_eq!(decoded.zoomed_terminal_id, None);
    view.zoomed_terminal_id = Some("second".into());
    assert_eq!(view.panes, saved);
    assert_eq!(
      view.visible_panes(),
      vec![PaneGeometry {
        terminal_id: "second".into(),
        left: 0,
        top: 0,
        columns: 80,
        rows: 24,
      }]
    );
    assert_eq!(
      serde_json::to_value(&view).unwrap()["zoomed_terminal_id"],
      "second"
    );
    view.zoomed_terminal_id = None;
    assert_eq!(view.visible_panes(), saved);
  }

  #[test]
  fn view_zoom_mutation_uses_stable_fields() {
    let encoded = serde_json::to_value(ClientMessage::SetViewZoom {
      terminal_id: Some("second".into()),
    })
    .unwrap();
    assert_eq!(
      encoded,
      serde_json::json!({
        "type": "set_view_zoom",
        "terminal_id": "second",
      })
    );
    let clear: ClientMessage = serde_json::from_value(serde_json::json!({
      "type": "set_view_zoom",
      "terminal_id": null,
    }))
    .unwrap();
    assert_eq!(clear, ClientMessage::SetViewZoom { terminal_id: None });
  }

  #[test]
  fn pane_resize_request_and_correlated_rejection_use_snake_case_fields() {
    let request = ClientMessage::ResizePane {
      request_id: "resize-1".into(),
      terminal_id: "pane".into(),
      direction: ResizeDirection::Left,
      amount: 5,
    };
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
      value,
      serde_json::json!({
        "type": "resize_pane", "request_id": "resize-1", "terminal_id": "pane",
        "direction": "left", "amount": 5,
      })
    );
    assert_eq!(request, serde_json::from_value(value).unwrap());
    let reply = ServerMessage::PaneResizeResult {
      request_id: "resize-1".into(),
      outcome: PaneResizeOutcome::Rejected {
        code: ErrorCode::LayoutLeaseRequired,
        message: "Resize lease required".into(),
      },
    };
    let value = serde_json::to_value(&reply).unwrap();
    assert_eq!(
      value,
      serde_json::json!({
        "type": "pane_resize_result", "request_id": "resize-1",
        "outcome": { "kind": "rejected", "code": "layout_lease_required", "message": "Resize lease required" },
      })
    );
    assert_eq!(reply, serde_json::from_value(value).unwrap());
  }

  #[test]
  fn exact_divider_resize_has_flat_snake_case_identity_revision_and_cell_position() {
    let request = ClientMessage::ResizeDivider {
      request_id: "drag-1".into(),
      divider: DividerResize {
        view_id: "view".into(),
        expected_revision: 9,
        split_path: vec![1, 0],
        boundary: 2,
        position: 64,
      },
    };
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
      value,
      serde_json::json!({
        "type": "resize_divider", "request_id": "drag-1", "view_id": "view", "expected_revision": 9,
        "split_path": [1, 0], "boundary": 2, "position": 64,
      })
    );
    assert_eq!(request, serde_json::from_value(value).unwrap());
  }

  #[test]
  fn pane_move_requests_preserve_nested_source_identity_and_revision() {
    let target = PaneTarget {
      session_id: "source-session".into(),
      view_id: "source-view".into(),
      expected_revision: 42,
      terminal_id: "pane".into(),
    };
    let target_json = serde_json::json!({
      "session_id": "source-session", "view_id": "source-view",
      "expected_revision": 42, "terminal_id": "pane",
    });
    for (request, expected) in [
      (
        ClientMessage::SwapPane {
          request_id: "swap-1".into(),
          target: target.clone(),
          previous: true,
        },
        serde_json::json!({ "type": "swap_pane", "request_id": "swap-1", "target": target_json, "previous": true }),
      ),
      (
        ClientMessage::BreakPane {
          request_id: "break-1".into(),
          target,
          name: Some("build logs".into()),
        },
        serde_json::json!({ "type": "break_pane", "request_id": "break-1", "target": target_json, "name": "build logs" }),
      ),
    ] {
      let encoded = serde_json::to_value(&request).unwrap();
      assert_eq!(encoded, expected);
      assert_eq!(
        serde_json::from_value::<ClientMessage>(encoded).unwrap(),
        request
      );
    }
  }

  #[test]
  fn pane_move_results_round_trip_both_views_and_correlated_rejections() {
    let source = pane_move_view("source", 8);
    let promoted = pane_move_view("promoted", 0);
    for (kind, outcome) in [
      (
        "swapped",
        PaneMoveOutcome::Swapped {
          view: Box::new(source.clone()),
        },
      ),
      (
        "promoted",
        PaneMoveOutcome::Promoted {
          view: Box::new(promoted),
          source_view: Box::new(source),
        },
      ),
      (
        "rejected",
        PaneMoveOutcome::Rejected {
          code: ErrorCode::LayoutLeaseRequired,
          message: "Resize lease required".into(),
        },
      ),
    ] {
      let reply = ServerMessage::PaneMoveResult {
        request_id: "move-1".into(),
        outcome,
      };
      let encoded = serde_json::to_value(&reply).unwrap();
      assert_eq!(encoded["type"], "pane_move_result");
      assert_eq!(encoded["request_id"], "move-1");
      assert_eq!(encoded["outcome"]["kind"], kind);
      if kind == "promoted" {
        assert_eq!(encoded["outcome"]["view"]["session_id"], "promoted");
        assert_eq!(encoded["outcome"]["source_view"]["session_id"], "source");
      }
      assert_eq!(
        serde_json::from_value::<ServerMessage>(encoded).unwrap(),
        reply
      );
    }
  }

  fn pane_move_view(session_id: &str, revision: u64) -> ViewInfo {
    let canvas_size = TerminalSize::default();
    let layout = ViewLayout::Terminal {
      terminal_id: "pane".into(),
    };
    ViewInfo {
      session_name: session_id.into(),
      session_id: session_id.into(),
      view_id: format!("{session_id}-view"),
      revision,
      panes: layout.pane_geometry(&canvas_size).unwrap(),
      canvas_size,
      zoomed_terminal_id: None,
      layout,
      terminals: Vec::new(),
    }
  }

  #[test]
  fn resume_attachment_uses_stable_snake_case_fields() {
    let encoded = serde_json::to_value(ClientMessage::ResumeAttachment {
      session: "work".into(),
      attachment_token: "secret".into(),
      resume_from: Some(42),
      terminal_size: TerminalSize::default(),
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    })
    .unwrap();

    assert_eq!(encoded["type"], "resume_attachment");
    assert_eq!(encoded["attachment_token"], "secret");
    assert_eq!(encoded["resume_from"], 42);
    assert_eq!(
      encoded["presentation_window_bytes"],
      DEFAULT_PRESENTATION_WINDOW_BYTES
    );
  }

  #[test]
  fn pty_geometry_changed_json_uses_stable_snake_case_names() {
    let encoded = serde_json::to_value(ServerMessage::PtyGeometryChanged {
      terminal_size: TerminalSize {
        columns: 132,
        rows: 43,
        pixel_width: 1056,
        pixel_height: 860,
      },
      observed_sequence: 456,
    })
    .unwrap();

    assert_eq!(encoded["type"], "pty_geometry_changed");
    assert_eq!(encoded["terminal_size"]["columns"], 132);
    assert_eq!(encoded["observed_sequence"], 456);
  }

  #[test]
  fn command_line_cursor_uses_unicode_scalar_offsets() {
    let valid_before_accent = CommandLine {
      text: "café".into(),
      cursor_scalar_offset: Some(3),
    };
    let valid_end = CommandLine {
      text: "café".into(),
      cursor_scalar_offset: Some(4),
    };
    let invalid_after_end = CommandLine {
      text: "café".into(),
      cursor_scalar_offset: Some(5),
    };

    assert!(valid_before_accent.has_valid_cursor());
    assert!(valid_end.has_valid_cursor());
    assert!(!invalid_after_end.has_valid_cursor());
  }

  #[test]
  fn shell_state_rejects_a_command_line_marked_as_redacted() {
    let mut state = shell_state();
    assert!(state.has_valid_command_line());

    state.command_line_redacted = true;
    assert!(!state.has_valid_command_line());

    state.current_command_line = None;
    assert!(state.has_valid_command_line());
  }

  #[test]
  fn shell_state_rejects_a_command_line_while_running() {
    let mut state = shell_state();
    state.prompt_phase = PromptPhase::Running;

    assert!(!state.has_valid_command_line());
  }

  #[test]
  fn shell_state_accepts_a_bounded_running_command_only_while_running() {
    let mut state = shell_state();
    state.prompt_phase = PromptPhase::Running;
    state.current_command_line = None;
    state.shell.capabilities.reports_running_command = true;
    state.running_command = Some("cargo test --workspace".into());

    assert!(state.has_valid_running_command());
    assert!(state.has_valid_metadata());

    state.prompt_phase = PromptPhase::AtPrompt;
    assert!(!state.has_valid_running_command());
  }

  #[test]
  fn shell_state_rejects_invalid_running_command_summaries() {
    let mut state = shell_state();
    state.prompt_phase = PromptPhase::Running;
    state.current_command_line = None;
    state.shell.capabilities.reports_running_command = true;

    state.running_command = Some(String::new());
    assert!(!state.has_valid_running_command());

    state.running_command = Some("cargo\ntest".into());
    assert!(!state.has_valid_running_command());

    state.running_command = Some("x".repeat(MAX_RUNNING_COMMAND_BYTES + 1));
    assert!(!state.has_valid_running_command());
  }

  #[test]
  fn shell_state_rejects_a_running_command_marked_as_redacted() {
    let mut state = shell_state();
    state.prompt_phase = PromptPhase::Running;
    state.current_command_line = None;
    state.shell.capabilities.reports_running_command = true;
    state.running_command = Some("cargo test".into());
    state.running_command_redacted = true;

    assert!(!state.has_valid_running_command());
  }

  #[test]
  fn shell_state_visibility_filters_editing_and_running_text_independently() {
    let mut editing = shell_state();
    let hidden_editing = editing.clone().filtered_for_visibility(false, true);
    assert!(hidden_editing.command_line_redacted);
    assert_eq!(hidden_editing.current_command_line, None);
    assert!(!hidden_editing.running_command_redacted);

    editing.prompt_phase = PromptPhase::Running;
    editing.current_command_line = None;
    editing.shell.capabilities.reports_running_command = true;
    editing.running_command = Some("cargo test".into());
    let hidden_running = editing.clone().filtered_for_visibility(true, false);
    assert!(hidden_running.running_command_redacted);
    assert_eq!(hidden_running.running_command, None);
    assert!(!hidden_running.command_line_redacted);

    let visible_running = editing.filtered_for_visibility(false, true);
    assert!(!visible_running.running_command_redacted);
    assert_eq!(
      visible_running.running_command.as_deref(),
      Some("cargo test")
    );
  }

  #[test]
  fn process_metadata_round_trips_without_exposing_command_text() {
    let mut state = shell_state();
    state.process = Some(ShellProcessState {
      pid: 10,
      name: Some("zsh".into()),
      foreground: ForegroundProcess::Child {
        pid: 20,
        name: Some("cargo".into()),
      },
    });
    let visible = state.filtered_for_visibility(false, false);
    assert!(visible.has_valid_metadata());
    assert!(visible.command_line_redacted);
    assert_eq!(visible.current_command_line, None);
    assert!(visible.process.is_some());
    let json = serde_json::to_value(&visible).unwrap();
    assert_eq!(json["process"]["foreground"]["state"], "child");
    assert_eq!(json["cwd_source"], "shell_integration");
    assert_eq!(serde_json::from_value::<ShellState>(json).unwrap(), visible);
  }

  #[test]
  fn older_shell_snapshots_need_no_process_metadata_or_cwd_source() {
    let mut json = serde_json::to_value(shell_state()).unwrap();
    json.as_object_mut().unwrap().remove("cwd_source");
    json.as_object_mut().unwrap().remove("process");
    let decoded: ShellState = serde_json::from_value(json).unwrap();
    assert_eq!(decoded.cwd_source, None);
    assert_eq!(decoded.process, None);
    assert!(decoded.has_valid_metadata());
    let empty = serde_json::to_value(ShellState::default()).unwrap();
    assert!(empty.get("cwd_source").is_none());
    assert!(empty.get("process").is_none());
  }

  #[test]
  fn process_metadata_rejects_invalid_ids_names_and_orphan_cwd_source() {
    let mut state = ShellState {
      process: Some(ShellProcessState {
        pid: 10,
        name: Some("sh".into()),
        foreground: ForegroundProcess::Shell,
      }),
      ..ShellState::default()
    };
    assert!(state.has_valid_metadata());
    for foreground in [
      ForegroundProcess::Child { pid: 0, name: None },
      ForegroundProcess::Child {
        pid: 10,
        name: None,
      },
      ForegroundProcess::Child {
        pid: 20,
        name: Some("bad\nname".into()),
      },
      ForegroundProcess::Child {
        pid: 20,
        name: Some("x".repeat(MAX_RUNNING_COMMAND_BYTES + 1)),
      },
    ] {
      state.process.as_mut().unwrap().foreground = foreground;
      assert!(!state.has_valid_metadata());
    }
    state.process.as_mut().unwrap().foreground = ForegroundProcess::Unknown;
    state.process.as_mut().unwrap().pid = 0;
    assert!(!state.has_valid_metadata());
    state.process = None;
    state.cwd_source = Some(CwdSource::Process);
    assert!(!state.has_valid_metadata());
  }

  #[test]
  fn default_shell_state_is_an_explicit_unknown_snapshot() {
    assert_eq!(
      ShellState::default(),
      ShellState {
        revision: 0,
        observed_sequence: 0,
        shell: ShellDescriptor::default(),
        cwd: None,
        cwd_display: None,
        cwd_source: None,
        process: None,
        prompt_phase: PromptPhase::Unknown,
        command_line_redacted: false,
        current_command_line: None,
        running_command_redacted: false,
        running_command: None,
        tui_hint: TuiHint::Unknown,
        program_status: None,
      }
    );
  }

  #[tokio::test]
  async fn clean_eof_returns_none() {
    let (client, mut server) = tokio::io::duplex(16);
    drop(client);

    let message: Option<ClientMessage> = read_frame(&mut server).await.unwrap();
    assert!(message.is_none());
  }

  #[tokio::test]
  async fn truncated_header_is_an_error() {
    let (mut client, mut server) = tokio::io::duplex(16);
    client.write_all(&[0, 0]).await.unwrap();
    drop(client);

    let result = read_frame::<_, ClientMessage>(&mut server).await;
    assert!(matches!(
      result,
      Err(CodecError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof
    ));
  }
}
