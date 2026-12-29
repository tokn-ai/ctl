//! Direct OpenSSH on Windows. Only an explicit connection may ask for host trust.

use super::{SshPromptDto, broker, connection, host_trust, verification};
use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};
use ctl_client::{ConnectionTarget, RemotePlatform, SshInteraction, Transport};
use std::future::{Ready, ready};
use tauri::ipc::Channel;

pub(crate) fn existing_master(
  _target: &ConnectionTargetDto,
) -> Ready<CommandResult<std::path::PathBuf>> {
  ready(Err(CommandErrorDto::new(
    "ssh_maintenance_unsupported",
    "Remote component actions require an existing SSH master on macOS or Linux.",
  )))
}

pub async fn connect(target: &ConnectionTargetDto) -> CommandResult<Transport> {
  check_master_selection(target)?;
  connection::remote_service(connect_identified(target, &SshInteraction::Batch))
    .await
    .map(|(stream, _)| stream)
}

pub(super) fn check_master_selection(target: &ConnectionTargetDto) -> CommandResult<()> {
  if target.remote_platform() != RemotePlatform::Windows
    && matches!(
      target,
      ConnectionTargetDto::Ssh {
        use_ssh_config_master: Some(true),
        ..
      }
    )
  {
    return Err(CommandErrorDto::new(
      "ssh_master_selection_unsupported",
      "SSH master selection currently requires macOS or Linux.",
    ));
  }
  Ok(())
}

async fn connect_identified(
  target: &ConnectionTargetDto,
  interaction: &SshInteraction,
) -> CommandResult<(Transport, ctl_proto::RemoteIdentity)> {
  let ConnectionTarget::Ssh {
    destination,
    options,
  } = target.to_core()
  else {
    return Err(CommandErrorDto::new(
      "invalid_ssh_target",
      "Select a remote SSH host.",
    ));
  };
  connection::open_terminal(target, &destination, &options, interaction).await
}

pub async fn probe(
  app: tauri::AppHandle,
  window: String,
  attempt_id: String,
  target: ConnectionTargetDto,
  channel: Channel<SshPromptDto>,
  restart_check: bool,
  components_only: bool,
) -> CommandResult<ctl_proto::RemoteIdentity> {
  if components_only {
    connection::require_unix_target(&target, "Remote component inspection")?;
    return Err(CommandErrorDto::new(
      "remote_component_inspection_unsupported",
      "Remote component inspection currently requires an existing SSH master on macOS or Linux.",
    ));
  }
  if restart_check {
    connection::require_unix_target(&target, "Remote ctmux restart")?;
  }
  check_master_selection(&target)?;
  let target = &target;
  host_trust::run(
    window,
    attempt_id,
    channel,
    host_trust::Operation::Connect,
    crate::vpn::ensure_for_host(&app, target),
    |interaction, _| async move { probe_terminal(target, &interaction).await },
  )
  .await
}

async fn probe_terminal(
  target: &ConnectionTargetDto,
  interaction: &SshInteraction,
) -> CommandResult<ctl_proto::RemoteIdentity> {
  let (stream, identity) = connect_identified(target, interaction).await?;
  verification::verify(stream, target.label()).await?;
  Ok(identity)
}

pub fn install_agent(
  _app: tauri::AppHandle,
  _window: String,
  _attempt_id: String,
  _target: ConnectionTargetDto,
  _channel: Channel<SshPromptDto>,
  _on_progress: Channel<crate::dto::RemoteAgentInstallProgressDto>,
) -> Ready<CommandResult<crate::dto::RemoteAgentInstallResultDto>> {
  ready(Err(CommandErrorDto::new(
    "remote_agent_install_unsupported",
    "Remote component installation currently requires macOS or Linux.",
  )))
}

pub fn restart_ctmux(
  _app: tauri::AppHandle,
  _window: String,
  _attempt_id: String,
  _target: ConnectionTargetDto,
  _channel: Channel<SshPromptDto>,
) -> Ready<CommandResult<ctl_proto::RemoteCtmuxRestartResult>> {
  ready(Err(CommandErrorDto::new(
    "remote_restart_unsupported",
    "Remote ctmux restart currently requires macOS or Linux.",
  )))
}

pub fn forget(_target: &ConnectionTargetDto) -> Ready<CommandResult<()>> {
  ready(Ok(()))
}

pub fn disconnect(_targets: &[ConnectionTargetDto]) -> std::future::Ready<CommandResult<()>> {
  broker::unsupported()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  #[ignore = "requires the disposable OpenSSH aliases and desktop executable"]
  async fn openssh_prompts_only_for_new_host_keys() {
    let host = std::env::var("CTL_TEST_SSH_HOST").unwrap();
    let app = std::env::var_os("CTL_TEST_ASKPASS_APP").unwrap();
    let fingerprint = std::env::var("CTL_TEST_SSH_FINGERPRINT").unwrap();
    // These fixture hosts disable user authentication. Once the key is trusted,
    // reaching the separate authentication failure proves verification succeeded.
    for (suffix, answer, expected) in [
      ("strict", None, "ssh_host_key_failed"),
      ("changed", None, "ssh_host_key_failed"),
      ("new", Some("no"), "ssh_cancelled"),
      ("new", Some("yes"), "ssh_authentication_failed"),
      ("new", None, "ssh_authentication_failed"),
    ] {
      let target = serde_json::from_value(serde_json::json!({
        "kind": "ssh",
        "destination": format!("{host}-{suffix}"),
      }))
      .unwrap();
      let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
      let channel = Channel::new(move |body| {
        tx.send(body.deserialize::<serde_json::Value>().unwrap())
          .unwrap();
        Ok(())
      });
      let attempt = uuid::Uuid::new_v4().to_string();
      let probe = host_trust::run(
        "fixture".into(),
        attempt.clone(),
        channel,
        host_trust::Operation::Connect,
        ready(Ok(())),
        |mut interaction, _| {
          // The test harness is not the desktop executable.
          let SshInteraction::Askpass { program, .. } = &mut interaction else {
            panic!()
          };
          *program = app.clone().into();
          async move { probe_terminal(&target, &interaction).await }
        },
      );
      let respond = async {
        let Some(prompt) = rx.recv().await else {
          return;
        };
        let answer = answer.expect("unexpected host question");
        assert_eq!(prompt["kind"], "confirm");
        assert_eq!(
          ctl_client::caller_auth::host_key_fingerprint(prompt["message"].as_str().unwrap()),
          Some(fingerprint.as_str()),
        );
        crate::ssh_auth::respond(
          "fixture",
          &attempt,
          prompt["prompt_id"].as_str().unwrap(),
          Some(answer.into()),
        )
        .unwrap();
      };
      let (result, ()) = tokio::join!(probe, respond);
      let error = result.unwrap_err();
      assert_eq!(error.code, expected, "{suffix}: {error:?}");
      assert!(
        rx.try_recv().is_err(),
        "unexpected host question for {suffix}"
      );
    }
  }

  #[tokio::test]
  #[ignore = "requires the ephemeral Windows OpenSSH CI fixture and verified bundle"]
  async fn openssh_setup_installs_and_reconnects_windows_target() {
    use ctl_core::component_update::{BuildSource, Package, UpdateOptions};

    let destination = std::env::var("CTL_TEST_SSH_HOST").expect("set CTL_TEST_SSH_HOST");
    let bundle_path = std::env::var_os("CTL_TEST_WINDOWS_DESKTOP_BUNDLE")
      .expect("set CTL_TEST_WINDOWS_DESKTOP_BUNDLE");
    let expected_bundle = std::env::var("CTL_TEST_WINDOWS_DESKTOP_BUNDLE_ID")
      .expect("set CTL_TEST_WINDOWS_DESKTOP_BUNDLE_ID");
    let target = serde_json::from_value(serde_json::json!({
      "kind": "ssh",
      "destination": destination,
      "remote_platform": "windows",
    }))
    .unwrap();

    let missing = probe_terminal(&target, &SshInteraction::Batch)
      .await
      .unwrap_err();
    assert_eq!(
      missing.code, "windows_remote_agent_setup_required",
      "{missing:?}"
    );

    let result = crate::component_update::install_windows_host(
      &target,
      &UpdateOptions {
        package: Package::FullBundle,
        source: BuildSource::Provided {
          path: bundle_path.into(),
          local_build: false,
          ctld_package: None,
        },
      },
      &[],
      |_| Ok(()),
      &SshInteraction::Batch,
      || false,
    )
    .await
    .unwrap();
    assert_eq!(
      result.target_triple,
      ctl_client::remote_bundle::WINDOWS_TARGET
    );
    assert!(result.services_preserved);

    let identity = probe_terminal(&target, &SshInteraction::Batch)
      .await
      .unwrap();
    let bundle = identity
      .bundle
      .expect("the installed agent must report its bundle");
    assert_eq!(bundle.bundle_id, expected_bundle);
    assert_eq!(bundle.target_triple, result.target_triple);
  }

  #[tokio::test]
  async fn disabling_a_shared_master_keeps_direct_ssh_destination_validation() {
    let target = serde_json::from_value(serde_json::json!({
      "kind": "ssh",
      "destination": "invalid\ndestination",
      "use_ssh_config_master": false,
    }))
    .unwrap();
    let Err(error) = connect_identified(&target, &SshInteraction::Batch).await else {
      panic!("invalid destination opened a connection")
    };
    assert_eq!(error.code, "invalid_ssh_destination");
  }

  #[tokio::test]
  async fn selecting_a_shared_master_is_rejected_before_opening_ssh() {
    let target = serde_json::from_value(serde_json::json!({
      "kind": "ssh",
      "destination": "office",
      "use_ssh_config_master": true,
    }))
    .unwrap();
    let Err(error) = connect(&target).await else {
      panic!("unsupported master selection opened a connection")
    };
    assert_eq!(error.code, "ssh_master_selection_unsupported");
    assert_eq!(
      error.message,
      "SSH master selection currently requires macOS or Linux.",
    );
  }
}
