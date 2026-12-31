use std::path::PathBuf;

use ctl_client::hosts::vpn_profiles::{Error as ProfileError, LockedProfiles, require_stopped};
use ctl_ipc::{VpnConnection, VpnProvider, VpnSettings, VpnSnapshot};
use zeroize::Zeroizing;

use super::{
  DeleteVpnConnectionRequest, SaveVpnConnectionRequest, VpnConnectionsSnapshot, VpnSettingsInput,
};
use crate::error::{CommandErrorDto, CommandResult};

impl From<&LockedProfiles<'_>> for VpnConnectionsSnapshot {
  fn from(current: &LockedProfiles<'_>) -> Self {
    Self {
      revision: current.revision().map(str::to_owned),
      connections: current.connections().iter().map(Into::into).collect(),
    }
  }
}

impl From<ProfileError> for CommandErrorDto {
  fn from(failure: ProfileError) -> Self {
    let code = match failure {
      ProfileError::Validation(error) => return error.into(),
      ProfileError::UnsafeFile | ProfileError::UnsafeDirectory => "vpn_storage_permissions",
      ProfileError::DuplicateName => "vpn_duplicate_name",
      ProfileError::DuplicateId | ProfileError::RemovalConflict => "vpn_connections_conflict",
      ProfileError::ProviderChanged => "vpn_connection_provider_changed",
      ProfileError::InventoryUnavailable => "vpn_discovery_incomplete",
      ProfileError::Active(_) => "vpn_connection_active",
      ProfileError::InUse { .. } => "vpn_connection_in_use",
      ProfileError::HostsUnavailable => "vpn_hosts_unavailable",
      ProfileError::HomeUnavailable | ProfileError::Protection => "vpn_storage_unavailable",
      ProfileError::Unreadable | ProfileError::EncodingFailed | ProfileError::WriteFailed => {
        "vpn_storage_io"
      }
      _ => "vpn_connections_invalid",
    };
    Self::new(code, failure.to_string())
  }
}

#[derive(Clone)]
pub(super) struct Repository {
  profiles: PathBuf,
  hosts: PathBuf,
}

impl Repository {
  pub(super) fn new(profiles: PathBuf, hosts: PathBuf) -> Self {
    Self { profiles, hosts }
  }

  pub(super) fn load(&self) -> CommandResult<VpnConnectionsSnapshot> {
    Ok((&LockedProfiles::load(&self.profiles)?).into())
  }

  pub(super) fn connection(&self, connection_id: &str) -> CommandResult<VpnConnection> {
    LockedProfiles::load(&self.profiles)?
      .find(connection_id)
      .cloned()
      .ok_or_else(not_found)
  }

  pub(super) fn contains(&self, connection_id: &str) -> CommandResult<bool> {
    Ok(
      LockedProfiles::open(&self.profiles)?
        .find(connection_id)
        .is_some(),
    )
  }

  /// Only enrollment may create an already-connected profile.
  pub(super) fn save_enrollment(
    &self,
    expected_revision: Option<&str>,
    connection: VpnConnection,
  ) -> CommandResult<VpnConnectionsSnapshot> {
    if connection.provider() != VpnProvider::Tailscale {
      return Err(invalid("Only Tailscale supports browser enrollment."));
    }
    connection.validate().map_err(invalid)?;
    let current = LockedProfiles::open(&self.profiles)?;
    if let Some(existing) = current.find(&connection.connection_id) {
      // A retry after a successful write must not overwrite later edits.
      return if existing == &connection {
        Ok((&current).into())
      } else {
        Err(error(
          "vpn_connections_conflict",
          "This connection changed on disk. Reload before saving.",
        ))
      };
    }
    check_revision(current.revision(), expected_revision)?;
    Ok((&current.append(connection)?).into())
  }

  pub(super) fn create(
    &self,
    request: SaveVpnConnectionRequest,
  ) -> CommandResult<VpnConnectionsSnapshot> {
    if request.connection.connection_id.is_some() {
      return Err(invalid("A new VPN must use a fresh connection ID."));
    }
    if matches!(
      request.connection.settings,
      VpnSettingsInput::Tailscale { .. }
    ) {
      return Err(error(
        "vpn_sign_in_required",
        "Sign in to Tailscale before saving.",
      ));
    }
    let current = LockedProfiles::open(&self.profiles)?;
    check_revision(current.revision(), request.expected_revision.as_deref())?;
    let settings = settings(request.connection.settings, None)?;
    let connection = VpnConnection {
      connection_id: uuid::Uuid::new_v4().to_string(),
      name: request.connection.name,
      settings,
    };
    connection.validate().map_err(invalid)?;
    Ok((&current.append(connection)?).into())
  }

  #[cfg(test)]
  pub(super) fn save(
    &self,
    request: SaveVpnConnectionRequest,
  ) -> CommandResult<VpnConnectionsSnapshot> {
    self.save_with_status(request, &VpnSnapshot::default())
  }

  pub(super) fn save_with_status(
    &self,
    request: SaveVpnConnectionRequest,
    status: &VpnSnapshot,
  ) -> CommandResult<VpnConnectionsSnapshot> {
    let input = request.connection;
    let id = input
      .connection_id
      .ok_or_else(|| invalid("Missing VPN connection ID."))?;
    let current = LockedProfiles::open(&self.profiles)?;
    check_revision(current.revision(), request.expected_revision.as_deref())?;
    // A supplied ID always means an edit. Recreating a deleted ID could
    // reattach a previous Tailscale identity without a fresh enrollment.
    let existing = current.find(&id).ok_or_else(not_found)?;
    require_stopped(existing, status)?;
    let settings = settings(input.settings, Some(&existing.settings))?;
    let connection = VpnConnection {
      connection_id: id,
      name: input.name,
      settings,
    };
    connection.validate().map_err(invalid)?;
    Ok((&current.replace(connection)?).into())
  }

  pub(super) fn delete(
    &self,
    request: &DeleteVpnConnectionRequest,
    status: &VpnSnapshot,
  ) -> CommandResult<VpnConnectionsSnapshot> {
    let current = LockedProfiles::open(&self.profiles)?;
    check_revision(current.revision(), request.expected_revision.as_deref())?;
    let selected = current.find(&request.connection_id).ok_or_else(not_found)?;
    require_stopped(selected, status)?;
    Ok((&current.delete(&self.hosts, &request.connection_id)?).into())
  }
}

fn settings(input: VpnSettingsInput, existing: Option<&VpnSettings>) -> CommandResult<VpnSettings> {
  Ok(match input {
    VpnSettingsInput::Openconnect {
      url,
      username,
      password,
      auth_method,
      target_ip,
    } => {
      let password = password
        .or_else(|| match existing {
          Some(VpnSettings::Openconnect { password, .. }) => Some(password.clone()),
          _ => None,
        })
        .ok_or_else(|| invalid("A new OpenConnect connection requires a password."))?;
      VpnSettings::Openconnect {
        url,
        username,
        password,
        auth_method,
        target_ip,
      }
    }
    VpnSettingsInput::Tailscale {
      hostname,
      accept_routes,
    } => VpnSettings::Tailscale {
      hostname,
      accept_routes,
    },
    VpnSettingsInput::Openvpn {
      config,
      replace_credentials,
      username,
      password,
    } => openvpn_settings(config, replace_credentials, username, password, existing)?,
  })
}

fn openvpn_settings(
  config: Option<Zeroizing<String>>,
  replace_credentials: bool,
  username: Option<String>,
  password: Option<Zeroizing<String>>,
  existing: Option<&VpnSettings>,
) -> CommandResult<VpnSettings> {
  let (saved_config, saved_username, saved_password) = match existing {
    Some(VpnSettings::Openvpn {
      config,
      username,
      password,
    }) => (Some(config), username.as_ref(), password.as_ref()),
    _ => (None, None, None),
  };
  let config = config
    .or_else(|| saved_config.cloned())
    .ok_or_else(|| invalid("Choose an OpenVPN configuration file."))?;
  let (username, password) = if replace_credentials || existing.is_none() {
    (username, password)
  } else {
    (saved_username.cloned(), saved_password.cloned())
  };
  Ok(VpnSettings::Openvpn {
    config,
    username,
    password,
  })
}

fn check_revision(current: Option<&str>, expected: Option<&str>) -> CommandResult<()> {
  if current != expected {
    return Err(error(
      "vpn_connections_conflict",
      "VPN connections changed on disk. Reload them before saving.",
    ));
  }
  Ok(())
}

fn not_found() -> CommandErrorDto {
  error(
    "vpn_connection_not_found",
    "The saved VPN connection no longer exists.",
  )
}

fn invalid(message: impl Into<String>) -> CommandErrorDto {
  error("vpn_connections_invalid", message)
}

fn error(code: &str, message: impl Into<String>) -> CommandErrorDto {
  CommandErrorDto::new(code, message)
}
