use crate::{ClientMessage, ServerMessage};

// Define the discriminator, its wire name, and the exhaustive message match together.
macro_rules! frame_types {
  (
    $message:ident, $frame_type:ident {
      $($kind:ident $({ $($fields:tt)* })? => $name:literal),+ $(,)?
    }
  ) => {
    #[doc = concat!("Frame types for [`", stringify!($message), "`].")]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[repr(usize)]
    pub enum $frame_type {
      $($kind),+
    }

    impl $frame_type {
      /// Every frame type in discriminant order.
      pub const ALL: &'static [Self] = &[$(Self::$kind),+];
      /// Number of frame types.
      pub const COUNT: usize = Self::ALL.len();

      /// The wire name of this frame type.
      #[must_use]
      pub const fn name(self) -> &'static str {
        match self {
          $(Self::$kind => $name),+
        }
      }
    }

    impl $message {
      /// Identifies this frame without serializing or inspecting its contents.
      #[must_use]
      pub const fn frame_type(&self) -> $frame_type {
        match self {
          $(Self::$kind $({ $($fields)* })? => $frame_type::$kind),+
        }
      }
    }
  };
}

frame_types! {
  ClientMessage, ClientFrameType {
    Handshake { .. } => "handshake",
    CreateSession { .. } => "create_session",
    ListSessions => "list_sessions",
    ArchiveSession { .. } => "archive_session",
    ListSessionClients => "list_session_clients",
    RenameSession { .. } => "rename_session",
    GetView { .. } => "get_view",
    SplitTerminal { .. } => "split_terminal",
    UpdateView { .. } => "update_view",
    SetViewZoom { .. } => "set_view_zoom",
    ResizePane { .. } => "resize_pane",
    ResizeDivider { .. } => "resize_divider",
    SwapPane { .. } => "swap_pane",
    BreakPane { .. } => "break_pane",
    EditPane { .. } => "edit_pane",
    PromoteTerminal { .. } => "promote_terminal",
    MergeSessions { .. } => "merge_sessions",
    KillTerminal { .. } => "kill_terminal",
    GetShellState { .. } => "get_shell_state",
    AttachSession { .. } => "attach_session",
    ResumeAttachment { .. } => "resume_attachment",
    KillSession { .. } => "kill_session",
    Input { .. } => "input",
    InputForLease { .. } => "input_for_lease",
    Resize { .. } => "resize",
    AcquireLease { .. } => "acquire_lease",
    RequestInput { .. } => "request_input",
    RespondInput { .. } => "respond_input",
    ReleaseLease { .. } => "release_lease",
    Heartbeat { .. } => "heartbeat",
    PresentationApplied { .. } => "presentation_applied",
    HistoryRequest { .. } => "history_request",
    HistoryDeltaRequest { .. } => "history_delta_request",
    HistoryZstdRequest { .. } => "history_zstd_request",
    HistoryReceived { .. } => "history_received",
    RequestCheckpoint { .. } => "request_checkpoint",
    Detach => "detach",
    SetDeliveryMode { .. } => "set_delivery_mode",
    SubscribeEvents { .. } => "subscribe_events",
    CapturePane { .. } => "capture_pane",
    SendPane { .. } => "send_pane",
  }
}

frame_types! {
  ServerMessage, ServerFrameType {
    PaneMoveResult { .. } => "pane_move_result",
    PaneResizeResult { .. } => "pane_resize_result",
    HandshakeAccepted { .. } => "handshake_accepted",
    ViewSnapshot { .. } => "view_snapshot",
    SessionCreated { .. } => "session_created",
    SessionRenamed { .. } => "session_renamed",
    ArchiveReady { .. } => "archive_ready",
    ArchiveUnavailable => "archive_unavailable",
    ArchiveChunk { .. } => "archive_chunk",
    SessionList { .. } => "session_list",
    SessionClients { .. } => "session_clients",
    ShellStateResponse { .. } => "shell_state_response",
    Attached { .. } => "attached",
    Detached => "detached",
    LeaseStatus { .. } => "lease_status",
    HeartbeatAck { .. } => "heartbeat_ack",
    ShellStateChanged { .. } => "shell_state_changed",
    PtyGeometryChanged { .. } => "pty_geometry_changed",
    Checkpoint { .. } => "checkpoint",
    HistoryPage { .. } => "history_page",
    HistorySnapshotExpired { .. } => "history_snapshot_expired",
    HistoryDeltaUnavailable { .. } => "history_delta_unavailable",
    Output { .. } => "output",
    SessionEnded { .. } => "session_ended",
    Success => "success",
    Error { .. } => "error",
    ScreenDelta { .. } => "screen_delta",
    PaneEdited { .. } => "pane_edited",
    Event { .. } => "event",
    PaneCaptured { .. } => "pane_captured",
    PaneSent { .. } => "pane_sent",
  }
}
