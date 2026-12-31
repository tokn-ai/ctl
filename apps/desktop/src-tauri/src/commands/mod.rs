use ctmux_client::session::{CreateSessionRequest, SessionClient, SessionId};
use ctmux_client::view::ViewClient;
pub mod archives;
pub mod cache;
pub mod history_find;
pub mod inspection;
pub mod views;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ctmux_client::{
  AttachRequest, AttachedSession, AttachmentController, AttachmentControllerOptions, ClientError,
  ClientIdentity, DEFAULT_PRESENTATION_WINDOW_BYTES, get_shell_state, resume_attach,
};
use ctmux_proto::ErrorCode;
use tauri::ipc::Channel;
use tauri::{Manager as _, State, WebviewWindow};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::dto::{
  AcknowledgeAttachmentEventRequestDto, AttachmentEventDto, AttachmentLeaseRequestDto,
  AttachmentRequestDto, CachePreviewCursorDto, CheckpointRequestDto, ConnectionTargetDto,
  CreateSessionRequestDto, KillSessionRequestDto, LeaseKindDto, OpenAttachmentRequestDto,
  OpenAttachmentResponseDto, RenameSessionRequestDto, ResizeAttachmentDividerRequestDto,
  ResizeAttachmentPaneRequestDto, ResizeAttachmentRequestDto, RespondAttachmentInputRequestDto,
  RestartLocalDaemonResponseDto, SaveSshConfigHostRequestDto, SaveSshConfigHostResponseDto,
  SendInputRequestDto, SessionDto, SessionListDto, SetAttachmentDeliveryModeRequestDto,
  SetAttachmentViewZoomRequestDto, ShellStateDto, SshConfigHostCatalogDto, SshConfigHostDto,
  TargetRequestDto, decode_input, observation_timestamp_ms, parse_sequence,
};
use crate::error::{CommandErrorDto, CommandResult};
use crate::local_transport;
use crate::ssh_config;
use crate::state::{AppState, AttachmentActor, forward_attachment_events};
use crate::transport;

const CLIENT_NAME: &str = "ctmux-app";
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LOCAL_SESSION_SHELL_STATE_INSPECTION_TIMEOUT: Duration = Duration::from_millis(250);
const REMOTE_SESSION_SHELL_STATE_INSPECTION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONCURRENT_SESSION_SHELL_STATE_INSPECTIONS: usize = 4;

#[tauri::command]
pub async fn list_ssh_identity_files() -> CommandResult<crate::dto::SshIdentityFileCatalogDto> {
  tauri::async_runtime::spawn_blocking(crate::ssh_identity::discover_identity_files)
    .await
    .map_err(CommandErrorDto::backend)
}

#[tauri::command]
pub async fn list_ssh_config_hosts() -> CommandResult<SshConfigHostCatalogDto> {
  if ctl_core::paths::config_override().is_some() || ctl_core::paths::data_override().is_some() {
    return Ok(SshConfigHostCatalogDto {
      hosts: Vec::new(),
      warnings: Vec::new(),
    });
  }
  let discovery = tauri::async_runtime::spawn_blocking(ssh_config::discover_hosts)
    .await
    .map_err(CommandErrorDto::backend)?
    .map_err(|error| CommandErrorDto::new("ssh_config_discovery_failed", error.to_string()))?;

  Ok(SshConfigHostCatalogDto {
    hosts: discovery
      .hosts
      .into_iter()
      .map(|destination| SshConfigHostDto { destination })
      .collect(),
    warnings: discovery.warnings,
  })
}

#[tauri::command]
pub async fn save_ssh_config_host(
  request: SaveSshConfigHostRequestDto,
) -> CommandResult<SaveSshConfigHostResponseDto> {
  let definition = ssh_config::SshHostDefinition {
    alias: request.alias,
    hostname: request.hostname,
    user: request.user,
    port: request.port,
    identity_file: request.identity_file,
  };
  let destination = tauri::async_runtime::spawn_blocking(move || {
    let destination = ssh_config::save_host(&definition)?;
    Ok::<_, ssh_config::SaveSshConfigError>(destination)
  })
  .await
  .map_err(CommandErrorDto::backend)?
  .map_err(|error| ssh_config_write_error(&error))?;
  Ok(SaveSshConfigHostResponseDto { destination })
}

fn ssh_config_write_error(error: &ssh_config::SaveSshConfigError) -> CommandErrorDto {
  let code = match error {
    ssh_config::SaveSshConfigError::InvalidField(_) => "invalid_ssh_host",
    ssh_config::SaveSshConfigError::AliasConflict(_) => "ssh_alias_conflict",
    ssh_config::SaveSshConfigError::IncompleteDiscovery(_) => "ssh_config_discovery_incomplete",
    ssh_config::SaveSshConfigError::ConcurrentModification => "ssh_config_changed",
    ssh_config::SaveSshConfigError::MalformedManagedBlock(_)
    | ssh_config::SaveSshConfigError::Io { .. }
    | ssh_config::SaveSshConfigError::HomeDirectoryUnavailable(_) => "ssh_config_write_failed",
  };
  CommandErrorDto::new(code, error.to_string())
}

#[tauri::command]
pub async fn list_sessions(request: TargetRequestDto) -> CommandResult<SessionListDto> {
  timeout(Duration::from_secs(30), discover_sessions(request))
    .await
    .map_err(|_| {
      CommandErrorDto::new("session_discovery_timeout", "Session discovery timed out.")
    })?
}

async fn discover_sessions(request: TargetRequestDto) -> CommandResult<SessionListDto> {
  let stream = transport::connect(&request.target).await?;
  let sessions = SessionClient::new(stream, client_identity())
    .list()
    .await
    .map_err(CommandErrorDto::client)?;
  let observed_at_ms = observation_timestamp_ms();
  Ok(SessionListDto {
    // A large inventory or stalled metadata lookup must not prevent import.
    shell_states: timeout(
      Duration::from_secs(5),
      inspect_session_shell_states(&request.target, &sessions),
    )
    .await
    .unwrap_or_default(),
    sessions: sessions
      .into_iter()
      .map(|session| SessionDto::observed_at(session, request.target.clone(), observed_at_ms))
      .collect(),
  })
}

/// Retrieves presentation metadata without making the session list fragile.
///
/// Listing is authoritative. Individual sessions can naturally exit after it
/// returns, so an unavailable endpoint, a failed handshake, or a missing
/// session merely omits that shell snapshot. The frontend then falls back to a
/// neutral title while keeping the list usable.
async fn inspect_session_shell_states(
  target: &crate::dto::ConnectionTargetDto,
  sessions: &[ctmux_proto::SessionInfo],
) -> BTreeMap<String, ShellStateDto> {
  let mut shell_states = BTreeMap::new();
  let mut session_ids = sessions.iter().map(|session| session.session_id.clone());
  let mut inspections = JoinSet::new();

  // A stale lookup must not turn a refresh into one timeout per listed row.
  for _ in 0..MAX_CONCURRENT_SESSION_SHELL_STATE_INSPECTIONS {
    let Some(session_id) = session_ids.next() else {
      break;
    };
    inspections.spawn(inspect_session_shell_state(target.clone(), session_id));
  }

  while let Some(result) = inspections.join_next().await {
    if let Ok(Some((session_id, shell_state))) = result {
      shell_states.insert(session_id, shell_state);
    }

    if let Some(session_id) = session_ids.next() {
      inspections.spawn(inspect_session_shell_state(target.clone(), session_id));
    }
  }

  shell_states
}

async fn inspect_session_shell_state(
  target: crate::dto::ConnectionTargetDto,
  session_id: String,
) -> Option<(String, ShellStateDto)> {
  let identity = client_identity();
  let inspection_timeout = if target.is_local() {
    LOCAL_SESSION_SHELL_STATE_INSPECTION_TIMEOUT
  } else {
    REMOTE_SESSION_SHELL_STATE_INSPECTION_TIMEOUT
  };
  let snapshot = timeout(inspection_timeout, async {
    let stream = transport::connect_existing(&target).await?;
    get_shell_state(stream, &identity, &session_id)
      .await
      .map_err(CommandErrorDto::client)
  })
  .await
  .ok()?
  .ok()?;

  (snapshot.session.session_id == session_id).then(|| (session_id, snapshot.shell_state.into()))
}

#[tauri::command]
pub async fn create_session(request: CreateSessionRequestDto) -> CommandResult<SessionDto> {
  let terminal_size = request.terminal_size.into_proto()?;
  let native = matches!(request.target, ConnectionTargetDto::Local);
  let wsl = request.target.is_wsl();
  let (command, working_directory) = tauri::async_runtime::spawn_blocking(move || {
    use ctl_core::windows_shell::WindowsShell;
    let mut directory = request.working_directory;
    if directory.is_none() && native && request.shell != Some(WindowsShell::Wsl) {
      directory = Some(local_transport::default_working_directory()?);
    }
    let command =
      WindowsShell::local_command(request.shell, cfg!(windows) && native, wsl, &mut directory)
        .map_err(|message| CommandErrorDto::new("invalid_shell", message))?;
    Ok::<_, CommandErrorDto>((command, directory))
  })
  .await
  .map_err(CommandErrorDto::backend)??;
  let stream = transport::connect(&request.target).await?;
  let session = SessionClient::new(stream, client_identity())
    .create(CreateSessionRequest {
      name: None,
      command,
      cwd: working_directory,
      terminal_size,
    })
    .await
    .map_err(CommandErrorDto::client)?;
  Ok(SessionDto::new(session, request.target))
}

#[tauri::command]
pub async fn kill_session(request: KillSessionRequestDto) -> CommandResult<()> {
  let stream = transport::connect(&request.target).await?;
  SessionClient::new(stream, client_identity())
    .terminate(SessionId(request.session_id))
    .await
    .map_err(CommandErrorDto::client)
}

#[tauri::command]
pub async fn rename_session(request: RenameSessionRequestDto) -> CommandResult<SessionDto> {
  if request.session_id.trim().is_empty() {
    return Err(CommandErrorDto::new(
      "invalid_request",
      "A session ID is required to rename a session.",
    ));
  }
  let identity = client_identity();
  let stream = transport::connect(&request.target).await?;
  let selected = ViewClient::new(stream, identity.clone())
    .get(SessionId(request.session_id.clone()))
    .await
    .map_err(CommandErrorDto::client)?;
  // GetView accepts a display name as a fallback. Treat the desktop request
  // as stale if that resolved to any root other than the selected ID.
  require_rename_session_identity(&request.session_id, &selected.session_id)?;

  let stream = transport::connect(&request.target).await?;
  let session = SessionClient::new(stream, identity)
    .rename(SessionId(request.session_id.clone()), request.name)
    .await
    .map_err(rename_session_error)?;
  require_rename_session_identity(&request.session_id, &session.session_id)?;
  Ok(SessionDto::new(session, request.target))
}

fn require_rename_session_identity(expected_id: &str, resolved_id: &str) -> CommandResult<()> {
  if expected_id == resolved_id {
    return Ok(());
  }
  Err(CommandErrorDto::new(
    "session_not_found",
    "The daemon did not identify the selected session.",
  ))
}

fn rename_session_error(error: ClientError) -> CommandErrorDto {
  match error {
    ClientError::UnsupportedOperation {
      operation: "session.rename",
      ..
    } => CommandErrorDto::new("session_rename_unsupported", error.to_string()),
    ClientError::Server {
      code: ErrorCode::InvalidRequest,
      ref message,
    } if message == "managed task sessions cannot be renamed" => {
      CommandErrorDto::new("session_rename_managed", message.clone())
    }
    error => CommandErrorDto::client(error),
  }
}

/// Gracefully replaces the local `ctmuxd` process after terminating all of its
/// sessions through its owner-only local-control endpoint.
///
/// It first probes the endpoint without touching the active attachment. A
/// legacy daemon therefore returns a typed unsupported error without being
/// detached. Only a daemon that advertises cooperative restart is detached
/// before the destructive request, which clears any pending presentation ACK
/// and lets the daemon drain naturally without PID signals or live-socket
/// removal.
#[tauri::command]
pub async fn restart_local_daemon(
  window: WebviewWindow,
  state: State<'_, AppState>,
) -> CommandResult<RestartLocalDaemonResponseDto> {
  let daemon_restart_transition = state.daemon_restart_transition();
  let _daemon_restart_guard = daemon_restart_transition.lock().await;

  let preflight = local_transport::preflight_restart_daemon().await?;
  if preflight.requires_attachment_detach() {
    let window_label = window.label().to_owned();
    let window_transition = state.window_transition(&window_label);
    let _window_transition_guard = window_transition.lock().await;
    state.detach_active_local_window(&window_label).await?;
  }

  let outcome = local_transport::restart_daemon(preflight).await?;
  Ok(RestartLocalDaemonResponseDto {
    terminated_sessions: outcome.terminated_sessions,
  })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn open_attachment(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: OpenAttachmentRequestDto,
  on_event: Channel<AttachmentEventDto>,
  on_opening: Channel<String>,
) -> CommandResult<OpenAttachmentResponseDto> {
  let attachment_id = uuid::Uuid::new_v4().to_string();
  let window_label = window.label().to_owned();
  Box::pin(state.open_attachment(
    &window_label,
    &attachment_id,
    || {
      on_opening
        .send(attachment_id.clone())
        .map_err(CommandErrorDto::backend)
    },
    open_reserved_attachment(
      state.inner().clone(),
      window_label.clone(),
      attachment_id.clone(),
      request,
      on_event,
    ),
  ))
  .await
}

#[tauri::command]
pub async fn cancel_attachment_open(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: AttachmentRequestDto,
) -> CommandResult<()> {
  state.cancel_opening(window.label(), &request.attachment_id);
  Ok(())
}

fn attachment_options(stream: &ctl_client::Transport) -> AttachmentControllerOptions {
  AttachmentControllerOptions {
    history_compression: match stream {
      ctl_client::Transport::Ssh(_) => ctmux_client::HistoryCompression::Zstd,
      ctl_client::Transport::Local(_) => ctmux_client::HistoryCompression::None,
    },
    // This bridge is paired with the GUI's xterm presenter, which always
    // creates a renderer at the authoritative attached grid before draining
    // queued events. An initial checkpoint still invalidates the cursor until
    // the frontend applies and acknowledges that checkpoint.
    renderer_starts_compatible: true,
    // Lease buttons express the user's current intent. Automatic reacquire
    // would immediately undo an explicit release on the next heartbeat.
    reacquire_input_lease: false,
    reacquire_layout_lease: false,
    resize_after_layout_reacquire: None,
    ..AttachmentControllerOptions::default()
  }
}

async fn open_reserved_attachment(
  state: AppState,
  window_label: String,
  attachment_id: String,
  request: OpenAttachmentRequestDto,
  on_event: Channel<AttachmentEventDto>,
) -> CommandResult<OpenAttachmentResponseDto> {
  let root_requested = request.session.clone();
  let terminal_size = request.terminal_size.into_proto()?;
  let resume_from = parse_sequence(request.resume_from)?;
  let (stream, attached, replaced_attachment_id) = connect_attachment(
    &state,
    &window_label,
    &request.target,
    request.resume_attachment_id.as_deref(),
    AttachRequest {
      history_rows: Some(
        request
          .history_rows
          .unwrap_or_default()
          .max(ctmux_proto::initial_history_rows(terminal_size.rows))
          .min(ctmux_proto::MAX_HISTORY_ROWS),
      ),
      session: request.session,
      resume_from,
      terminal_size,
      request_input_lease: request.request_input_lease,
      request_layout_lease: request.request_layout_lease,
      request_command_line: false,
      request_running_command: true,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    },
  )
  .await?;
  let options = attachment_options(&stream);
  let remote_observation = match &stream {
    ctl_client::Transport::Ssh(stream) => {
      stream.remote_identity.as_deref().cloned().map(|identity| {
        crate::about::observations::RemoteObservation {
          identity,
          handshake: attached.handshake_info.clone(),
          remote_platform: request.target.remote_platform(),
          label: request.target.label().into(),
          host_id: request
            .cache_host_key
            .as_deref()
            .and_then(|key| key.strip_prefix("host:"))
            .map(str::to_owned),
        }
      })
    }
    ctl_client::Transport::Local(_) => None,
  };
  // Transport verification has completed. Expose the actual environment to
  // the GUI so separate saved SSH aliases can recognize their shared owner.
  let target = verified_attachment_target(
    request.target.clone(),
    remote_observation.as_ref().map(|remote| &remote.identity),
  );
  let (controller, control, events) =
    AttachmentController::new(stream, &attached, options).map_err(CommandErrorDto::client)?;
  let response = OpenAttachmentResponseDto::new(attachment_id.clone(), &attached, target.clone());
  let actor = Arc::new(
    AttachmentActor::new(attachment_id.clone(), window_label.clone(), target, control)
      .with_resume(&attached)
      .with_cache(
        ctmux_client::cache::CacheIdentity {
          host_key: request
            .cache_host_key
            .unwrap_or_else(|| match &request.target {
              ConnectionTargetDto::Ssh { destination, .. } => format!("ssh:{destination}"),
              ConnectionTargetDto::Local => "local".into(),
              #[cfg(windows)]
              ConnectionTargetDto::LocalWsl { .. } => "host:local-wsl".into(),
            }),
          session_id: attached.session.session_id.clone(),
          terminal_id: attached.session.terminal_id.clone(),
          name: attached.session.name.clone(),
          terminal_size: attached.session.terminal_size.clone(),
          primary: root_requested == attached.session.session_id,
        },
        cache_rewind_from(
          &attached,
          &root_requested,
          resume_from,
          request.cache_preview,
        ),
      )
      .with_remote_observation(remote_observation),
  );
  state.activate(
    &window_label,
    &attachment_id,
    Arc::clone(&actor),
    replaced_attachment_id,
  )?;

  tauri::async_runtime::spawn(forward_attachment_events(
    state,
    actor,
    events,
    on_event,
    controller.run(),
  ));
  Ok(response)
}

fn cache_rewind_from(
  attached: &AttachedSession,
  requested_terminal: &str,
  resume_from: Option<u64>,
  cache_preview: Option<CachePreviewCursorDto>,
) -> Option<u64> {
  let terminal_id = &attached.session.terminal_id;
  let replacement = attached.checkpoint.as_ref()?.sequence;
  cache_preview
    .filter(|preview| preview.terminal_id == *terminal_id)
    .and_then(|preview| preview.sequence.parse().ok())
    .or(resume_from.filter(|_| requested_terminal == terminal_id))
    .filter(|sequence| replacement < *sequence)
}

async fn connect_attachment<'a>(
  state: &AppState,
  window_label: &str,
  target: &ConnectionTargetDto,
  resume_attachment_id: Option<&'a str>,
  request: AttachRequest,
) -> CommandResult<(ctl_client::Transport, AttachedSession, Option<&'a str>)> {
  let identity = client_identity();
  let fallback_target;
  let target = if let Some(previous_id) = resume_attachment_id
    && let Some((pinned_target, token)) =
      state.resume_attachment(window_label, previous_id, target, &request.session)
  {
    let stream = transport::connect(&pinned_target).await?;
    match resume_attach(stream, &identity, token, request.clone()).await {
      Ok((stream, attached)) => return Ok((stream, attached, Some(previous_id))),
      Err(ClientError::Server {
        code: ErrorCode::AttachmentResumeRejected,
        ..
      }) => {
        state.forget_resume(window_label, previous_id);
      }
      Err(error) => return Err(CommandErrorDto::client(error)),
    }
    fallback_target = pinned_target;
    &fallback_target
  } else {
    target
  };

  let stream = transport::connect(target).await?;
  let (stream, attached) = SessionClient::new(stream, identity)
    .attach(request)
    .await
    .map_err(CommandErrorDto::client)?;
  Ok((stream, attached, None))
}

fn verified_attachment_target(
  mut target: ConnectionTargetDto,
  identity: Option<&ctl_proto::RemoteIdentity>,
) -> ConnectionTargetDto {
  if let (ConnectionTargetDto::Ssh { remote_info, .. }, Some(identity)) = (&mut target, identity) {
    *remote_info = Some(Box::new(identity.clone()));
  }
  target
}

#[tauri::command]
pub async fn send_input(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: SendInputRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  let data = decode_input(&request.data_base64)?;
  actor
    .control
    .input_for_lease(data, request.input_revision, request.terminal_reply)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn resize_attachment(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: ResizeAttachmentRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  let terminal_size = request.terminal_size.into_proto()?;
  actor
    .control
    .resize(terminal_size)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn resize_attachment_divider(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: ResizeAttachmentDividerRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  if !actor.control.supports_divider_resize() {
    return Err(CommandErrorDto::new(
      "divider_resize_unsupported",
      "Divider dragging requires ctmux contract 1.1.17. Update the running ctmuxd daemon and reconnect to use it.",
    ));
  }
  actor
    .control
    .resize_divider(request.divider()?, request.request_id)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn resize_attachment_pane(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: ResizeAttachmentPaneRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  if !actor.control.supports_pane_resize() {
    return Err(CommandErrorDto::new(
      "pane_resize_unsupported",
      "This server does not support pane resizing. Upgrade ctmuxd to use it.",
    ));
  }
  actor
    .control
    .resize_pane(
      request.terminal_id,
      request.direction,
      request.amount,
      request.request_id,
    )
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn set_attachment_view_zoom(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: SetAttachmentViewZoomRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  if !actor.control.supports_view_zoom() {
    return Err(CommandErrorDto::new(
      "view_zoom_unsupported",
      "This server does not support pane zoom. Upgrade ctmuxd to use it.",
    ));
  }
  actor
    .control
    .set_view_zoom(request.terminal_id)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn acquire_attachment_lease(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: AttachmentLeaseRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  match request.lease {
    LeaseKindDto::Input => actor.control.acquire_input().await,
    LeaseKindDto::Layout => {
      actor
        .control
        .request_lease(ctmux_proto::LeaseKind::Layout)
        .await
    }
  }
  .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn respond_attachment_input(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: RespondAttachmentInputRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  actor
    .control
    .respond_input(request.request_id, request.decision)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn release_attachment_lease(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: AttachmentLeaseRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  actor
    .control
    .release_lease(request.lease.into())
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn acknowledge_attachment_event(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: AcknowledgeAttachmentEventRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  actor.acknowledge(&request.event_id).await
}

#[tauri::command]
pub async fn request_attachment_checkpoint(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: CheckpointRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  let result = match request.history_rows {
    Some(rows) => {
      actor.history_find.request(rows, request.find_id);
      actor.control.request_history_rows(rows).await
    }
    None => actor.control.request_checkpoint().await,
  };
  if result.is_err()
    && let Some(id) = request.find_id
  {
    actor.history_find.release(id);
  }
  result.map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn set_attachment_delivery_mode(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: SetAttachmentDeliveryModeRequestDto,
) -> CommandResult<()> {
  let actor = state.actor(window.label(), &request.attachment_id)?;
  actor
    .set_delivery_mode(request.mode, request.activity_region)
    .await
    .map_err(CommandErrorDto::attachment_command)
}

#[tauri::command]
pub async fn detach_attachment(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: AttachmentRequestDto,
) -> CommandResult<()> {
  let transition = state.window_transition(window.label());
  let _transition_guard = transition.lock().await;
  state
    .detach_attachment(window.label(), &request.attachment_id)
    .await
}

#[tauri::command]
pub async fn close_attachment_window(
  window: WebviewWindow,
  state: State<'_, AppState>,
  quit: Option<bool>,
) -> CommandResult<()> {
  if quit == Some(true) && window.label() == "main" {
    // The workspace has finished saving. The application exit handler
    // drains every attachment before exiting, including pending opens.
    window.app_handle().exit(0);
    return Ok(());
  }
  state.retire_attachment_window(window.label()).await;
  if let Err(error) = window.destroy() {
    state.reopen_after_close_failure(window.label());
    return Err(CommandErrorDto::backend(error));
  }
  Ok(())
}

fn client_identity() -> ClientIdentity {
  ClientIdentity {
    name: CLIENT_NAME.into(),
    version: CLIENT_VERSION.into(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::dto::{ConnectionTargetDto, TerminalSizeDto};

  #[tokio::test]
  async fn shell_profiles_are_optional_typed_and_rejected_before_contacting_ssh() {
    use ctl_core::windows_shell::WindowsShell;
    let mut input = serde_json::json!({
      "target": {"kind": "ssh", "destination": "test.invalid"},
      "terminal_size": {"columns": 80, "rows": 24},
    });
    let decode = |value| serde_json::from_value::<CreateSessionRequestDto>(value);
    assert_eq!(decode(input.clone()).unwrap().shell, None);
    input["shell"] = "powershell".into();
    let request = decode(input.clone()).unwrap();
    assert_eq!(request.shell, Some(WindowsShell::PowerShell));
    assert_eq!(
      create_session(request).await.unwrap_err().code,
      "invalid_shell"
    );
    input["shell"] = "powershell.exe -Command custom".into();
    assert!(decode(input.clone()).is_err());
    input["target"] = serde_json::json!({"kind":"local_wsl", "host_id":"local-wsl"});
    input["shell"] = "cmd".into();
    #[cfg(windows)]
    assert_eq!(
      create_session(decode(input).unwrap())
        .await
        .unwrap_err()
        .code,
      "invalid_shell"
    );
    #[cfg(not(windows))]
    assert!(decode(input).is_err());
  }

  #[tokio::test]
  async fn rename_session_rejects_an_empty_id_before_connecting() {
    let result = rename_session(RenameSessionRequestDto {
      target: ConnectionTargetDto::Local,
      session_id: " ".into(),
      name: "renamed".into(),
    })
    .await;
    assert_eq!(result.unwrap_err().code, "invalid_request");
  }

  #[test]
  fn rename_session_rejects_a_selector_resolved_to_a_different_id() {
    assert!(require_rename_session_identity("selected-id", "selected-id").is_ok());
    let error = require_rename_session_identity("selected-id", "namesake-id").unwrap_err();
    assert_eq!(error.code, "session_not_found");
  }

  #[test]
  fn rename_session_preserves_domain_errors_and_identifies_an_older_daemon() {
    let unsupported = rename_session_error(ClientError::UnsupportedOperation {
      operation: "session.rename",
      protocol_version: ctmux_proto::CONTRACT_V1_1_19,
    });
    assert_eq!(unsupported.code, "session_rename_unsupported");
    let managed = rename_session_error(ClientError::Server {
      code: ErrorCode::InvalidRequest,
      message: "managed task sessions cannot be renamed".into(),
    });
    assert_eq!(managed.code, "session_rename_managed");
    for (code, expected) in [
      (ErrorCode::InvalidSessionName, "invalid_session_name"),
      (ErrorCode::SessionAlreadyExists, "session_already_exists"),
      (ErrorCode::SessionNotFound, "session_not_found"),
      (ErrorCode::InvalidRequest, "invalid_request"),
    ] {
      let error = rename_session_error(ClientError::Server {
        code,
        message: "Rename failed.".into(),
      });
      assert_eq!(error.code, expected);
      assert_eq!(error.message, "Rename failed.");
    }
  }
  #[test]
  fn attachment_targets_preserve_the_route_and_publish_the_verified_environment() {
    let identity = ctl_proto::RemoteIdentity {
      protocols: ctl_proto::agent_protocols(),
      remote_id: "verified-environment".into(),
      agent_version: "0.1.0".into(),
      build: None,
      ctmux_restart_supported: false,
      bundle: None,
    };
    let original = ConnectionTargetDto::ssh("saved-alias");
    let enriched = verified_attachment_target(original.clone(), Some(&identity));
    let ConnectionTargetDto::Ssh {
      destination,
      remote_info,
      ..
    } = &enriched
    else {
      panic!("SSH attachment must retain its route");
    };
    assert_eq!(destination, "saved-alias");
    assert_eq!(remote_info.as_deref(), Some(&identity));
    let mut route = enriched;
    if let ConnectionTargetDto::Ssh { remote_info, .. } = &mut route {
      *remote_info = None;
    }
    assert_eq!(route, original);
    assert_eq!(verified_attachment_target(original.clone(), None), original);
    assert_eq!(
      verified_attachment_target(ConnectionTargetDto::Local, Some(&identity)),
      ConnectionTargetDto::Local
    );
  }

  /// Exercises the public command functions invoked by Tauri without a
  /// `WebView`. The caller supplies an OpenSSH destination and may supply the
  /// structured settings used by app-local hosts. Authentication and host
  /// verification remain owned by OpenSSH.
  #[tokio::test]
  #[ignore = "requires CTMUX_TEST_SSH_TARGET and a live ctl-agent SSH endpoint"]
  async fn creates_lists_attaches_and_kills_a_session_over_ssh() {
    let destination = std::env::var("CTMUX_TEST_SSH_TARGET")
      .expect("set CTMUX_TEST_SSH_TARGET to an OpenSSH destination");
    let target = ConnectionTargetDto::Ssh {
      ssh_config_alias: None,
      use_ssh_config_master: None,
      remote_info: None,
      remote_platform: None,
      destination,
      hostname: std::env::var("CTMUX_TEST_SSH_HOSTNAME").ok(),
      user: std::env::var("CTMUX_TEST_SSH_USER").ok(),
      port: std::env::var("CTMUX_TEST_SSH_PORT")
        .ok()
        .map(|port| port.parse().expect("CTMUX_TEST_SSH_PORT must be a u16")),
      identity_file: std::env::var("CTMUX_TEST_SSH_IDENTITY_FILE").ok(),
      gateway_route: Vec::new(),
      vpn_connection_id: None,
      gateways: Box::default(),
    };
    let created = create_session(CreateSessionRequestDto {
      shell: None,
      target: target.clone(),
      working_directory: None,
      terminal_size: TerminalSizeDto {
        columns: 80,
        rows: 24,
        pixel_width: None,
        pixel_height: None,
      },
    })
    .await
    .expect("create remote session");

    assert_eq!(created.target, target);
    let listed = list_sessions(TargetRequestDto {
      target: target.clone(),
    })
    .await
    .expect("list remote sessions");
    assert!(
      listed
        .sessions
        .iter()
        .any(|session| session.session_id == created.session_id)
    );

    let stream = transport::connect(&target)
      .await
      .expect("open remote attachment transport");
    let (_stream, attached) = ctmux_client::begin_attach(
      stream,
      &client_identity(),
      AttachRequest {
        history_rows: None,
        session: created.session_id.clone(),
        resume_from: None,
        terminal_size: ctmux_proto::TerminalSize::default(),
        request_input_lease: false,
        request_layout_lease: false,
        request_command_line: false,
        request_running_command: true,
        presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
      },
    )
    .await
    .expect("attach to remote session");
    assert_eq!(attached.session.session_id, created.session_id);

    kill_session(KillSessionRequestDto {
      target,
      session_id: created.session_id,
    })
    .await
    .expect("kill remote session");
  }
}
