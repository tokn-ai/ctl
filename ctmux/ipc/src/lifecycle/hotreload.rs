use super::{
  CONFIRMATION_TTL, Client, LifecycleError, PreparedExecutable, PreparedRestart, QUERY_TIMEOUT,
  RunningDaemon, ensure_unexpired, handshake,
};
use crate::{
  HotreloadRequest, HotreloadResult, HotreloadStatus, LOCAL_CONTROL_CONTRACT_V1_1_2,
  LOCAL_CONTROL_CONTRACT_V1_1_3, LocalControlClientMessage, LocalControlServerMessage, Stream,
  connect_existing_daemon, control_socket_path, read_local_control_frame, uses_default_workspace,
  write_local_control_frame,
};
use ctl_core::component::{ComponentInfo, ProtocolInfo, protocols_match};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};

#[cfg(windows)]
const HANDOFF_CONTRACT: ctl_core::protocol::ProtocolVersion = crate::LOCAL_CONTROL_CONTRACT_V1_2_5;
#[cfg(not(windows))]
const HANDOFF_CONTRACT: ctl_core::protocol::ProtocolVersion = LOCAL_CONTROL_CONTRACT_V1_1_2;

const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(15);
const VERIFICATION_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// A verified reload of the same logical daemon instance.
#[derive(Debug, Clone, Serialize)]
pub struct HotreloadReceipt {
  pub reload_id: String,
  pub pid: u32,
  #[cfg(windows)]
  pub previous_pid: u32,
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
  socket: PathBuf,
  control: PathBuf,
  stream: Stream,
  replacement: PreparedExecutable,
  expires_at: Instant,
  recovery_capable: bool,
}

/// A failed hotreload and, when verified, a restart awaiting explicit confirmation.
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct HotreloadFailure {
  #[source]
  pub error: LifecycleError,
  pub recovery: Option<Box<PreparedRestart>>,
}

impl From<LifecycleError> for HotreloadFailure {
  fn from(error: LifecycleError) -> Self {
    Self {
      error,
      recovery: None,
    }
  }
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
    let owner = query(&control).await?;
    if !owner.status.supported || owner.running.control_protocol_version < Some(HANDOFF_CONTRACT) {
      return Err(unsupported());
    }
    let replacement = PreparedExecutable::prepare(
      executable,
      &[
        ("ctmux", ctmux_proto::SUPPORTED_PROTOCOL_VERSIONS),
        ("ctmux_control", &[HANDOFF_CONTRACT]),
      ],
    )
    .await
    .map_err(replacement_failure)?;
    if !replacement.matches(expected) || replacement.sha256_hex() != expected_sha256 {
      return Err(replacement_failure(
        "the replacement executable differs from its installed manifest",
      ));
    }
    let (stream, armed_owner) = timeout(QUERY_TIMEOUT, connect_owner(&control))
      .await
      .map_err(|_| control_failure("ctmuxd did not answer the hotreload handshake"))??;
    if armed_owner.control_protocol_version < Some(HANDOFF_CONTRACT) {
      return Err(unsupported());
    }
    let recovery_capable = owner.running.supports_recovery_restart()
      && armed_owner.supports_recovery_restart()
      && advertises_recovery_restart(&replacement.info.protocols);
    Ok(PreparedHotreload {
      before: owner.status,
      socket: self.socket.clone(),
      control,
      stream,
      replacement,
      expires_at: Instant::now() + CONFIRMATION_TTL,
      recovery_capable,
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
    self.attempt(false).await.map_err(|failure| failure.error)
  }

  /// Attempts hotreload and prepares a restart only for a verified recoverable failure.
  /// The caller must obtain explicit confirmation before using that restart.
  ///
  /// # Errors
  /// Returns the hotreload failure and, when confirmed safe to offer, a pinned restart.
  pub async fn activate_with_recovery(self) -> Result<HotreloadReceipt, HotreloadFailure> {
    self.attempt(true).await
  }

  async fn attempt(self, offer_recovery: bool) -> Result<HotreloadReceipt, HotreloadFailure> {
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
    let error = match send_activation(self.stream, &request).await {
      Ok(()) => {
        match wait_for_successor(&self.control, &request, generation, &self.replacement).await {
          Ok(receipt) => return Ok(receipt),
          Err(error) => error,
        }
      }
      Err(error) => error,
    };
    let recovery = if offer_recovery
      && self.recovery_capable
      && matches!(
        error.code(),
        "ctmuxd_hotreload_failed" | "ctmuxd_hotreload_rejected"
      ) {
      prepare_recovery(self.socket, self.replacement, request)
        .await
        .map(Box::new)
    } else {
      None
    };
    Err(HotreloadFailure { error, recovery })
  }
}

struct Owner {
  status: HotreloadStatus,
  running: RunningDaemon,
  component: ComponentInfo,
}

impl RunningDaemon {
  fn supports_recovery_restart(&self) -> bool {
    self.restart_supported
      && self
        .control_protocol_version
        .is_some_and(|version| version >= LOCAL_CONTROL_CONTRACT_V1_1_3)
      && advertises_recovery_restart(&self.protocols)
  }
}

fn advertises_recovery_restart(protocols: &[ProtocolInfo]) -> bool {
  protocols.iter().any(|protocol| {
    protocol.name == "ctmux_control" && protocol.supports(LOCAL_CONTROL_CONTRACT_V1_1_3)
  })
}

async fn prepare_recovery(
  socket: PathBuf,
  replacement: PreparedExecutable,
  request: HotreloadRequest,
) -> Option<PreparedRestart> {
  // The restarted daemon detaches and changes its working directory.
  let socket = std::path::absolute(socket).ok()?;
  let control = control_socket_path(&socket).ok()?;
  let expected_data_directory = ctl_core::paths::directory().ok()?;
  if !expected_data_directory.is_absolute() || expected_data_directory.to_str().is_none() {
    return None;
  }
  let expected_default_workspace = uses_default_workspace(&socket);
  let owner = query(&control).await.ok()?;
  let status = owner.status;
  if !owner.running.supports_recovery_restart()
    || !status.supported
    || !status.recovery_allowed
    || status.pid != request.expected_pid
    || status.instance_id != request.expected_instance
    || status.generation != request.expected_generation
    || !status.last_outcome.is_some_and(|outcome| {
      outcome.reload_id == request.reload_id
        && matches!(outcome.result, HotreloadResult::Failed { .. })
    })
  {
    return None;
  }
  replacement.verify().await.ok()?;
  let (stream, before) = timeout(QUERY_TIMEOUT, connect_owner(&control))
    .await
    .ok()?
    .ok()?;
  let component = before.component_info()?;
  if !before.supports_recovery_restart()
    || component.build != owner.component.build
    || !protocols_match(&component.protocols, &owner.component.protocols)
  {
    return None;
  }
  Some(PreparedRestart {
    available: replacement.info.clone(),
    before,
    replacement,
    socket,
    control,
    stream,
    expires_at: Instant::now() + CONFIRMATION_TTL,
    request: LocalControlClientMessage::RestartForRecovery {
      expected_pid: request.expected_pid,
      expected_instance: request.expected_instance,
      expected_generation: request.expected_generation,
      expected_reload_id: request.reload_id,
      expected_data_directory,
      expected_default_workspace,
    },
  })
}

async fn connect_owner(control: &Path) -> Result<(Stream, RunningDaemon), LifecycleError> {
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
  Ok((stream, owner))
}

async fn query(control: &Path) -> Result<Owner, LifecycleError> {
  timeout(QUERY_TIMEOUT, async {
    let (mut stream, running) = connect_owner(control).await?;
    let component = running
      .component_info()
      .ok_or_else(|| control_failure("ctmuxd returned invalid component metadata"))?;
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
        Ok(Owner {
          status,
          running,
          component,
        })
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
  let original = status.pid == request.expected_pid;
  if status.instance_id != request.expected_instance
    || (!original
      && (!cfg!(windows) || owner.running.control_protocol_version < Some(HANDOFF_CONTRACT)))
  {
    return Err(unconfirmed(request, "the daemon owner changed"));
  }
  let Some(outcome) = status
    .last_outcome
    .filter(|outcome| outcome.reload_id == request.reload_id)
  else {
    if original && status.generation == request.expected_generation {
      return Ok(None);
    }
    return Err(unconfirmed(
      request,
      "the daemon generation changed without the requested outcome",
    ));
  };
  match outcome.result {
    HotreloadResult::Failed { .. } if !original => {
      Err(unconfirmed(request, "the failing daemon owner changed"))
    }
    HotreloadResult::Failed { message } => Err(LifecycleError::new(
      "ctmuxd_hotreload_failed",
      format!("ctmuxd hotreload {} failed: {message}", request.reload_id),
    )),
    HotreloadResult::Applied {
      sha256,
      previous_pid,
    } if valid_successor(
      request.expected_pid,
      status.pid,
      previous_pid,
      cfg!(windows),
    ) && status.generation == generation
      && sha256 == request.sha256
      && replacement.matches(&owner.component) =>
    {
      Ok(Some(HotreloadReceipt {
        reload_id: outcome.reload_id,
        pid: status.pid,
        #[cfg(windows)]
        previous_pid: request.expected_pid,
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

fn valid_successor(expected: u32, observed: u32, previous: Option<u32>, windows: bool) -> bool {
  if windows {
    observed != 0 && observed != expected && previous == Some(expected)
  } else {
    observed == expected && previous.is_none()
  }
}

#[test]
fn successor_must_prove_the_negotiated_pid_transition() {
  assert!(valid_successor(10, 10, None, false));
  assert!(!valid_successor(10, 20, Some(10), false));
  assert!(valid_successor(10, 20, Some(10), true));
  assert!(!valid_successor(10, 10, Some(10), true));
  assert!(!valid_successor(10, 20, Some(11), true));
  assert!(!valid_successor(10, 20, None, true));
  assert!(!valid_successor(10, 0, Some(10), true));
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
