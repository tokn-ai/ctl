use ctl_client::{CoreError, SshStartupDiagnostic};
use ctmux_client::{AttachmentCommandError, ClientError};
use ctmux_proto::ErrorCode;
use serde::Serialize;

pub type CommandResult<T> = Result<T, CommandErrorDto>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandErrorDto {
  pub code: String,
  pub message: String,
  /// VPN-order index in the attempted runtime route, including the legacy local VPN.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub vpn_route_index: Option<usize>,
}

impl CommandErrorDto {
  pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
    Self {
      code: code.into(),
      message: message.into(),
      vpn_route_index: None,
    }
  }

  #[cfg(any(unix, test))]
  pub fn with_vpn_route_index(mut self, index: usize) -> Self {
    self.vpn_route_index = Some(index);
    self
  }

  pub fn backend(error: impl std::fmt::Display) -> Self {
    Self::new("backend_error", error.to_string())
  }

  pub fn client(error: ClientError) -> Self {
    match error {
      ClientError::Server { code, message } => Self::new(protocol_error_code(&code), message),
      error => Self::backend(error),
    }
  }

  pub fn attachment_command(error: AttachmentCommandError) -> Self {
    match error {
      AttachmentCommandError::Closed => Self::new("attachment_closing", error.to_string()),
      AttachmentCommandError::InputLeaseRequired => {
        Self::new("input_lease_required", error.to_string())
      }
      error => Self::backend(error),
    }
  }

  pub fn transport(error: &CoreError) -> Self {
    match error {
      #[cfg(windows)]
      CoreError::WslAgentRequired => Self::new("wsl_agent_required", error.to_string()),
      #[cfg(windows)]
      CoreError::StartWsl(_) => Self::new("wsl_start_failed", error.to_string()),
      CoreError::AgentNotFound => Self::new("ctl_agent_not_found", error.to_string()),
      CoreError::IdentityUnsupported | CoreError::UnsupportedSshProtocol { .. } => {
        Self::new("ctl_agent_identity_unsupported", error.to_string())
      }
      CoreError::RemoteIdentity(_) => Self::new("invalid_remote_identity", error.to_string()),
      CoreError::BrokerService(source) => match source {
        ctl_client::connection::Error::Daemon { code, message } => Self::new(code, message),
        ctl_client::connection::Error::AuthenticationRequired => {
          Self::new("ssh_authentication_required", error.to_string())
        }
        ctl_client::connection::Error::UnsupportedServiceTransport(_)
        | ctl_client::connection::Error::UnsupportedFileService(_) => {
          Self::new("ctld_protocol_feature_unsupported", error.to_string())
        }
        _ => Self::new("local_connection_failed", error.to_string()),
      },
      CoreError::InvalidSshDestination(_) | CoreError::InvalidSshOption(_) => {
        Self::new("invalid_ssh_destination", error.to_string())
      }
      CoreError::StartSsh(_)
      | CoreError::MissingSshStdin
      | CoreError::MissingSshStdout
      | CoreError::MissingSshStderr => Self::new("ssh_start_failed", error.to_string()),
      CoreError::ReadSshPreface(_) => Self::new("ssh_connection_failed", error.to_string()),
      CoreError::SshStartup(message) => {
        let lower = message.to_lowercase();
        if lower.contains("host key verification")
          || lower.contains("host identification has changed")
        {
          // Host verification precedes authentication and any remote agent.
          return Self::new("ssh_host_key_failed", message);
        }
        match SshStartupDiagnostic::from_stderr(message) {
          SshStartupDiagnostic::Proxy(detail) => return Self::new("ssh_proxy_failed", detail),
          diagnostic @ SshStartupDiagnostic::ProxyClosed => {
            return Self::new("ssh_proxy_closed", diagnostic.to_string());
          }
          SshStartupDiagnostic::Other(_) => {}
        }
        let code = if lower.contains("permission denied") {
          "ssh_authentication_failed"
        } else if lower.contains("--identity") && lower.contains("unexpected argument") {
          "ctl_agent_identity_unsupported"
        } else if lower.contains("ctl-agent")
          && (lower.contains("not found") || lower.contains("no such file"))
        {
          "ctl_agent_not_found"
        } else {
          "ssh_connection_failed"
        };
        Self::new(code, error.to_string())
      }
      CoreError::InvalidSshPreface(_) => Self::new("invalid_ssh_preface", error.to_string()),
      CoreError::WriteSshCommand(_)
      | CoreError::ReadSshCommand(_)
      | CoreError::WaitSshCommand(_)
      | CoreError::SshCommandFailed { .. }
      | CoreError::InvalidSshCommandOutput
      | CoreError::InvalidAgentBundleId(_)
      | CoreError::InvalidComponentBundle(_) => {
        Self::new("remote_agent_install_failed", error.to_string())
      }
      CoreError::InvalidInstallationResponse(_) => {
        Self::new("remote_runtime_inspection_failed", error.to_string())
      }
      CoreError::LocalIpc(_) | CoreError::LocalTask(_) | CoreError::LocalConnection(_) => {
        Self::new("local_connection_failed", error.to_string())
      }
    }
  }
}

pub fn protocol_error_code(code: &ErrorCode) -> &'static str {
  match code {
    ErrorCode::InvalidRequest => "invalid_request",
    ErrorCode::InvalidSessionName => "invalid_session_name",
    ErrorCode::ProtocolVersionMismatch => "protocol_version_mismatch",
    ErrorCode::SequenceAhead => "sequence_ahead",
    ErrorCode::SessionAlreadyExists => "session_already_exists",
    ErrorCode::SessionNotFound => "session_not_found",
    ErrorCode::AttachmentResumeRejected => "attachment_resume_rejected",
    ErrorCode::InputLeaseRequired => "input_lease_required",
    ErrorCode::InputLeaseHeld => "input_lease_held",
    ErrorCode::LayoutLeaseRequired => "layout_lease_required",
    ErrorCode::Internal => "internal",
  }
}

impl From<ctl_client::hosts::HostError> for CommandErrorDto {
  fn from(error: ctl_client::hosts::HostError) -> Self {
    Self::new(error.code, error.message)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ordinary_errors_keep_their_original_serialized_shape() {
    let error = CommandErrorDto::new("ssh_authentication_required", "Authenticate this host.");
    assert_eq!(
      serde_json::to_value(error).unwrap(),
      serde_json::json!({
        "code": "ssh_authentication_required", "message": "Authenticate this host.",
      })
    );
  }

  #[test]
  fn only_closed_controller_commands_report_attachment_closing() {
    assert_eq!(
      CommandErrorDto::attachment_command(AttachmentCommandError::Closed).code,
      "attachment_closing"
    );
    assert_eq!(
      CommandErrorDto::attachment_command(AttachmentCommandError::InputLeaseRequired).code,
      "input_lease_required"
    );
  }

  #[test]
  fn recovery_indices_survive_cloning_and_use_the_vpn_order_field() {
    let error = CommandErrorDto::new(
      "remote_vpn_components_update_required",
      "Update the VPN's SSH host.",
    )
    .with_vpn_route_index(2);
    assert_eq!(error.clone(), error);
    assert_eq!(
      serde_json::to_value(error).unwrap(),
      serde_json::json!({
        "code": "remote_vpn_components_update_required", "message": "Update the VPN's SSH host.", "vpn_route_index": 2,
      })
    );
  }

  #[test]
  fn old_agents_offer_an_update_without_masking_authentication_failures() {
    let error = CommandErrorDto::transport(&CoreError::SshStartup(
      "error: unexpected argument '--identity' found\nUsage: ctl-agent connect [OPTIONS]".into(),
    ));
    assert_eq!(error.code, "ctl_agent_identity_unsupported");
    let error = CommandErrorDto::transport(&CoreError::UnsupportedSshProtocol {
      marker: "ctl-ssh-v2".into(),
    });
    assert_eq!(error.code, "ctl_agent_identity_unsupported");
    assert!(error.message.contains("ctl-ssh-v2"));
    assert!(error.message.contains("update the remote components"));
    let error = CommandErrorDto::transport(&CoreError::SshStartup(
      "Permission denied (publickey).".into(),
    ));
    assert_eq!(error.code, "ssh_authentication_failed");
  }

  #[test]
  fn proxy_diagnostics_preserve_specific_failures_and_identify_unexplained_closures() {
    let failure = |details: &str| {
      CommandErrorDto::transport(&CoreError::SshStartup(format!(
        "{details}\r\nConnection closed by UNKNOWN port 65535"
      )))
    };
    let error = failure("ctld: SSH proxy: The SSH host is unreachable through the proxy.");
    assert_eq!(error.code, "ssh_proxy_failed");
    assert_eq!(
      error.message,
      "The SSH host is unreachable through the proxy."
    );
    assert_eq!(failure("").code, "ssh_proxy_closed");
    assert_eq!(
      failure("kex_exchange_identification: Connection closed by remote host").code,
      "ssh_proxy_closed"
    );
    assert_eq!(
      failure("Host key verification failed.").code,
      "ssh_host_key_failed"
    );
    assert_eq!(
      failure(
        "Permission denied (publickey).\r\nctld: SSH proxy: The proxy closed the connection."
      )
      .code,
      "ssh_authentication_failed"
    );
    assert!(
      failure("Could not resolve hostname jump")
        .message
        .contains("resolve hostname jump")
    );
  }

  #[test]
  fn structured_missing_agent_error_offers_installation() {
    let error = CommandErrorDto::transport(&CoreError::AgentNotFound);

    assert_eq!(error.code, "ctl_agent_not_found");
  }

  #[test]
  fn broker_service_errors_preserve_install_update_and_retry_codes() {
    for code in [
      "ctl_agent_not_found",
      "ctl_agent_update_required",
      "ssh_service_capacity",
      "ssh_transport_failed",
    ] {
      let error = CommandErrorDto::transport(&CoreError::BrokerService(
        ctl_client::connection::Error::Daemon {
          code: code.into(),
          message: "Remote service unavailable".into(),
        },
      ));
      assert_eq!(error.code, code);
      assert_eq!(error.message, "Remote service unavailable");
    }
  }

  #[test]
  fn client_server_errors_preserve_the_protocol_code() {
    let error = CommandErrorDto::client(ClientError::Server {
      code: ErrorCode::SessionNotFound,
      message: "already gone".into(),
    });

    assert_eq!(error.code, "session_not_found");
    assert_eq!(error.message, "already gone");
  }
}
