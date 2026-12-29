//! VPN profiles execute under a verified Linux agent account.

use ctl_ipc::{SshTarget, VpnStatus};

use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};

use super::{COORDINATORS, Repository, task_error};

/// Explicit controls must bind the action to the gateway account that was checked.
/// An initial read-only status request can discover this identity.
pub(super) fn require_verified_owner(target: &ConnectionTargetDto) -> CommandResult<()> {
  if let Some(identity) = target.agent_identity()
    && !identity.remote_id.trim().is_empty()
  {
    return Ok(());
  }
  Err(CommandErrorDto::new(
    "remote_vpn_owner_unverified",
    "Check VPN status on the selected host to verify its identity before continuing.",
  ))
}

pub(super) fn coordinator_key(
  owner: &SshTarget,
  expected_remote_id: Option<&str>,
  connection_id: &str,
) -> CommandResult<String> {
  let mut owner = owner.clone();
  owner.normalize_master_policy();
  serde_json::to_string(&("remote_vpn", owner, expected_remote_id, connection_id))
    .map_err(CommandErrorDto::backend)
}

pub(super) async fn client_for_target(
  target: &ConnectionTargetDto,
  connection_id: &str,
) -> CommandResult<(ctl_ipc::remote_vpn::Client, String)> {
  let expected_remote_id = target
    .agent_identity()
    .map(|identity| identity.remote_id.clone());
  #[cfg(windows)]
  if target.is_wsl() {
    let key = serde_json::to_string(&("local-wsl", &expected_remote_id, connection_id))
      .map_err(CommandErrorDto::backend)?;
    return Ok((
      ctl_ipc::remote_vpn::Client::local_wsl(expected_remote_id),
      key,
    ));
  }
  if target.remote_platform() == ctl_client::RemotePlatform::Windows {
    return Err(CommandErrorDto::new(
      "remote_vpn_unsupported",
      "Manage VPNs on the Windows host.",
    ));
  }
  let owner = target.to_ssh_target()?;
  let key = coordinator_key(&owner, expected_remote_id.as_deref(), connection_id)?;
  let control_path = crate::ssh_auth::existing_master(target).await?;
  Ok((
    ctl_ipc::remote_vpn::Client::new(owner, expected_remote_id).with_control_path(control_path),
    key,
  ))
}

pub(super) async fn connect_saved(
  repository: Repository,
  connection_id: String,
  key: String,
  client: ctl_ipc::remote_vpn::Client,
) -> CommandResult<VpnStatus> {
  COORDINATORS
    .get(&key)
    .connect(|cancellation| async move {
      let load =
        tauri::async_runtime::spawn_blocking(move || repository.connection(&connection_id));
      let connection = tokio::select! {
        () = cancellation.wait() => return Err(super::coordinator::cancelled()),
        loaded = load => loaded.map_err(task_error)??,
      };
      cancellation.check()?;
      let status = client
        .start_connection(connection)
        .await
        .map_err(runtime_error)?;
      cancellation.check()?;
      super::require_start_lease(&status)?;
      Ok(status)
    })
    .await
}

#[cfg(any(unix, test))]
pub(super) fn require_connected(status: &VpnStatus) -> CommandResult<()> {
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
      "remote_vpn_sign_in_required",
      "Sign in to the VPN on the SSH gateway, then retry the connection.",
    ));
  }
  Err(CommandErrorDto::new(
    "remote_vpn_not_connected",
    "The VPN on the SSH gateway is not connected. Check its status in the connection route, complete any device approval, then reconnect the host.",
  ))
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn runtime_error(error: ctl_ipc::remote_vpn::Error) -> CommandErrorDto {
  match error {
    #[cfg(windows)]
    ctl_ipc::remote_vpn::Error::WslAgentRequired => {
      CommandErrorDto::new("wsl_agent_required", ctl_ipc::wsl::AGENT_REQUIRED)
    }
    ctl_ipc::remote_vpn::Error::Remote { code, message } => CommandErrorDto::new(code, message),
    ctl_ipc::remote_vpn::Error::IdentityMismatch => CommandErrorDto::new(
      "remote_identity_mismatch",
      "The selected host's identity changed. Check VPN status again before continuing.",
    ),
    ctl_ipc::remote_vpn::Error::UnsupportedAgent
    | ctl_ipc::remote_vpn::Error::UnsupportedProtocol => CommandErrorDto::new(
      "remote_vpn_components_update_required",
      "The SSH host that runs this VPN needs updated remote components. Update that host, then retry the connection.",
    ),
    error => CommandErrorDto::new("remote_vpn_failed", error.to_string()),
  }
}

#[cfg(any(unix, test))]
pub(super) fn route_error(
  mut error: CommandErrorDto,
  vpn_route_index: usize,
  owner_destination: Option<&str>,
) -> CommandErrorDto {
  if error.code == "remote_vpn_sign_in_required" && owner_destination.is_some() {
    return error.with_vpn_route_index(vpn_route_index);
  }
  if error.code == "remote_vpn_components_update_required"
    && let Some(owner) = owner_destination
  {
    error.message = format!(
      "The SSH host {owner} that runs this VPN needs updated remote components. Update that host, then retry the connection."
    );
    error = error.with_vpn_route_index(vpn_route_index);
  }
  error
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::vpn::{
    ConnectVpnRequest, OpenVpnSignInRequest, StopVpnRequest, VpnStatusResult, open_vpn_sign_in,
    stop_vpn,
  };
  use serde_json::json;

  #[cfg(windows)]
  #[tokio::test]
  async fn wsl_vpn_requires_a_checked_account_and_distinguishes_distro_changes() {
    let mut target = ConnectionTargetDto::LocalWsl { remote_info: None };
    assert_eq!(
      require_verified_owner(&target).unwrap_err().code,
      "remote_vpn_owner_unverified"
    );
    let (_, unchecked) = client_for_target(&target, "office").await.unwrap();
    target = serde_json::from_value(json!({
      "kind": "local_wsl", "host_id": "local-wsl",
      "remote_info": { "remote_id": "linux-user", "agent_version": "0.2.0" },
    }))
    .unwrap();
    require_verified_owner(&target).unwrap();
    assert!(target.verify_remote_id("other-distribution").is_err());
    let (_, checked) = client_for_target(&target, "office").await.unwrap();
    assert_ne!(checked, unchecked);
    assert_eq!(
      runtime_error(ctl_ipc::remote_vpn::Error::WslAgentRequired).code,
      "wsl_agent_required"
    );
  }

  #[test]
  fn only_remote_status_adds_the_checked_account_to_the_flat_snapshot() {
    let snapshot = ctl_ipc::VpnSnapshot::default();
    let mut expected = serde_json::to_value(&snapshot).unwrap();
    let result = VpnStatusResult {
      snapshot,
      remote_info: None,
      remote_daemon_stopped: false,
    };
    assert_eq!(serde_json::to_value(&result).unwrap(), expected);
    let identity = json!({
      "remote_id": "a060a4f4-2225-4d3c-8c8b-c9c8c2b3bc69", "agent_version": "0.1.0",
      "ctmux_restart_supported": false,
    });
    let target = serde_json::from_value(json!({
      "kind": "ssh", "destination": "edge.test", "remote_info": identity,
    }))
    .unwrap();
    require_verified_owner(&target).unwrap();
    let result = VpnStatusResult::remote(
      result.snapshot,
      serde_json::from_value(identity.clone()).unwrap(),
    );
    expected["remote_info"] = identity;
    assert_eq!(serde_json::to_value(&result).unwrap(), expected);
  }

  #[test]
  fn only_an_absent_gateway_daemon_allows_a_start_without_inventory() {
    let identity: ctl_proto::RemoteIdentity = serde_json::from_value(json!({
      "remote_id": "a060a4f4-2225-4d3c-8c8b-c9c8c2b3bc69", "agent_version": "0.1.0",
    }))
    .unwrap();
    let mut snapshot = ctl_ipc::VpnSnapshot {
      discovery_warnings: vec![ctl_ipc::vpn::DAEMON_NOT_RUNNING_WARNING.to_owned()],
      ..ctl_ipc::VpnSnapshot::default()
    };
    let checked =
      |snapshot| serde_json::to_value(VpnStatusResult::remote(snapshot, identity.clone())).unwrap();
    assert_eq!(checked(snapshot.clone())["remote_daemon_stopped"], true);
    snapshot.discovery_warnings.push("Inspection failed".into());
    assert!(
      checked(snapshot.clone())
        .get("remote_daemon_stopped")
        .is_none()
    );
    snapshot.discovery_warnings.pop();
    snapshot.connections.push(VpnStatus::default());
    assert!(checked(snapshot).get("remote_daemon_stopped").is_none());
  }

  #[tokio::test]
  async fn explicit_actions_reject_unverified_gateways_before_ssh_or_profile_access() {
    for remote_info in [
      serde_json::Value::Null,
      json!({ "remote_id": "  ", "agent_version": "0.1.0" }),
    ] {
      let owner: ConnectionTargetDto = serde_json::from_value(json!({
        "kind": "ssh", "destination": "edge.test", "remote_info": remote_info,
      }))
      .unwrap();
      let repository = Repository::new(
        std::env::temp_dir().join("unused-profiles.json"),
        std::env::temp_dir().join("unused-hosts.json"),
      );
      let connect = crate::vpn::connect_saved(
        repository,
        ConnectVpnRequest {
          target: Some(owner.clone()),
          connection_id: "office".into(),
        },
      )
      .await;
      let stop = stop_vpn(StopVpnRequest {
        target: Some(owner.clone()),
        vpn_id: "office".into(),
      })
      .await;
      let sign_in = open_vpn_sign_in(OpenVpnSignInRequest {
        target: Some(owner),
        vpn_id: "office".into(),
      })
      .await;
      for error in [connect.err(), stop.err(), sign_in.err()] {
        assert_eq!(error.unwrap().code, "remote_vpn_owner_unverified");
      }
    }
  }

  #[test]
  fn remote_coordination_is_scoped_to_owner_route_and_identity() {
    let target = ConnectionTargetDto::ssh("jump-one")
      .to_ssh_target()
      .unwrap();
    let other = ConnectionTargetDto::ssh("jump-two")
      .to_ssh_target()
      .unwrap();
    let key = coordinator_key(&target, Some("account-one"), "work").unwrap();
    assert_ne!(key, "work");
    assert_eq!(
      key,
      coordinator_key(&target, Some("account-one"), "work").unwrap()
    );
    assert_ne!(
      key,
      coordinator_key(&other, Some("account-one"), "work").unwrap()
    );
    assert_ne!(
      key,
      coordinator_key(&target, Some("account-two"), "work").unwrap()
    );
    let mut explicit_default = target.clone();
    explicit_default.use_ssh_config_master = Some(false);
    assert_eq!(
      key,
      coordinator_key(&explicit_default, Some("account-one"), "work").unwrap()
    );
  }

  #[test]
  fn remote_errors_preserve_actionable_codes() {
    let error = runtime_error(ctl_ipc::remote_vpn::Error::Remote {
      code: "vpn_settings_changed".into(),
      message: "Disconnect before changing settings.".into(),
    });
    assert_eq!(error.code, "vpn_settings_changed");
    assert_eq!(error.message, "Disconnect before changing settings.");
    assert_eq!(
      runtime_error(ctl_ipc::remote_vpn::Error::IdentityMismatch).code,
      "remote_identity_mismatch"
    );
  }

  #[test]
  fn only_typed_capability_failures_request_a_component_update() {
    for error in [
      ctl_ipc::remote_vpn::Error::UnsupportedAgent,
      ctl_ipc::remote_vpn::Error::UnsupportedProtocol,
    ] {
      let error = runtime_error(error);
      assert_eq!(error.code, "remote_vpn_components_update_required");
      assert_eq!(error.vpn_route_index, None);
    }
    for error in [
      ctl_ipc::remote_vpn::Error::SshFailed,
      ctl_ipc::remote_vpn::Error::Timeout,
      ctl_ipc::remote_vpn::Error::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "SSH permission denied",
      )),
      ctl_ipc::remote_vpn::Error::UnexpectedResponse,
    ] {
      let error = runtime_error(error);
      assert_eq!(error.code, "remote_vpn_failed");
      assert_eq!(error.vpn_route_index, None);
    }
    assert_eq!(
      runtime_error(ctl_ipc::remote_vpn::Error::IdentityMismatch).code,
      "remote_identity_mismatch"
    );
  }

  #[test]
  fn repair_context_identifies_the_vpn_order_and_its_execution_owner() {
    let error = route_error(
      runtime_error(ctl_ipc::remote_vpn::Error::UnsupportedAgent),
      2,
      Some("jump-b"),
    );
    assert_eq!(error.vpn_route_index, Some(2));
    assert!(error.message.contains("SSH host jump-b"));
    let identity = runtime_error(ctl_ipc::remote_vpn::Error::IdentityMismatch);
    assert_eq!(route_error(identity.clone(), 2, Some("jump-b")), identity);
    let missing = CommandErrorDto::new("vpn_connection_not_found", "Profile missing.");
    assert_eq!(route_error(missing.clone(), 2, Some("jump-b")), missing);
    let unsupported = runtime_error(ctl_ipc::remote_vpn::Error::UnsupportedAgent);
    assert_eq!(route_error(unsupported.clone(), 0, None), unsupported);
  }

  #[test]
  fn remote_login_errors_identify_the_owner_without_exposing_the_login_url() {
    let mut status = VpnStatus {
      provider: ctl_ipc::VpnProvider::Tailscale,
      state: ctl_ipc::VpnState::Starting,
      auth_url: Some("https://login.tailscale.com/a/testToken123".into()),
      ..VpnStatus::default()
    };
    let error = require_connected(&status).unwrap_err();
    assert_eq!(error.code, "remote_vpn_sign_in_required");
    assert!(!error.message.contains("testToken123"));
    assert_eq!(route_error(error, 1, Some("jump")).vpn_route_index, Some(1));
    status.status_unavailable = true;
    assert_eq!(
      require_connected(&status).unwrap_err().code,
      "remote_vpn_not_connected"
    );
    status.status_unavailable = false;
    status.auth_url = Some("https://untrusted.example.test/sign-in".into());
    let error = require_connected(&status).unwrap_err();
    assert_eq!(error.code, "remote_vpn_not_connected");
    assert!(!error.message.contains("untrusted.example.test"));
  }
}
