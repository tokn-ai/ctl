//! Saved VPN connections and native adapters for the ctld-owned VPN service.

mod client;
mod coordinator;
mod enrollment;
mod models;
mod remote;
mod repository;
mod sign_in;

#[cfg(test)]
mod tests;

use std::future::Future;
use std::path::PathBuf;
use std::sync::LazyLock;

use ctl_ipc::{VpnConnection, VpnSnapshot, VpnStatus};

use crate::error::{CommandErrorDto, CommandResult};
use coordinator::{Cancellation, Coordinators};
use models::VpnSettingsInput;
pub use models::{
  BeginVpnEnrollmentRequest, ConnectVpnRequest, DeleteVpnConnectionRequest, OpenVpnSignInRequest,
  SaveVpnConnectionRequest, SaveVpnEnrollmentRequest, StopVpnRequest, VpnConnectionsSnapshot,
  VpnEnrollmentRequest, VpnEnrollmentSaveResult, VpnEnrollmentSnapshot,
};
use repository::Repository;

/// Metadata-only saved settings for the Credentials page. The existing loader
/// removes passwords before returning this snapshot.
pub(crate) fn credential_metadata(snapshot: &VpnConnectionsSnapshot) -> Vec<CredentialMetadata> {
  snapshot
    .connections
    .iter()
    .map(|connection| {
      let settings = match &connection.settings {
        models::VpnSettingsSummary::Openconnect {
          url,
          username,
          has_password,
          ..
        } => CredentialSettings::Openconnect {
          url: url.clone(),
          username: username.clone(),
          has_password: *has_password,
        },
        models::VpnSettingsSummary::Tailscale { hostname, .. } => CredentialSettings::Tailscale {
          hostname: hostname.clone(),
        },
        models::VpnSettingsSummary::Openvpn { .. } => CredentialSettings::Openvpn,
      };
      CredentialMetadata {
        connection_id: connection.connection_id.clone(),
        name: connection.name.clone(),
        settings,
      }
    })
    .collect()
}

pub(crate) struct CredentialMetadata {
  pub connection_id: String,
  pub name: String,
  pub settings: CredentialSettings,
}

pub(crate) enum CredentialSettings {
  Openconnect {
    url: String,
    username: String,
    has_password: bool,
  },
  Tailscale {
    hostname: Option<String>,
  },
  Openvpn,
}

// Each VPN coordinates independently across windows, including profile loading.
static COORDINATORS: LazyLock<Coordinators> = LazyLock::new(Coordinators::default);
static ENROLLMENTS: LazyLock<enrollment::Enrollments> =
  LazyLock::new(enrollment::Enrollments::default);

#[tauri::command]
pub async fn begin_vpn_enrollment(
  app: tauri::AppHandle,
  window: tauri::WebviewWindow,
  request: BeginVpnEnrollmentRequest,
) -> CommandResult<VpnEnrollmentSnapshot> {
  ENROLLMENTS.begin(repository(&app)?, window.label().into(), request)
}

#[tauri::command]
pub async fn vpn_enrollment_status(
  window: tauri::WebviewWindow,
  request: VpnEnrollmentRequest,
) -> CommandResult<VpnEnrollmentSnapshot> {
  ENROLLMENTS
    .status(window.label(), &request.enrollment_id)
    .await
}

#[tauri::command]
pub async fn save_vpn_enrollment(
  window: tauri::WebviewWindow,
  request: SaveVpnEnrollmentRequest,
) -> CommandResult<VpnEnrollmentSaveResult> {
  ENROLLMENTS
    .save(
      window.label(),
      &request.enrollment_id,
      request.expected_revision,
      request.name,
    )
    .await
}

#[tauri::command]
pub async fn cancel_vpn_enrollment(
  window: tauri::WebviewWindow,
  request: VpnEnrollmentRequest,
) -> CommandResult<()> {
  ENROLLMENTS
    .cancel(window.label(), &request.enrollment_id)
    .await
}

pub(crate) async fn close_window(window_label: &str) {
  ENROLLMENTS.close_window(window_label).await;
}

/// The About page observes exactly the same owner selected for VPN operations.
pub(crate) fn owner_endpoint() -> PathBuf {
  client::selected_socket_path()
}

/// Explicit host operations may start their saved VPN before authenticating SSH.
/// Dropping a host attempt stops waiting but never stops a shared VPN startup.
#[cfg(unix)]
pub(crate) async fn ensure_for_host(
  app: &tauri::AppHandle,
  target: &crate::dto::ConnectionTargetDto,
  prompts: &crate::ssh_auth::PromptContext,
) -> CommandResult<()> {
  if !target.is_local() {
    crate::ssh_auth::check_route_support(&target.to_ssh_target()?).await?;
  }
  for (vpn_route_index, route) in target.vpn_route()?.into_iter().enumerate() {
    let repository = repository(app)?;
    let connection_id = route.connection_id;
    let owner_destination = route.owner.as_ref().map(|owner| owner.destination.clone());
    let remote_owner = route.owner.is_some();
    let status = if let Some(owner) = route.owner {
      let control_path = crate::ssh_auth::ensure_target_master(owner.clone(), prompts).await?;
      let key =
        remote::coordinator_key(&owner, route.expected_remote_id.as_deref(), &connection_id)?;
      let client = ctl_ipc::remote_vpn::Client::new(owner, route.expected_remote_id)
        .with_control_path(control_path);
      await_shared_start(async move {
        remote::connect_saved(repository, connection_id, key, client).await
      })
      .await
    } else {
      start_local_for_host(app, repository, connection_id).await
    }
    .map_err(saved_route_error)
    .map_err(|error| remote::route_error(error, vpn_route_index, owner_destination.as_deref()))?;
    if remote_owner {
      remote::require_connected(&status).map_err(|error| {
        remote::route_error(error, vpn_route_index, owner_destination.as_deref())
      })?;
    } else {
      require_connected(&status)?;
    }
  }
  Ok(())
}

/// Direct Windows SSH supports local VPNs. A VPN on another SSH host needs
/// a brokered master, so reject the whole route before starting anything.
#[cfg(windows)]
pub(crate) async fn ensure_for_host(
  app: &tauri::AppHandle,
  target: &crate::dto::ConnectionTargetDto,
) -> CommandResult<()> {
  ensure_local_route(target, async |id| {
    start_local_for_host(app, repository(app)?, id).await
  })
  .await
}

#[cfg(any(windows, test))]
async fn ensure_local_route(
  target: &crate::dto::ConnectionTargetDto,
  start: impl AsyncFnOnce(String) -> CommandResult<VpnStatus>,
) -> CommandResult<()> {
  let mut routes = target.vpn_route()?;
  if routes.iter().any(|route| route.owner.is_some()) {
    return Err(CommandErrorDto::new(
      "remote_vpn_unsupported",
      "Connecting through a VPN on an SSH gateway requires a macOS or Linux client.",
    ));
  }
  // A validated route has at most one local VPN, always its first step.
  if let Some(route) = routes.pop() {
    let status = start(route.connection_id)
      .await
      .map_err(saved_route_error)?;
    require_connected(&status)?;
  }
  Ok(())
}

fn saved_route_error(mut error: CommandErrorDto) -> CommandErrorDto {
  if error.code == "vpn_connection_not_found" {
    error.message =
      "The host's saved VPN no longer exists. Choose another connection in the host settings."
        .into();
  }
  error
}

async fn start_local_for_host(
  app: &tauri::AppHandle,
  repository: Repository,
  connection_id: String,
) -> CommandResult<VpnStatus> {
  let app = app.clone();
  await_shared_start(async move {
    use tauri::Emitter;
    let result = connect_saved(
      repository,
      ConnectVpnRequest {
        connection_id,
        target: None,
      },
    )
    .await;
    // The host can cancel while the shared start completes. Invalidate
    // inside its task and never broadcast credentials or login URLs.
    let _ = app.emit("vpn-runtime-changed", ());
    result.map(|result| result.status)
  })
  .await
}

async fn await_shared_start<F>(start: F) -> CommandResult<VpnStatus>
where
  F: Future<Output = CommandResult<VpnStatus>> + Send + 'static,
{
  // A host does not own the VPN. Keep its operation and coordinator alive if
  // that host cancels, since another host may already be awaiting the same VPN.
  tauri::async_runtime::spawn(start)
    .await
    .map_err(task_error)?
}

fn require_connected(status: &VpnStatus) -> CommandResult<()> {
  if status.is_route_ready() {
    return Ok(());
  }
  if status.provider == ctl_ipc::VpnProvider::Tailscale
    && status.state == ctl_ipc::VpnState::Starting
    && !status.status_unavailable
    && status
      .auth_url
      .as_deref()
      .is_some_and(ctl_ipc::vpn::is_tailscale_auth_url)
  {
    return Err(CommandErrorDto::new(
      "vpn_sign_in_required",
      "Sign in to the selected VPN on the VPN page, then reconnect the host.",
    ));
  }
  Err(CommandErrorDto::new(
    "vpn_not_connected",
    "The selected VPN is not connected. Check its settings on the VPN page and reconnect the host.",
  ))
}

fn repository(_app: &tauri::AppHandle) -> CommandResult<Repository> {
  let profiles = ctl_client::hosts::vpn_profiles::path()?;
  let hosts = ctl_core::paths::config_directory()
    .map_err(|_| {
      CommandErrorDto::new("vpn_storage_unavailable", "Could not locate host settings.")
    })?
    .join("hosts.json");
  Ok(Repository::new(profiles, hosts))
}

#[tauri::command]
pub async fn load_vpn_connections(app: tauri::AppHandle) -> CommandResult<VpnConnectionsSnapshot> {
  let repository = repository(&app)?;
  tauri::async_runtime::spawn_blocking(move || repository.load())
    .await
    .map_err(task_error)?
}

#[derive(Debug, serde::Serialize)]
pub struct OpenVpnProfileValidation {
  credentials: ctl_ipc::openvpn_profile::CredentialMode,
}

/// Only return the credential prompt to display. An imported file may contain
/// private keys, certificates, and passwords, including in malformed blocks.
#[tauri::command]
pub async fn validate_openvpn_profile(
  config: zeroize::Zeroizing<String>,
) -> CommandResult<OpenVpnProfileValidation> {
  let credentials = ctl_ipc::openvpn_profile::credential_mode(&config)
    .map_err(|message| CommandErrorDto::new("vpn_connections_invalid", message))?;
  Ok(OpenVpnProfileValidation { credentials })
}

#[tauri::command]
pub async fn save_vpn_connection(
  app: tauri::AppHandle,
  request: SaveVpnConnectionRequest,
) -> CommandResult<VpnConnectionsSnapshot> {
  save_with_inventory(repository(&app)?, request, mutation_status).await
}

async fn save_with_inventory<F: Future<Output = CommandResult<VpnSnapshot>>>(
  repository: Repository,
  request: SaveVpnConnectionRequest,
  inventory: impl FnOnce() -> F,
) -> CommandResult<VpnConnectionsSnapshot> {
  // Only a native-generated ID can bypass runtime discovery. A supplied ID
  // must refer to an existing profile and always takes its coordinator.
  let Some(id) = request.connection.connection_id.as_deref() else {
    return tauri::async_runtime::spawn_blocking(move || repository.create(request))
      .await
      .map_err(task_error)?;
  };
  let coordinator = COORDINATORS.get(id);
  let _change = coordinator.changes.lock().await;
  let status = inventory().await?;
  tauri::async_runtime::spawn_blocking(move || repository.save_with_status(request, &status))
    .await
    .map_err(task_error)?
}

#[tauri::command]
pub async fn delete_vpn_connection(
  app: tauri::AppHandle,
  request: DeleteVpnConnectionRequest,
) -> CommandResult<VpnConnectionsSnapshot> {
  let repository = repository(&app)?;
  let coordinator = COORDINATORS.get(&request.connection_id);
  let _change = coordinator.changes.lock().await;
  let status = mutation_status().await?;
  tauri::async_runtime::spawn_blocking(move || repository.delete(&request, &status))
    .await
    .map_err(task_error)?
}

/// Preserve the individual result for older callers. New desktop clients can
/// reconcile the same local observation without a second engine inspection.
#[derive(serde::Serialize)]
pub struct VpnActionResult {
  #[serde(flatten)]
  status: VpnStatus,
  #[serde(skip_serializing_if = "Option::is_none")]
  snapshot: Option<VpnSnapshot>,
}

impl VpnActionResult {
  fn remote(status: VpnStatus) -> Self {
    Self {
      status,
      snapshot: None,
    }
  }
}

/// A shared proxy can still answer after a concurrent disconnect has released
/// this daemon's lease. Never open SSH or prompt for login on that result.
fn require_start_lease(status: &VpnStatus) -> CommandResult<()> {
  if status.locally_connected == Some(false) {
    return Err(CommandErrorDto::new(
      "vpn_released",
      "The VPN was released while connecting. Try connecting again.",
    ));
  }
  Ok(())
}

#[tauri::command]
pub async fn connect_vpn(
  app: tauri::AppHandle,
  request: ConnectVpnRequest,
) -> CommandResult<VpnActionResult> {
  connect_saved(repository(&app)?, request).await
}

async fn connect_saved(
  repository: Repository,
  request: ConnectVpnRequest,
) -> CommandResult<VpnActionResult> {
  if let Some(target) = &request.target {
    remote::require_verified_owner(target)?;
    let (client, key) = remote::client_for_target(target, &request.connection_id).await?;
    return remote::connect_saved(repository, request.connection_id, key, client)
      .await
      .map(VpnActionResult::remote);
  }
  let coordinator = COORDINATORS.get(&request.connection_id);
  coordinator
    .connect(|cancellation| async move {
      let (status, snapshot) = connect_with_cancellation(
        repository,
        request,
        |connection| async move {
          client::client()
            .start_connection_with_snapshot(connection)
            .await
        },
        Some(cancellation),
      )
      .await?;
      require_start_lease(&status)?;
      Ok(VpnActionResult { status, snapshot })
    })
    .await
}

#[cfg(test)]
async fn connect_with<F, S>(
  repository: Repository,
  request: ConnectVpnRequest,
  start: F,
) -> CommandResult<VpnStatus>
where
  F: FnOnce(VpnConnection) -> S,
  S: Future<Output = Result<VpnStatus, ctl_ipc::vpn::VpnError>>,
{
  connect_with_cancellation(repository, request, start, None).await
}

async fn connect_with_cancellation<F, S, T>(
  repository: Repository,
  request: ConnectVpnRequest,
  start: F,
  cancellation: Option<Cancellation<'_>>,
) -> CommandResult<T>
where
  F: FnOnce(VpnConnection) -> S,
  S: Future<Output = Result<T, ctl_ipc::vpn::VpnError>>,
{
  let load =
    tauri::async_runtime::spawn_blocking(move || repository.connection(&request.connection_id));
  let connection = if let Some(cancellation) = cancellation {
    tokio::select! {
      () = cancellation.wait() => return Err(coordinator::cancelled()),
      loaded = load => loaded.map_err(task_error)??,
    }
  } else {
    load.await.map_err(task_error)??
  };
  if let Some(cancellation) = cancellation {
    cancellation.check()?;
  }
  let result = start(connection).await.map_err(runtime_error);
  if let Some(cancellation) = cancellation {
    cancellation.check()?;
  }
  result
}

/// Desktop-only metadata from the status channel. Keep the snapshot fields at
/// the top level and the local response identical to the original snapshot.
#[derive(serde::Serialize)]
pub struct VpnStatusResult {
  #[serde(flatten)]
  pub(crate) snapshot: VpnSnapshot,
  #[serde(skip_serializing_if = "Option::is_none")]
  remote_info: Option<ctl_proto::RemoteIdentity>,
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  remote_daemon_stopped: bool,
}

impl VpnStatusResult {
  fn remote(snapshot: VpnSnapshot, identity: ctl_proto::RemoteIdentity) -> Self {
    // A passive gateway check never starts ctld. Only this exact response
    // permits a cold start while the inventory is still unknown.
    let remote_daemon_stopped = snapshot.connections.is_empty()
      && snapshot.supports_multiple
      && matches!(snapshot.discovery_warnings.as_slice(), [warning] if ctl_ipc::vpn::daemon_not_running_warning(warning));
    Self {
      snapshot,
      remote_info: Some(identity),
      remote_daemon_stopped,
    }
  }
}

#[tauri::command]
pub async fn vpn_status(
  target: Option<crate::dto::ConnectionTargetDto>,
) -> CommandResult<VpnStatusResult> {
  if let Some(target) = target {
    let (client, _) = remote::client_for_target(&target, "status").await?;
    let (snapshot, identity) = client
      .list_with_identity()
      .await
      .map_err(remote::runtime_error)?;
    return Ok(VpnStatusResult::remote(snapshot, identity));
  }
  Ok(VpnStatusResult {
    snapshot: client::client().list().await.map_err(runtime_error)?,
    remote_info: None,
    remote_daemon_stopped: false,
  })
}

#[tauri::command]
pub async fn stop_vpn(request: StopVpnRequest) -> CommandResult<VpnActionResult> {
  if let Some(target) = &request.target {
    remote::require_verified_owner(target)?;
    let (client, key) = remote::client_for_target(target, &request.vpn_id).await?;
    return COORDINATORS
      .get(&key)
      .stop(|| async {
        client
          .stop_id(&request.vpn_id)
          .await
          .map(VpnActionResult::remote)
          .map_err(remote::runtime_error)
      })
      .await;
  }
  let coordinator = COORDINATORS.get(&request.vpn_id);
  coordinator
    .stop(|| async {
      client::client()
        .stop_id_with_snapshot(&request.vpn_id)
        .await
        .map(|(status, snapshot)| VpnActionResult { status, snapshot })
        .map_err(runtime_error)
    })
    .await
}

#[tauri::command]
pub async fn open_vpn_sign_in(request: OpenVpnSignInRequest) -> CommandResult<()> {
  if let Some(target) = &request.target {
    remote::require_verified_owner(target)?;
  }
  let snapshot = vpn_status(request.target).await?.snapshot;
  sign_in::open(&snapshot, &request.vpn_id, sign_in::open_browser).await
}

async fn mutation_status() -> CommandResult<VpnSnapshot> {
  Ok(vpn_status(None).await?.snapshot)
}

// Owned adapter for Result::map_err.
#[allow(clippy::needless_pass_by_value)]
fn runtime_error(error: ctl_ipc::vpn::VpnError) -> CommandErrorDto {
  CommandErrorDto::new(error.code(), error.to_string())
}

fn task_error(_: tauri::Error) -> CommandErrorDto {
  CommandErrorDto::new(
    "vpn_storage_unavailable",
    "The VPN settings operation did not complete.",
  )
}
