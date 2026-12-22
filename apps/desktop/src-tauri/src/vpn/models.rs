use ctl_ipc::{VpnConnection, VpnSettings, openvpn_profile};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VpnConnectionSummary {
  pub(super) connection_id: String,
  pub(super) name: String,
  #[serde(flatten)]
  pub(super) settings: VpnSettingsSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub(super) enum VpnSettingsSummary {
  Openconnect {
    url: String,
    username: String,
    has_password: bool,
    auth_method: Option<String>,
    target_ip: Option<String>,
  },
  Tailscale {
    hostname: Option<String>,
    accept_routes: bool,
  },
  Openvpn {
    has_credentials: bool,
    credential_mode: Option<openvpn_profile::CredentialMode>,
  },
}

impl From<&VpnConnection> for VpnConnectionSummary {
  fn from(connection: &VpnConnection) -> Self {
    let settings = match &connection.settings {
      VpnSettings::Openconnect {
        url,
        username,
        password,
        auth_method,
        target_ip,
      } => VpnSettingsSummary::Openconnect {
        url: url.clone(),
        username: username.clone(),
        has_password: !password.is_empty(),
        auth_method: auth_method.clone(),
        target_ip: target_ip.clone(),
      },
      VpnSettings::Tailscale {
        hostname,
        accept_routes,
      } => VpnSettingsSummary::Tailscale {
        hostname: hostname.clone(),
        accept_routes: *accept_routes,
      },
      VpnSettings::Openvpn {
        config, username, ..
      } => VpnSettingsSummary::Openvpn {
        has_credentials: username.is_some(),
        // The editor must know which fields to offer without reading the file or its secrets.
        credential_mode: openvpn_profile::credential_mode(config).ok(),
      },
    };
    Self {
      connection_id: connection.connection_id.clone(),
      name: connection.name.clone(),
      settings,
    }
  }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct VpnConnectionsSnapshot {
  pub(super) revision: Option<String>,
  pub(super) connections: Vec<VpnConnectionSummary>,
}

// Secret-bearing types deliberately do not implement Debug or Serialize.
pub struct VpnConnectionInput {
  /// A missing ID requests a fresh native allocation, never an upsert.
  pub(super) connection_id: Option<String>,
  pub(super) name: String,
  pub(super) settings: VpnSettingsInput,
}

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum VpnSettingsInput {
  Openconnect {
    url: String,
    username: String,
    password: Option<Zeroizing<String>>,
    auth_method: Option<String>,
    target_ip: Option<String>,
  },
  Tailscale {
    hostname: Option<String>,
    #[serde(default)]
    accept_routes: bool,
  },
  Openvpn {
    config: Option<Zeroizing<String>>,
    #[serde(default)]
    replace_credentials: bool,
    username: Option<String>,
    password: Option<Zeroizing<String>>,
  },
}

impl<'de> Deserialize<'de> for VpnConnectionInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    #[derive(Deserialize)]
    struct Tagged {
      connection_id: Option<String>,
      name: String,
      #[serde(flatten)]
      settings: VpnSettingsInput,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Legacy {
      connection_id: String,
      name: String,
      url: String,
      username: String,
      password: Option<Zeroizing<String>>,
      auth_method: Option<String>,
      target_ip: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
      Tagged(Tagged),
      Legacy(Legacy),
    }
    match Wire::deserialize(deserializer)? {
      Wire::Tagged(value) => Ok(Self {
        connection_id: value.connection_id,
        name: value.name,
        settings: value.settings,
      }),
      Wire::Legacy(value) => Ok(Self {
        connection_id: Some(value.connection_id),
        name: value.name,
        settings: VpnSettingsInput::Openconnect {
          url: value.url,
          username: value.username,
          password: value.password,
          auth_method: value.auth_method,
          target_ip: value.target_ip,
        },
      }),
    }
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveVpnConnectionRequest {
  pub(super) expected_revision: Option<String>,
  pub(super) connection: VpnConnectionInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteVpnConnectionRequest {
  pub(super) expected_revision: Option<String>,
  pub(super) connection_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectVpnRequest {
  pub(super) connection_id: String,
  pub(super) target: Option<crate::dto::ConnectionTargetDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopVpnRequest {
  pub(super) vpn_id: String,
  pub(super) target: Option<crate::dto::ConnectionTargetDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenVpnSignInRequest {
  pub(super) vpn_id: String,
  pub(super) target: Option<crate::dto::ConnectionTargetDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeginVpnEnrollmentRequest {
  pub(super) name: String,
  pub(super) hostname: Option<String>,
  pub(super) accept_routes: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VpnEnrollmentRequest {
  pub(super) enrollment_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveVpnEnrollmentRequest {
  pub(super) enrollment_id: String,
  pub(super) expected_revision: Option<String>,
  pub(super) name: Option<String>,
}

/// Reuse the inventory checked at adoption so the newly saved profile is live
/// immediately, even when the sidebar last observed it before sign-in.
#[derive(Debug, serde::Serialize)]
pub struct VpnEnrollmentSaveResult {
  #[serde(flatten)]
  pub(super) profiles: VpnConnectionsSnapshot,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(super) snapshot: Option<ctl_ipc::VpnSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VpnEnrollmentSnapshot {
  pub(super) enrollment_id: String,
  pub(super) connection_id: String,
  pub(super) status: ctl_ipc::VpnStatus,
  pub(super) error: Option<crate::error::CommandErrorDto>,
}
