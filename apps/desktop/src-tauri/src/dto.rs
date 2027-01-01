use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ctmux_client::{AttachExit, AttachExitReason, AttachedSession, AttachmentControl};
use ctmux_proto::{
  ErrorCode, ForegroundProcess, LeaseKind, LeaseStatus, PromptPhase, SessionInfo, SessionStatus,
  ShellState, ShellType, TerminalCheckpoint, TerminalHistoryManifest, TerminalHistoryRow,
  TerminalHistorySnapshot, TerminalSize, TuiHint,
};
use serde::{Deserialize, Serialize};

use crate::error::{CommandErrorDto, CommandResult, protocol_error_code};

/// JavaScript Date's range is narrower than Number's exact integer range.
pub(crate) const MAX_OBSERVATION_TIMESTAMP_MS: u64 = 8_640_000_000_000_000;

pub(crate) fn valid_observation_timestamp(value: u64) -> bool {
  (1..=MAX_OBSERVATION_TIMESTAMP_MS).contains(&value)
}

pub(crate) fn observation_timestamp_ms() -> Option<u64> {
  let milliseconds = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .ok()?
    .as_millis();
  u64::try_from(milliseconds)
    .ok()
    .filter(|value| valid_observation_timestamp(*value))
}

pub use ctl_client::hosts::ConnectionTargetDto;
#[cfg(test)]
pub use ctl_client::hosts::{SshGatewayModeDto, SshGatewayRouteStepDto};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TargetRequestDto {
  pub target: ConnectionTargetDto,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SshConnectionStatusDto {
  pub connected: bool,
  pub manually_disconnected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshConfigHostDto {
  pub destination: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshConfigHostCatalogDto {
  pub hosts: Vec<SshConfigHostDto>,
  pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshIdentityFileDto {
  pub path: String,
  pub display_path: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct SshIdentityFileCatalogDto {
  pub identity_files: Vec<SshIdentityFileDto>,
  pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SaveSshConfigHostRequestDto {
  pub alias: String,
  pub hostname: String,
  pub user: Option<String>,
  pub port: Option<u16>,
  pub identity_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveSshConfigHostResponseDto {
  pub destination: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteAgentInstallResultDto {
  pub app_version: String,
  pub bundle_id: String,
  pub git_revision: String,
  pub target_triple: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAgentInstallPhase {
  DetectingPlatform,
  PreparingBundle,
  DownloadingBundle,
  BuildingBundle,
  CheckingBundle,
  VerifyingBundle,
  Connecting,
  CheckingRemoteInstallation,
  CheckingLocalCache,
  UsingLocalCache,
  RemoteDownloadUpdater,
  UsingRemoteUpdater,
  RemoteInstallRuntime,
  UploadCachedUpdater,
  UploadCachedRuntime,
  UploadFallback,
  Transferring,
  Extracting,
  Checking,
  Activating,
  Complete,
  Reused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteAgentInstallProgressDto {
  pub phase: RemoteAgentInstallPhase,
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  pub ssh_upload_fallback: bool,
  pub file_name: Option<String>,
  pub transferred_bytes: u64,
  pub total_bytes: u64,
  pub bytes_per_second: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSizeDto {
  pub columns: u16,
  pub rows: u16,
  pub pixel_width: Option<u16>,
  pub pixel_height: Option<u16>,
}

impl TerminalSizeDto {
  pub fn into_proto(self) -> CommandResult<TerminalSize> {
    if self.columns == 0 || self.rows == 0 {
      return Err(CommandErrorDto::new(
        "invalid_terminal_size",
        "terminal columns and rows must be greater than zero",
      ));
    }
    Ok(TerminalSize {
      columns: self.columns,
      rows: self.rows,
      pixel_width: self.pixel_width.unwrap_or(0),
      pixel_height: self.pixel_height.unwrap_or(0),
    })
  }
}

impl From<TerminalSize> for TerminalSizeDto {
  fn from(value: TerminalSize) -> Self {
    Self {
      columns: value.columns,
      rows: value.rows,
      pixel_width: (value.pixel_width != 0).then_some(value.pixel_width),
      pixel_height: (value.pixel_height != 0).then_some(value.pixel_height),
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatusDto {
  Running,
  Exited,
}

impl From<SessionStatus> for SessionStatusDto {
  fn from(value: SessionStatus) -> Self {
    match value {
      SessionStatus::Running => Self::Running,
      SessionStatus::Exited => Self::Exited,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionDto {
  pub view_id: String,
  pub terminal_id: String,
  pub target: ConnectionTargetDto,
  pub session_id: String,
  pub name: String,
  pub status: SessionStatusDto,
  pub next_sequence: String,
  pub terminal_size: TerminalSizeDto,
  pub last_seen_at_ms: Option<u64>,
}

impl SessionDto {
  #[must_use]
  pub fn new(value: SessionInfo, target: ConnectionTargetDto) -> Self {
    Self::observed_at(value, target, observation_timestamp_ms())
  }

  pub fn observed_at(
    value: SessionInfo,
    target: ConnectionTargetDto,
    last_seen_at_ms: Option<u64>,
  ) -> Self {
    Self {
      target,
      session_id: value.session_id,
      view_id: value.view_id,
      terminal_id: value.terminal_id,
      name: value.name,
      status: value.status.into(),
      next_sequence: value.next_sequence.to_string(),
      terminal_size: value.terminal_size.into(),
      last_seen_at_ms: last_seen_at_ms.filter(|value| valid_observation_timestamp(*value)),
    }
  }
}

/// Session list data enriched with non-attaching shell snapshots.
///
/// Each snapshot is keyed by the durable session ID rather than its mutable
/// display name. A missing entry is expected when a session exits between the
/// list request and its best-effort shell-state inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionListDto {
  pub sessions: Vec<SessionDto>,
  pub shell_states: BTreeMap<String, ShellStateDto>,
}

/// Result of a destructive local `ctmuxd` restart.
///
/// The count includes sessions for which the daemon accepted a termination
/// request before the replacement daemon passed its health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartLocalDaemonResponseDto {
  pub terminated_sessions: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseKindDto {
  Input,
  Layout,
}

impl From<LeaseKindDto> for LeaseKind {
  fn from(value: LeaseKindDto) -> Self {
    match value {
      LeaseKindDto::Input => Self::Input,
      LeaseKindDto::Layout => Self::Layout,
    }
  }
}

impl From<LeaseKind> for LeaseKindDto {
  fn from(value: LeaseKind) -> Self {
    match value {
      LeaseKind::Input => Self::Input,
      LeaseKind::Layout => Self::Layout,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeaseStatusDto {
  pub held: bool,
  pub owned_by_client: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub input_control: Option<Box<ctmux_proto::InputControl>>,
}

impl From<LeaseStatus> for LeaseStatusDto {
  fn from(value: LeaseStatus) -> Self {
    Self {
      held: value.held,
      owned_by_client: value.owned_by_client,
      input_control: value.input_control,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellTypeDto {
  Bash,
  Fish,
  Pwsh,
  Zsh,
  Cmd,
  Sh,
  Unknown,
}

impl From<ShellType> for ShellTypeDto {
  fn from(value: ShellType) -> Self {
    match value {
      ShellType::Bash => Self::Bash,
      ShellType::Fish => Self::Fish,
      ShellType::Pwsh => Self::Pwsh,
      ShellType::Zsh => Self::Zsh,
      ShellType::Cmd => Self::Cmd,
      ShellType::Sh => Self::Sh,
      ShellType::Unknown => Self::Unknown,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPhaseDto {
  Unknown,
  AtPrompt,
  Editing,
  Running,
}

impl From<PromptPhase> for PromptPhaseDto {
  fn from(value: PromptPhase) -> Self {
    match value {
      PromptPhase::Unknown => Self::Unknown,
      PromptPhase::AtPrompt => Self::AtPrompt,
      PromptPhase::Editing => Self::Editing,
      PromptPhase::Running => Self::Running,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TuiHintDto {
  Unknown,
  Inline,
  AlternateScreen,
}

impl From<TuiHint> for TuiHintDto {
  fn from(value: TuiHint) -> Self {
    match value {
      TuiHint::Unknown => Self::Unknown,
      TuiHint::Inline => Self::Inline,
      TuiHint::AlternateScreen => Self::AlternateScreen,
    }
  }
}

/// Privacy-preserving shell state for GUI status and title presentation.
///
/// Editable command-line data is deliberately absent from this DTO. The
/// running-command summary is separately requested by the GUI and remains
/// subject to ctmuxd's input-lease visibility policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShellStateDto {
  pub revision: String,
  pub observed_sequence: String,
  pub shell_type: ShellTypeDto,
  pub cwd: Option<String>,
  pub cwd_display: Option<String>,
  pub prompt_phase: PromptPhaseDto,
  pub running_command: Option<String>,
  /// An OS-observed child name is independent of shell hooks and command visibility.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub foreground_process_name: Option<String>,
  /// Omitted when the negotiated daemon does not track program status.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub program_status: Option<std::sync::Arc<ctmux_proto::ProgramStatus>>,
  pub tui_hint: TuiHintDto,
}

impl From<ShellState> for ShellStateDto {
  fn from(value: ShellState) -> Self {
    Self {
      revision: value.revision.to_string(),
      observed_sequence: value.observed_sequence.to_string(),
      shell_type: value.shell.shell_type.into(),
      cwd: value.cwd,
      cwd_display: value.cwd_display,
      prompt_phase: value.prompt_phase.into(),
      running_command: value.running_command,
      foreground_process_name: value.process.and_then(|process| match process.foreground {
        ForegroundProcess::Child { name, .. } => name,
        ForegroundProcess::Shell | ForegroundProcess::Unknown => None,
      }),
      program_status: value.program_status,
      tui_hint: value.tui_hint.into(),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateSessionRequestDto {
  pub target: ConnectionTargetDto,
  pub shell: Option<ctl_core::windows_shell::WindowsShell>,
  pub working_directory: Option<String>,
  pub terminal_size: TerminalSizeDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct KillSessionRequestDto {
  pub target: ConnectionTargetDto,
  pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RenameSessionRequestDto {
  pub target: ConnectionTargetDto,
  pub session_id: String,
  pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpenAttachmentRequestDto {
  pub history_rows: Option<u64>,
  #[serde(default)]
  pub cache_host_key: Option<String>,
  pub cache_preview: Option<CachePreviewCursorDto>,
  pub target: ConnectionTargetDto,
  pub session: String,
  pub terminal_size: TerminalSizeDto,
  #[serde(default)]
  pub resume_attachment_id: Option<String>,
  pub resume_from: Option<String>,
  pub request_input_lease: bool,
  pub request_layout_lease: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CachePreviewCursorDto {
  pub terminal_id: String,
  pub sequence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenAttachmentResponseDto {
  pub attachment_id: String,
  pub history_windows: bool,
  pub session: SessionDto,
  pub replay_from: String,
  pub history_gap: bool,
  pub terminal_size_mismatch: bool,
  pub input_lease: LeaseStatusDto,
  pub layout_lease: LeaseStatusDto,
  pub shell_state: ShellStateDto,
}

impl OpenAttachmentResponseDto {
  pub fn new(
    attachment_id: String,
    attached: &AttachedSession,
    target: ConnectionTargetDto,
  ) -> Self {
    Self {
      attachment_id,
      history_windows: ctmux_proto::supports_history_window(
        attached.handshake_info.protocol_version,
      ),
      session: SessionDto::new(attached.session.clone(), target),
      replay_from: attached.replay_from.to_string(),
      history_gap: attached.history_gap,
      terminal_size_mismatch: attached.terminal_size_mismatch,
      input_lease: attached.input_lease.clone().into(),
      layout_lease: attached.layout_lease.clone().into(),
      shell_state: attached.shell_state.clone().into(),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AttachmentRequestDto {
  pub attachment_id: String,
}

#[derive(Debug, Deserialize)]
pub struct CheckpointRequestDto {
  pub attachment_id: String,
  pub history_rows: Option<u64>,
  pub find_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HistoryFindPrefix {
  pub id: u32,
  pub rows: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SetAttachmentDeliveryModeRequestDto {
  pub attachment_id: String,
  pub mode: ctmux_proto::DeliveryMode,
  pub activity_region: Option<ActivityRegion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityRegion {
  Header,
  Cursor,
  Footer,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SendInputRequestDto {
  pub attachment_id: String,
  pub data_base64: String,
  #[serde(default)]
  pub input_revision: u64,
  #[serde(default)]
  pub terminal_reply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RespondAttachmentInputRequestDto {
  pub attachment_id: String,
  pub request_id: u64,
  pub decision: ctmux_proto::InputDecision,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResizeAttachmentRequestDto {
  pub attachment_id: String,
  pub terminal_size: TerminalSizeDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResizeAttachmentDividerRequestDto {
  pub attachment_id: String,
  pub request_id: String,
  pub view_id: String,
  pub expected_revision: String,
  pub split_path: Vec<u16>,
  pub boundary: u16,
  pub position: u16,
}

impl ResizeAttachmentDividerRequestDto {
  pub fn divider(&self) -> CommandResult<ctmux_proto::DividerResize> {
    Ok(ctmux_proto::DividerResize {
      view_id: self.view_id.clone(),
      expected_revision: self
        .expected_revision
        .parse()
        .map_err(CommandErrorDto::backend)?,
      split_path: self.split_path.clone(),
      boundary: self.boundary,
      position: self.position,
    })
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResizeAttachmentPaneRequestDto {
  pub attachment_id: String,
  pub request_id: String,
  pub terminal_id: String,
  pub direction: ctmux_proto::ResizeDirection,
  pub amount: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SetAttachmentViewZoomRequestDto {
  pub attachment_id: String,
  pub terminal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AttachmentLeaseRequestDto {
  pub attachment_id: String,
  pub lease: LeaseKindDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AcknowledgeAttachmentEventRequestDto {
  pub attachment_id: String,
  pub event_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerminalCheckpointDto {
  pub format: String,
  pub format_version: u16,
  pub sequence: String,
  pub terminal_size: TerminalSizeDto,
  pub payload_base64: String,
  pub input_prefix_base64: String,
}

impl From<TerminalCheckpoint> for TerminalCheckpointDto {
  fn from(value: TerminalCheckpoint) -> Self {
    Self {
      format: value.format,
      format_version: value.format_version,
      sequence: value.sequence.to_string(),
      terminal_size: value.terminal_size.into(),
      payload_base64: BASE64_STANDARD.encode(value.payload),
      input_prefix_base64: BASE64_STANDARD.encode(value.input_prefix),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerminalHistorySnapshotDto {
  pub format: String,
  pub format_version: u16,
  pub sequence: String,
  pub generation: String,
  pub revision: String,
  pub retained_bytes: String,
  pub truncated: bool,
  pub lines: Vec<String>,
}

impl From<TerminalHistorySnapshot> for TerminalHistorySnapshotDto {
  fn from(value: TerminalHistorySnapshot) -> Self {
    Self {
      format: value.format,
      format_version: value.format_version,
      sequence: value.sequence.to_string(),
      generation: value.generation.to_string(),
      revision: value.revision.to_string(),
      retained_bytes: value.retained_bytes.to_string(),
      truncated: value.truncated,
      lines: value.lines,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerminalHistoryManifestDto {
  pub snapshot_id: String,
  pub sequence: String,
  pub generation: String,
  pub revision: String,
  pub total_rows: String,
  pub deferred_rows: String,
  pub total_bytes: String,
  pub total_lines: String,
  pub first_line: String,
  pub truncated: bool,
  pub content_hash: String,
  pub scrollback_limit: String,
}

impl From<TerminalHistoryManifest> for TerminalHistoryManifestDto {
  fn from(value: TerminalHistoryManifest) -> Self {
    Self {
      snapshot_id: value.snapshot_id,
      sequence: value.sequence.to_string(),
      generation: value.generation.to_string(),
      revision: value.revision.to_string(),
      total_rows: value.total_rows.to_string(),
      deferred_rows: value.deferred_rows.to_string(),
      total_bytes: value.total_bytes.to_string(),
      total_lines: value.total_lines.to_string(),
      first_line: value.first_line.to_string(),
      truncated: value.truncated,
      content_hash: value.content_hash,
      scrollback_limit: value.scrollback_limit.to_string(),
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationAcknowledgement {
  Checkpoint {
    sequence: u64,
  },
  Output {
    sequence_end: u64,
  },
  /// Rust already advanced the controller for these hidden writes.
  RendererCatchUp,
  Geometry {
    observed_sequence: u64,
  },
}

impl PresentationAcknowledgement {
  pub async fn apply(
    self,
    control: &AttachmentControl,
  ) -> Result<(), ctmux_client::AttachmentAcknowledgementError> {
    match self {
      Self::Checkpoint { sequence } => control.acknowledge_checkpoint(sequence).await,
      Self::Output { sequence_end } => control.acknowledge_output(sequence_end).await,
      Self::RendererCatchUp => Ok(()),
      Self::Geometry { observed_sequence } => control.acknowledge_geometry(observed_sequence).await,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentExitReasonDto {
  Detached,
  ConnectionClosed,
  SessionEnded,
}

/// Both raw output and a screen delta cover a range of original PTY bytes.
/// A delta's encoded data can be shorter than that range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputDto {
  attachment_id: String,
  event_id: String,
  sequence_start: String,
  sequence_end: String,
  data_base64: String,
}

impl OutputDto {
  pub fn new(
    attachment_id: &str,
    event_id: String,
    sequence_start: u64,
    sequence_end: u64,
    data: &[u8],
  ) -> Self {
    Self {
      attachment_id: attachment_id.into(),
      event_id,
      sequence_start: sequence_start.to_string(),
      sequence_end: sequence_end.to_string(),
      data_base64: BASE64_STANDARD.encode(data),
    }
  }
}

/// References are local to the preceding sample in the same replay batch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ActivityLine {
  Text(String),
  Previous(usize),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
pub enum AttachmentEventDto {
  AttachmentStatistics {
    attachment_id: String,
    uploaded_bytes: String,
    downloaded_bytes: String,
    round_trip_ms: Option<f64>,
    event_lag_ms: Option<f64>,
    pending_events: u64,
    history_session_id: Option<String>,
    history_retained_bytes: Option<String>,
  },
  PaneResizeResult {
    attachment_id: String,
    request_id: String,
    view: Option<crate::commands::views::ViewDto>,
    error: Option<crate::error::CommandErrorDto>,
  },
  ViewChanged {
    attachment_id: String,
    view: crate::commands::views::ViewDto,
  },
  SessionObserved {
    attachment_id: String,
    last_seen_at_ms: u64,
  },
  Replace {
    attachment_id: String,
    event_id: String,
    checkpoint: TerminalCheckpointDto,
    history: TerminalHistorySnapshotDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    history_manifest: Option<Box<TerminalHistoryManifestDto>>,
    history_gap: bool,
  },
  HistoryReady {
    attachment_id: String,
    snapshot_id: String,
    rows: std::sync::Arc<[TerminalHistoryRow]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    find_prefix: Option<HistoryFindPrefix>,
  },
  Advance {
    kind: ctmux_client::AdvanceKind,
    #[serde(flatten)]
    output: OutputDto,
  },
  RendererCatchUp(OutputDto),
  HiddenActivity {
    attachment_id: String,
    sequence_end: String,
    region: Option<ActivityRegion>,
    lines: Vec<ActivityLine>,
  },
  PtyGeometryChanged {
    attachment_id: String,
    event_id: String,
    terminal_size: TerminalSizeDto,
    observed_sequence: String,
  },
  LeaseStatus {
    attachment_id: String,
    lease: LeaseKindDto,
    status: LeaseStatusDto,
    notification: bool,
  },
  ShellStateChanged {
    attachment_id: String,
    shell_state: ShellStateDto,
  },
  ServerError {
    attachment_id: String,
    code: String,
    message: String,
  },
  SessionEnded {
    attachment_id: String,
    session_id: String,
    exit_code: Option<u32>,
  },
  AttachmentExited {
    attachment_id: String,
    reason: AttachmentExitReasonDto,
    exit_code: Option<u32>,
    next_sequence: Option<String>,
    received_sequence: String,
  },
  AttachmentError {
    attachment_id: String,
    code: String,
    message: String,
  },
}

impl AttachmentEventDto {
  pub fn pane_resize_result(
    attachment_id: &str,
    request_id: String,
    outcome: ctmux_proto::PaneResizeOutcome,
  ) -> Self {
    let (view, error) = match outcome {
      ctmux_proto::PaneResizeOutcome::Applied { view } => (Some((*view).into()), None),
      ctmux_proto::PaneResizeOutcome::Rejected { code, message } => (
        None,
        Some(CommandErrorDto::new(protocol_error_code(&code), message)),
      ),
    };
    Self::PaneResizeResult {
      attachment_id: attachment_id.into(),
      request_id,
      view,
      error,
    }
  }

  pub fn replace(
    attachment_id: &str,
    event_id: String,
    checkpoint: TerminalCheckpoint,
    history: TerminalHistorySnapshot,
    history_manifest: Option<TerminalHistoryManifest>,
    history_gap: bool,
  ) -> Self {
    Self::Replace {
      attachment_id: attachment_id.into(),
      event_id,
      checkpoint: checkpoint.into(),
      history: history.into(),
      history_manifest: history_manifest.map(|manifest| Box::new(manifest.into())),
      history_gap,
    }
  }

  pub fn pty_geometry_changed(
    attachment_id: &str,
    event_id: String,
    terminal_size: TerminalSize,
    observed_sequence: u64,
  ) -> Self {
    Self::PtyGeometryChanged {
      attachment_id: attachment_id.into(),
      event_id,
      terminal_size: terminal_size.into(),
      observed_sequence: observed_sequence.to_string(),
    }
  }

  pub fn lease_status(
    attachment_id: &str,
    lease: LeaseKind,
    status: LeaseStatus,
    notification: bool,
  ) -> Self {
    Self::LeaseStatus {
      attachment_id: attachment_id.into(),
      lease: lease.into(),
      status: status.into(),
      notification,
    }
  }

  pub fn shell_state_changed(attachment_id: &str, state: ShellState) -> Self {
    Self::ShellStateChanged {
      attachment_id: attachment_id.into(),
      shell_state: state.into(),
    }
  }

  pub fn server_error(attachment_id: &str, code: &ErrorCode, message: String) -> Self {
    Self::ServerError {
      attachment_id: attachment_id.into(),
      code: protocol_error_code(code).into(),
      message,
    }
  }

  pub fn session_ended(attachment_id: &str, session_id: String, exit_code: Option<u32>) -> Self {
    Self::SessionEnded {
      attachment_id: attachment_id.into(),
      session_id,
      exit_code,
    }
  }

  pub fn attachment_exited(
    attachment_id: &str,
    exit: &AttachExit,
    require_checkpoint: bool,
  ) -> Self {
    let (reason, exit_code) = match exit.reason {
      AttachExitReason::Detached => (AttachmentExitReasonDto::Detached, None),
      AttachExitReason::ConnectionClosed => (AttachmentExitReasonDto::ConnectionClosed, None),
      AttachExitReason::SessionEnded { exit_code } => {
        (AttachmentExitReasonDto::SessionEnded, exit_code)
      }
    };
    Self::AttachmentExited {
      attachment_id: attachment_id.into(),
      reason,
      exit_code,
      next_sequence: (!require_checkpoint)
        .then_some(exit.next_sequence)
        .flatten()
        .map(|sequence| sequence.to_string()),
      received_sequence: exit.received_sequence.to_string(),
    }
  }

  pub fn attachment_error(
    attachment_id: &str,
    code: impl Into<String>,
    message: impl Into<String>,
  ) -> Self {
    Self::AttachmentError {
      attachment_id: attachment_id.into(),
      code: code.into(),
      message: message.into(),
    }
  }
}

pub fn decode_input(data_base64: &str) -> CommandResult<Vec<u8>> {
  const MAX_INPUT_BYTES: usize = 1024 * 1024;

  let data = BASE64_STANDARD.decode(data_base64).map_err(|error| {
    CommandErrorDto::new(
      "invalid_input_base64",
      format!("invalid input bytes: {error}"),
    )
  })?;
  if data.len() > MAX_INPUT_BYTES {
    return Err(CommandErrorDto::new(
      "input_too_large",
      format!("terminal input exceeds the {MAX_INPUT_BYTES}-byte command limit"),
    ));
  }
  Ok(data)
}

pub fn parse_sequence(value: Option<String>) -> CommandResult<Option<u64>> {
  value
    .map(|value| {
      value.parse::<u64>().map_err(|error| {
        CommandErrorDto::new(
          "invalid_sequence",
          format!("sequence must be an unsigned decimal integer: {error}"),
        )
      })
    })
    .transpose()
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{ShellCapabilities, ShellDescriptor};

  #[test]
  fn identity_checks_pin_the_environment_but_not_its_version_or_credentials() {
    let identity = ctl_proto::RemoteIdentity {
      protocols: ctl_proto::agent_protocols(),
      remote_id: uuid::Uuid::new_v4().to_string(),
      agent_version: "0.1.0".into(),
      build: None,
      ctmux_restart_supported: false,
      bundle: None,
    };
    let mut target = ConnectionTargetDto::ssh("host");
    let unverified = target.clone();
    if let ConnectionTargetDto::Ssh { remote_info, .. } = &mut target {
      *remote_info = Some(Box::new(identity.clone()));
    }
    let mut upgraded = identity.clone();
    upgraded.agent_version = "0.2.0".into();
    assert!(target.verify_remote_identity(&upgraded).is_ok());
    upgraded.remote_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
      target.verify_remote_identity(&upgraded).unwrap_err().code,
      "remote_identity_mismatch"
    );
    assert!(unverified.verify_remote_identity(&upgraded).is_ok());
  }

  #[test]
  fn session_u64_values_are_decimal_strings() {
    let dto = SessionDto::new(
      SessionInfo {
        view_id: "view-test".into(),
        terminal_id: "terminal-test".into(),
        session_id: "session".into(),
        name: "large".into(),
        status: SessionStatus::Running,
        created_at_ms: u64::MAX,
        next_sequence: u64::MAX,
        terminal_size: TerminalSize::default(),
      },
      ConnectionTargetDto::Local,
    );
    let json = serde_json::to_value(dto).unwrap();
    assert_eq!(json["target"]["kind"], "local");
    assert_eq!(json["next_sequence"], u64::MAX.to_string());
    assert!(
      json["last_seen_at_ms"]
        .as_u64()
        .is_some_and(valid_observation_timestamp)
    );
    assert_ne!(json["last_seen_at_ms"], u64::MAX);
  }

  #[test]
  fn session_observation_events_have_a_scoped_snake_case_contract() {
    let value = serde_json::to_value(AttachmentEventDto::SessionObserved {
      attachment_id: "attachment".into(),
      last_seen_at_ms: 1_759_300_000_000,
    })
    .unwrap();
    assert_eq!(
      value,
      serde_json::json!({
        "event_type": "session_observed", "attachment_id": "attachment", "last_seen_at_ms": 1_759_300_000_000_u64,
      })
    );
  }

  #[test]
  fn ssh_target_uses_a_tagged_snake_case_shape() {
    let target: ConnectionTargetDto = serde_json::from_value(serde_json::json!({
      "kind": "ssh",
      "destination": "ctmux-docker"
    }))
    .unwrap();

    assert_eq!(target, ConnectionTargetDto::ssh("ctmux-docker"));
    assert_eq!(
      serde_json::to_value(target).unwrap(),
      serde_json::json!({ "kind": "ssh", "destination": "ctmux-docker" })
    );
  }

  #[test]
  fn ssh_config_alias_survives_runtime_target_serialization() {
    let value = serde_json::json!({
      "kind": "ssh",
      "destination": "office",
      "ssh_config_alias": "office",
      "user": "alice"
    });
    let target: ConnectionTargetDto = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&target).unwrap(), value);
  }

  #[test]
  fn explicit_ssh_master_policy_survives_runtime_target_serialization() {
    for policy in [false, true] {
      let value = serde_json::json!({
        "kind": "ssh",
        "destination": "office",
        "use_ssh_config_master": policy,
      });
      let target: ConnectionTargetDto = serde_json::from_value(value.clone()).unwrap();
      assert_eq!(serde_json::to_value(&target).unwrap(), value);
    }
  }

  #[test]
  fn app_local_ssh_target_serializes_only_structured_settings() {
    let target: ConnectionTargetDto = serde_json::from_value(serde_json::json!({
      "kind": "ssh",
      "destination": "ctmux-remote-test",
      "hostname": "127.0.0.1",
      "user": "ctmux",
      "port": 2222,
      "identity_file": "~/.ssh/local.id_rsa"
    }))
    .unwrap();

    assert_eq!(
      serde_json::to_value(target).unwrap(),
      serde_json::json!({
        "kind": "ssh",
        "destination": "ctmux-remote-test",
        "hostname": "127.0.0.1",
        "user": "ctmux",
        "port": 2222,
        "identity_file": "~/.ssh/local.id_rsa"
      })
    );
  }

  #[test]
  fn ssh_config_catalog_uses_destination_strings_and_warnings() {
    let json = serde_json::to_value(SshConfigHostCatalogDto {
      hosts: vec![SshConfigHostDto {
        destination: "ctmux-docker".into(),
      }],
      warnings: vec!["partial discovery".into()],
    })
    .unwrap();

    assert_eq!(json["hosts"][0]["destination"], "ctmux-docker");
    assert_eq!(json["warnings"][0], "partial discovery");
  }

  #[test]
  fn remote_agent_result_keeps_bundle_identity_fields_stable() {
    let json = serde_json::to_value(RemoteAgentInstallResultDto {
      app_version: "0.1.0".into(),
      bundle_id: "0.1.0-dev.0123456789ab".into(),
      git_revision: "0123456789abcdef0123456789abcdef01234567".into(),
      target_triple: "aarch64-apple-darwin".into(),
    })
    .unwrap();

    assert_eq!(json["app_version"], "0.1.0");
    assert_eq!(json["bundle_id"], "0.1.0-dev.0123456789ab");
    assert_eq!(json["git_revision"].as_str().unwrap().len(), 40);
    assert_eq!(json["target_triple"], "aarch64-apple-darwin");
  }

  #[test]
  fn remote_agent_progress_uses_frontend_phase_and_byte_fields() {
    let json = serde_json::to_value(RemoteAgentInstallProgressDto {
      ssh_upload_fallback: false,
      phase: RemoteAgentInstallPhase::Transferring,
      file_name: Some("bundle.tar.gz".into()),
      transferred_bytes: 1024,
      total_bytes: 4096,
      bytes_per_second: 512,
    })
    .unwrap();
    assert_eq!(
      json,
      serde_json::json!({
        "phase": "transferring", "file_name": "bundle.tar.gz",
        "transferred_bytes": 1024, "total_bytes": 4096, "bytes_per_second": 512,
      })
    );
  }

  #[test]
  fn session_list_keeps_shell_states_keyed_by_session_id() {
    let states = BTreeMap::from([(
      "session-1".to_owned(),
      ShellStateDto::from(ShellState::default()),
    )]);
    let json = serde_json::to_value(SessionListDto {
      sessions: Vec::new(),
      shell_states: states,
    })
    .unwrap();

    assert!(json["sessions"].as_array().is_some_and(Vec::is_empty));
    assert!(json["shell_states"]["session-1"].is_object());
  }

  #[test]
  fn kill_session_request_uses_stable_snake_case_session_id() {
    let request: KillSessionRequestDto = serde_json::from_value(serde_json::json!({
      "target": { "kind": "local" },
      "session_id": "stable-id"
    }))
    .unwrap();

    assert_eq!(request.session_id, "stable-id");
    assert!(
      serde_json::from_value::<KillSessionRequestDto>(serde_json::json!({
        "sessionId": "unstable-name"
      }))
      .is_err()
    );
  }

  #[test]
  fn rename_session_request_requires_a_snake_case_session_id_and_name() {
    let request: RenameSessionRequestDto = serde_json::from_value(serde_json::json!({
      "target": { "kind": "local" },
      "session_id": "stable-id",
      "name": "release-shell"
    }))
    .unwrap();
    assert_eq!(request.target, ConnectionTargetDto::Local);
    assert_eq!(request.session_id, "stable-id");
    assert_eq!(request.name, "release-shell");
    assert!(
      serde_json::from_value::<RenameSessionRequestDto>(serde_json::json!({
        "target": { "kind": "local" },
        "sessionId": "stable-id",
        "name": "release-shell"
      }))
      .is_err()
    );
  }

  #[test]
  fn daemon_restart_result_uses_a_stable_session_count_field() {
    let json = serde_json::to_value(RestartLocalDaemonResponseDto {
      terminated_sessions: 2,
    })
    .unwrap();

    assert_eq!(json["terminated_sessions"], 2);
  }

  #[test]
  fn delivery_mode_requests_accept_only_known_modes() {
    use ctmux_proto::DeliveryMode;
    let parse = |mode| {
      serde_json::from_value::<SetAttachmentDeliveryModeRequestDto>(serde_json::json!({
        "attachment_id": "attachment",
        "mode": mode,
      }))
    };
    for (name, expected) in [
      ("stream", DeliveryMode::Stream),
      ("state", DeliveryMode::State),
    ] {
      let request = parse(name).unwrap();
      assert_eq!(request.attachment_id, "attachment");
      assert_eq!(request.mode, expected);
    }
    assert!(parse("unknown").is_err());
  }

  #[test]
  fn output_preserves_sequence_precision_and_bytes() {
    let event = AttachmentEventDto::Advance {
      kind: ctmux_client::AdvanceKind::Raw,
      output: OutputDto::new(
        "attachment",
        "event".into(),
        u64::MAX - 2,
        u64::MAX,
        &[0, 0xff],
      ),
    };
    let json = serde_json::to_value(event).unwrap();
    assert_eq!(json["event_type"], "advance");
    assert_eq!(json["kind"], "raw");
    assert_eq!(json["sequence_end"], u64::MAX.to_string());
    assert_eq!(json["data_base64"], "AP8=");
  }

  #[test]
  fn history_ready_references_the_replacement_without_sending_its_screen_or_lines_again() {
    let event = AttachmentEventDto::HistoryReady {
      attachment_id: "viewer".into(),
      find_prefix: None,
      snapshot_id: "snapshot".into(),
      rows: vec![TerminalHistoryRow {
        text: "styled".into(),
        wrapped: true,
        styles: vec![],
      }]
      .into(),
    };
    assert_eq!(
      serde_json::to_value(event).unwrap(),
      serde_json::json!({
        "event_type":"history_ready", "attachment_id":"viewer", "snapshot_id":"snapshot",
        "rows":[{"text":"styled","wrapped":true}]
      })
    );
  }

  #[test]
  fn terminal_history_preserves_u64_precision_as_decimal_strings() {
    let dto = TerminalHistorySnapshotDto::from(TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
      sequence: u64::MAX,
      generation: u64::MAX - 1,
      revision: u64::MAX - 2,
      retained_bytes: u64::MAX - 3,
      truncated: true,
      lines: vec!["history".into()],
    });

    let json = serde_json::to_value(dto).unwrap();
    assert_eq!(json["sequence"], u64::MAX.to_string());
    assert_eq!(json["generation"], (u64::MAX - 1).to_string());
    assert_eq!(json["revision"], (u64::MAX - 2).to_string());
    assert_eq!(json["retained_bytes"], (u64::MAX - 3).to_string());
  }

  #[test]
  fn history_manifest_preserves_offsets_and_snapshot_identity() {
    let dto = TerminalHistoryManifestDto::from(TerminalHistoryManifest {
      deferred_rows: 0,
      snapshot_id: "snapshot-at-same-sequence-after-resize".into(),
      sequence: u64::MAX,
      generation: u64::MAX,
      revision: u64::MAX,
      total_rows: u64::MAX,
      total_bytes: u64::MAX,
      total_lines: u64::MAX,
      first_line: u64::MAX,
      scrollback_limit: u64::MAX,
      truncated: true,
      content_hash: "a".repeat(64),
      delta: None,
    });
    let json = serde_json::to_value(dto).unwrap();
    for field in [
      "sequence",
      "generation",
      "revision",
      "total_rows",
      "total_bytes",
      "total_lines",
      "first_line",
      "scrollback_limit",
    ] {
      assert_eq!(json[field], u64::MAX.to_string(), "{field}");
    }
    assert_eq!(
      json["snapshot_id"],
      "snapshot-at-same-sequence-after-resize"
    );
  }

  #[test]
  fn shell_state_dto_preserves_program_status_support_and_reports() {
    let old = serde_json::to_value(ShellStateDto::from(ShellState::default())).unwrap();
    assert!(old.get("program_status").is_none());
    for records in [
      serde_json::json!([]),
      serde_json::json!([
        {"app": "codex", "state": "working"},
        {"id": "startup/trust", "state": "blocked", "kind": "permission"}
      ]),
    ] {
      let status = serde_json::json!({"records": records, "completion_count": 1});
      let state = ShellState {
        program_status: Some(serde_json::from_value(status.clone()).unwrap()),
        ..ShellState::default()
      };
      let json = serde_json::to_value(ShellStateDto::from(state)).unwrap();
      assert_eq!(json["program_status"], status);
    }
  }

  #[test]
  fn shell_state_dto_never_serializes_the_editable_command_line() {
    let state = ShellState {
      current_command_line: Some(ctmux_proto::CommandLine {
        text: "secret".into(),
        cursor_scalar_offset: Some(6),
      }),
      ..ShellState::default()
    };
    let json = serde_json::to_string(&ShellStateDto::from(state)).unwrap();
    assert!(!json.contains("secret"));
    assert!(!json.contains("current_command_line"));
  }

  #[test]
  fn shell_state_dto_exposes_only_the_observed_foreground_child_name() {
    use ctmux_proto::ShellProcessState;

    for (foreground, expected) in [
      (
        ForegroundProcess::Child {
          pid: 42,
          name: Some("sleep".into()),
        },
        Some("sleep"),
      ),
      (
        ForegroundProcess::Child {
          pid: 42,
          name: None,
        },
        None,
      ),
      (ForegroundProcess::Shell, None),
      (ForegroundProcess::Unknown, None),
    ] {
      let state = ShellState {
        process: Some(ShellProcessState {
          pid: 21,
          name: Some("sh".into()),
          foreground,
        }),
        ..ShellState::default()
      };
      assert!(state.has_valid_metadata());
      let json = serde_json::to_value(ShellStateDto::from(state)).unwrap();
      assert_eq!(json["foreground_process_name"].as_str(), expected);
      assert_eq!(json["prompt_phase"], "unknown");
      assert!(json["running_command"].is_null());
      assert!(json.get("process").is_none());
    }
  }

  #[test]
  fn shell_state_dto_serializes_a_valid_running_summary() {
    let state = ShellState {
      shell: ShellDescriptor {
        shell_type: ShellType::Zsh,
        integration_version: Some(2),
        capabilities: ShellCapabilities {
          reports_prompt_phase: true,
          reports_running_command: true,
          ..ShellCapabilities::default()
        },
      },
      prompt_phase: PromptPhase::Running,
      running_command: Some("cargo test".into()),
      ..ShellState::default()
    };
    assert!(state.has_valid_metadata());

    let json = serde_json::to_string(&ShellStateDto::from(state)).unwrap();
    assert!(json.contains("running_command"));
    assert!(json.contains("cargo test"));
  }

  #[test]
  fn shell_state_dto_keeps_raw_and_display_working_directories_separate() {
    let state = ShellState {
      cwd: Some("/Users/me/project".into()),
      cwd_display: Some("~/project".into()),
      ..ShellState::default()
    };

    let json = serde_json::to_value(ShellStateDto::from(state)).unwrap();
    assert_eq!(json["cwd"], "/Users/me/project");
    assert_eq!(json["cwd_display"], "~/project");
  }

  #[test]
  fn pending_renderer_event_forces_a_checkpoint_reconnect() {
    let exit = AttachExit {
      reason: AttachExitReason::ConnectionClosed,
      next_sequence: Some(u64::MAX),
      received_sequence: u64::MAX,
    };
    let safe = serde_json::to_value(AttachmentEventDto::attachment_exited(
      "attachment",
      &exit,
      false,
    ))
    .unwrap();
    let pending = serde_json::to_value(AttachmentEventDto::attachment_exited(
      "attachment",
      &exit,
      true,
    ))
    .unwrap();

    assert_eq!(safe["next_sequence"], u64::MAX.to_string());
    assert!(pending["next_sequence"].is_null());
  }
}

#[cfg(test)]
mod pane_resize_tests {
  use super::*;

  #[test]
  fn lease_status_preserves_notification_origin_for_frontend_intent_matching() {
    for notification in [true, false] {
      let value = serde_json::to_value(AttachmentEventDto::lease_status(
        "owner",
        LeaseKind::Layout,
        LeaseStatus {
          held: true,
          owned_by_client: false,
          input_control: None,
        },
        notification,
      ))
      .unwrap();
      assert_eq!(value["event_type"], "lease_status");
      assert_eq!(value["notification"], notification);
      assert_eq!(value["status"]["owned_by_client"], false);
    }
  }

  fn divider_request() -> serde_json::Value {
    serde_json::json!({
      "attachment_id": "owner", "request_id": "operation", "view_id": "view",
      "expected_revision": u64::MAX.to_string(), "split_path": [0, u16::MAX],
      "boundary": 0, "position": u16::MAX,
    })
  }

  #[test]
  fn divider_request_preserves_string_revision_and_exact_split_path() {
    let request: ResizeAttachmentDividerRequestDto =
      serde_json::from_value(divider_request()).unwrap();
    assert_eq!(request.attachment_id, "owner");
    assert_eq!(request.request_id, "operation");
    assert_eq!(
      request.divider().unwrap(),
      ctmux_proto::DividerResize {
        view_id: "view".into(),
        expected_revision: u64::MAX,
        split_path: vec![0, u16::MAX],
        boundary: 0,
        position: u16::MAX,
      }
    );
  }

  #[test]
  fn divider_request_rejects_invalid_or_out_of_range_revisions() {
    for revision in ["-1", "invalid", "18446744073709551616"] {
      let mut value = divider_request();
      value["expected_revision"] = revision.into();
      let request: ResizeAttachmentDividerRequestDto = serde_json::from_value(value).unwrap();
      assert!(request.divider().is_err());
    }
    let mut value = divider_request();
    value["expected_revision"] = serde_json::json!(1);
    assert!(serde_json::from_value::<ResizeAttachmentDividerRequestDto>(value).is_err());
  }

  #[test]
  fn divider_request_bounds_split_indices_boundary_and_position() {
    for (field, value) in [
      ("split_path", serde_json::json!([65536])),
      ("split_path", serde_json::json!([-1])),
      ("boundary", serde_json::json!(65536)),
      ("position", serde_json::json!(65536)),
    ] {
      let mut request = divider_request();
      request[field] = value;
      assert!(serde_json::from_value::<ResizeAttachmentDividerRequestDto>(request).is_err());
    }
  }

  #[test]
  fn resize_request_uses_stable_snake_case_fields_and_bounded_amount() {
    let request: ResizeAttachmentPaneRequestDto = serde_json::from_value(serde_json::json!({
      "attachment_id": "owner", "request_id": "operation", "terminal_id": "secondary",
      "direction": "left", "amount": 5,
    }))
    .unwrap();
    assert_eq!(request.request_id, "operation");
    assert_eq!(request.direction, ctmux_proto::ResizeDirection::Left);
    assert_eq!(request.amount, 5);
    assert!(
      serde_json::from_value::<ResizeAttachmentPaneRequestDto>(serde_json::json!({
        "attachment_id": "owner", "request_id": "operation", "terminal_id": "secondary",
        "direction": "left", "amount": 65536,
      }))
      .is_err()
    );
  }
}
