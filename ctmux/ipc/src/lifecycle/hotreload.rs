use super::{
  CONFIRMATION_TTL, Client, LifecycleError, PreparedExecutable, QUERY_TIMEOUT, ensure_unexpired,
  handshake,
};
use crate::{
  HotreloadRequest, HotreloadResult, HotreloadStatus, LOCAL_CONTROL_CONTRACT_V1_1_2,
  LocalControlClientMessage, LocalControlServerMessage, Stream, connect_existing_daemon,
  control_socket_path, read_local_control_frame, write_local_control_frame,
};
use ctl_core::component::ComponentInfo;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};

const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(15);
const VERIFICATION_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// A reload observed on the original daemon PID and logical instance.
#[derive(Debug, Clone, Serialize)]
pub struct HotreloadReceipt {
  pub reload_id: String,
  pub pid: u32,
  pub instance_id: String,
  pub previous_generation: u64,
  pub generation: u64,
  pub sha256: String,
  pub after: ComponentInfo,
}

/// Verified candidate and an expiring connection to its current daemon owner.
#[derive(Debug)]
pub struct PreparedHotreload {
  before: HotreloadStatus,
  control: PathBuf,
  stream: Stream,
  replacement: PreparedExecutable,
  expires_at: Instant,
}

impl Client {
  /// Observes the selected daemon's hotreload generation and latest outcome.
  ///
  /// # Errors
  /// Rejects unavailable owners or owners without the hotreload contract.
  pub async fn inspect_hotreload(&self) -> Result<HotreloadStatus, LifecycleError> {
    let control = control_socket_path(&self.socket).map_err(control_failure)?;
    Ok(query(&control).await?.status)
  }

  /// Pins a running daemon and verifies the replacement against its installed manifest.
  ///
  /// # Errors
  /// Rejects an unavailable or unsupported owner or an invalid replacement.
  pub async fn prepare_hotreload(
    &self,
    executable: PathBuf,
    expected: &ComponentInfo,
    expected_sha256: &str,
  ) -> Result<PreparedHotreload, LifecycleError> {
    let control = control_socket_path(&self.socket).map_err(control_failure)?;
    let status = query(&control).await?.status;
    if !status.supported {
      return Err(unsupported());
    }
    let replacement = PreparedExecutable::prepare(
      executable,
      &[
        ("ctmux", ctmux_proto::SUPPORTED_PROTOCOL_VERSIONS),
        ("ctmux_control", &[LOCAL_CONTROL_CONTRACT_V1_1_2]),
      ],
    )
    .await
    .map_err(replacement_failure)?;
    if !replacement.matches(expected) || replacement.sha256_hex() != expected_sha256 {
      return Err(replacement_failure(
        "the replacement executable differs from its installed manifest",
      ));
    }
    let (stream, _) = timeout(QUERY_TIMEOUT, connect_owner(&control))
      .await
      .map_err(|_| control_failure("ctmuxd did not answer the hotreload handshake"))??;
    Ok(PreparedHotreload {
      before: status,
      control,
      stream,
      replacement,
      expires_at: Instant::now() + CONFIRMATION_TTL,
    })
  }
}

impl PreparedHotreload {
  /// Requests one cutover and confirms the replacement over a new connection.
  ///
  /// # Errors
  /// Returns an error when preparation expired, the daemon rejects the request,
  /// or the successor cannot be verified before the deadline.
  pub async fn activate(self) -> Result<HotreloadReceipt, LifecycleError> {
    self
      .replacement
      .verify()
      .await
      .map_err(replacement_failure)?;
    ensure_unexpired(self.expires_at)?;
    let generation = self
      .before
      .generation
      .checked_add(1)
      .ok_or_else(|| control_failure("ctmuxd hotreload generation exhausted"))?;
    let executable = self
      .replacement
      .path
      .to_str()
      .ok_or_else(|| replacement_failure("the replacement executable path is not UTF-8"))?;
    let request = HotreloadRequest {
      reload_id: uuid::Uuid::new_v4().to_string(),
      expected_pid: self.before.pid,
      expected_instance: self.before.instance_id.clone(),
      expected_generation: self.before.generation,
      executable: executable.to_owned(),
      sha256: self.replacement.sha256_hex(),
    };
    send_activation(self.stream, &request).await?;
    wait_for_successor(&self.control, &request, generation, &self.replacement).await
  }
}

struct Owner {
  status: HotreloadStatus,
  component: ComponentInfo,
}

async fn connect_owner(control: &Path) -> Result<(Stream, ComponentInfo), LifecycleError> {
  let mut stream = connect_existing_daemon(control)
    .await
    .map_err(control_failure)?;
  let owner = handshake(&mut stream).await.map_err(|_| unsupported())?;
  if owner
    .control_protocol_version
    .is_none_or(|version| version < LOCAL_CONTROL_CONTRACT_V1_1_2)
  {
    return Err(unsupported());
  }
  let component = owner
    .component_info()
    .ok_or_else(|| control_failure("ctmuxd returned invalid component metadata"))?;
  Ok((stream, component))
}

async fn query(control: &Path) -> Result<Owner, LifecycleError> {
  timeout(QUERY_TIMEOUT, async {
    let (mut stream, component) = connect_owner(control).await?;
    write_local_control_frame(&mut stream, &LocalControlClientMessage::InspectHotreload)
      .await
      .map_err(control_failure)?;
    match read_local_control_frame(&mut stream)
      .await
      .map_err(control_failure)?
    {
      Some(LocalControlServerMessage::HotreloadStatus { status })
        if status.pid != 0 && !status.instance_id.is_empty() =>
      {
        Ok(Owner { status, component })
      }
      Some(LocalControlServerMessage::Error { message, .. }) => Err(control_failure(message)),
      _ => Err(control_failure("ctmuxd returned invalid hotreload status")),
    }
  })
  .await
  .map_err(|_| control_failure("ctmuxd did not answer the hotreload status query"))?
}

async fn send_activation(
  mut stream: Stream,
  request: &HotreloadRequest,
) -> Result<(), LifecycleError> {
  let acknowledgement = timeout(ACTIVATION_TIMEOUT, async {
    write_local_control_frame(
      &mut stream,
      &LocalControlClientMessage::ActivateHotreload {
        request: request.clone(),
      },
    )
    .await?;
    read_local_control_frame(&mut stream).await
  })
  .await;
  if let Ok(Ok(Some(LocalControlServerMessage::Error { message, .. }))) = acknowledgement {
    return Err(LifecycleError::new("ctmuxd_hotreload_rejected", message));
  }
  // An acknowledgement can disappear at exec. Confirm by status and send the
  // activation request only once, including when the response was malformed.
  Ok(())
}

async fn wait_for_successor(
  control: &Path,
  request: &HotreloadRequest,
  generation: u64,
  replacement: &PreparedExecutable,
) -> Result<HotreloadReceipt, LifecycleError> {
  timeout(VERIFICATION_TIMEOUT, async {
    loop {
      if let Ok(owner) = query(control).await
        && let Some(receipt) = confirm(owner, request, generation, replacement)?
      {
        return Ok(receipt);
      }
      sleep(PROBE_INTERVAL).await;
    }
  })
  .await
  .map_err(|_| {
    unconfirmed(
      request,
      "ctmuxd did not report the replacement before the deadline",
    )
  })?
}

fn confirm(
  owner: Owner,
  request: &HotreloadRequest,
  generation: u64,
  replacement: &PreparedExecutable,
) -> Result<Option<HotreloadReceipt>, LifecycleError> {
  let status = owner.status;
  if status.pid != request.expected_pid || status.instance_id != request.expected_instance {
    return Err(unconfirmed(request, "the daemon owner changed"));
  }
  let Some(outcome) = status
    .last_outcome
    .filter(|outcome| outcome.reload_id == request.reload_id)
  else {
    if status.generation == request.expected_generation {
      return Ok(None);
    }
    return Err(unconfirmed(
      request,
      "the daemon generation changed without the requested outcome",
    ));
  };
  match outcome.result {
    HotreloadResult::Failed { message } => Err(LifecycleError::new(
      "ctmuxd_hotreload_failed",
      format!("ctmuxd hotreload {} failed: {message}", request.reload_id),
    )),
    HotreloadResult::Applied { sha256 }
      if status.generation == generation
        && sha256 == request.sha256
        && replacement.matches(&owner.component) =>
    {
      Ok(Some(HotreloadReceipt {
        reload_id: outcome.reload_id,
        pid: status.pid,
        instance_id: status.instance_id,
        previous_generation: request.expected_generation,
        generation,
        sha256,
        after: owner.component,
      }))
    }
    HotreloadResult::Applied { .. } => Err(unconfirmed(
      request,
      "ctmuxd reported a different generation, executable digest, or build",
    )),
  }
}

fn unconfirmed(request: &HotreloadRequest, message: &str) -> LifecycleError {
  LifecycleError::new(
    "ctmuxd_hotreload_unconfirmed",
    format!(
      "could not confirm ctmuxd hotreload {}: {message}",
      request.reload_id
    ),
  )
}

fn control_failure(error: impl std::fmt::Display) -> LifecycleError {
  LifecycleError::new("ctmuxd_hotreload_control_failed", error)
}

fn replacement_failure(error: impl std::fmt::Display) -> LifecycleError {
  LifecycleError::new("ctmuxd_hotreload_replacement_invalid", error)
}

fn unsupported() -> LifecycleError {
  LifecycleError::new(
    "ctmuxd_hotreload_unsupported",
    "the running ctmuxd does not support hotreload",
  )
}
