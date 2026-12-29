use super::HostError;
use serde::{Deserialize, Serialize};

/// Explicit endpoint identity carried by every operation that opens a stream.
///
/// The SSH value is an OpenSSH destination or configured host alias. Optional
/// app-local settings are passed as fixed SSH arguments; arbitrary options,
/// remote commands, credentials, and forwarding configuration remain absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshGatewayModeDto {
  Automatic,
  NativeOnly,
  AgentRelayOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum SshGatewayRouteStepDto {
  Gateway {
    gateway_id: String,
    mode: SshGatewayModeDto,
  },
  Host {
    host_id: String,
    method_id: String,
    mode: SshGatewayModeDto,
  },
  Vpn {
    vpn_connection_id: String,
  },
}

impl SshGatewayRouteStepDto {
  #[must_use]
  pub fn gateway_id(&self) -> Option<&str> {
    match self {
      Self::Gateway { gateway_id, .. } => Some(gateway_id),
      Self::Host { .. } | Self::Vpn { .. } => None,
    }
  }

  #[must_use]
  pub fn vpn_connection_id(&self) -> Option<&str> {
    match self {
      Self::Vpn { vpn_connection_id } => Some(vpn_connection_id),
      Self::Gateway { .. } | Self::Host { .. } => None,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshGatewayDto {
  #[serde(default)]
  pub kind: ctl_ipc::GatewayKind,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub vpn_connection_id: Option<String>,
  pub gateway_id: String,
  pub name: String,
  pub destination: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub hostname: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub user: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub port: Option<u16>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub identity_file: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub remote_info: Option<ctl_proto::RemoteIdentity>,
  pub mode: SshGatewayModeDto,
}

fn ssh_gateways_empty(gateways: &[SshGatewayDto]) -> bool {
  gateways.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConnectionTargetDto {
  Local,
  /// The default WSL distribution, entered directly through Windows.
  #[cfg(windows)]
  LocalWsl {
    /// Present only for actions pinned to a previous Linux agent observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_info: Option<Box<ctl_proto::RemoteIdentity>>,
  },
  Ssh {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_info: Option<Box<ctl_proto::RemoteIdentity>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_platform: Option<crate::RemotePlatform>,
    destination: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh_config_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    use_ssh_config_master: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gateway_route: Vec<SshGatewayRouteStepDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vpn_connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "ssh_gateways_empty")]
    gateways: Box<[SshGatewayDto]>,
  },
}

impl ConnectionTargetDto {
  #[must_use]
  pub fn is_wsl(&self) -> bool {
    #[cfg(windows)]
    return matches!(self, Self::LocalWsl { .. });
    #[cfg(not(windows))]
    false
  }

  /// An explicitly verified agent account, independent of the launch transport.
  #[must_use]
  pub fn agent_identity(&self) -> Option<&ctl_proto::RemoteIdentity> {
    match self {
      Self::Local => None,
      #[cfg(windows)]
      Self::LocalWsl { remote_info } => remote_info.as_deref(),
      Self::Ssh { remote_info, .. } => remote_info.as_deref(),
    }
  }

  /// Confirm that the agent channel reaches the pinned account environment.
  ///
  /// # Errors
  /// Returns an error if the remote identity differs from the saved identity.
  pub fn verify_remote_identity(
    &self,
    identity: &ctl_proto::RemoteIdentity,
  ) -> Result<(), HostError> {
    self.verify_remote_id(&identity.remote_id)
  }

  /// Confirm a validated account ID without requiring agent build metadata.
  ///
  /// # Errors
  /// Returns an error if the account differs from the saved identity.
  pub fn verify_remote_id(&self, remote_id: &str) -> Result<(), HostError> {
    if let Some(expected) = self.agent_identity()
      && expected.remote_id != remote_id
    {
      return Err(HostError::new(
        "remote_identity_mismatch",
        "This address now connects to a different remote environment. Add it as a separate host to keep the saved sessions intact.",
      ));
    }
    Ok(())
  }

  #[must_use]
  pub fn ssh(destination: impl Into<String>) -> Self {
    Self::Ssh {
      remote_info: None,
      remote_platform: None,
      destination: destination.into(),
      ssh_config_alias: None,
      use_ssh_config_master: None,
      hostname: None,
      user: None,
      port: None,
      identity_file: None,
      gateway_route: Vec::new(),
      vpn_connection_id: None,
      gateways: Box::default(),
    }
  }

  /// The server's command-shell convention. Unspecified SSH hosts use Unix.
  #[must_use]
  pub fn remote_platform(&self) -> crate::RemotePlatform {
    match self {
      Self::Ssh {
        remote_platform, ..
      } => remote_platform.unwrap_or_default(),
      Self::Local => crate::RemotePlatform::default(),
      #[cfg(windows)]
      Self::LocalWsl { .. } => crate::RemotePlatform::Unix,
    }
  }
}
