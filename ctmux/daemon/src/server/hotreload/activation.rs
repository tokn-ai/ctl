//! Common admission, owner verification, acknowledgement and rollback.
#[cfg(unix)]
use super::unix::{Candidate, prepare_cut};
#[cfg(windows)]
use super::windows::{Candidate, prepare_cut};
use super::{Control, Job};
use crate::server::{
  ConnectionTracker, DaemonConfig, DaemonEndpoints, RestartCoordinator, SessionManager,
  admission::HotreloadPause, send_local_control_error,
};
use ctmux_ipc::{
  HotreloadRequest, HotreloadStatus, LocalControlErrorCode, LocalControlServerMessage,
  write_local_control_frame,
};
use std::{io, time::Duration};
use tokio::time::{Instant, timeout, timeout_at};

const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(1);

pub(in crate::server) async fn activate(
  Job {
    request,
    mut stream,
  }: Job,
  control: &Control,
  config: &DaemonConfig,
  endpoints: &DaemonEndpoints,
  sessions: &SessionManager,
  connections: &ConnectionTracker,
  restart: &RestartCoordinator,
) {
  let generation = match next_generation(&control.status(), &request) {
    Ok(generation) => generation,
    Err(error) => {
      // A stale request must not replace the outcome of a newer activation.
      reject(&mut stream, error).await;
      return;
    }
  };
  control.set_recovery_allowed(false);
  let workspace = restart.workspace.is_some();
  let verified = timeout(PREFLIGHT_TIMEOUT, Candidate::prepare(&request, workspace))
    .await
    .map_err(|_| {
      io::Error::new(
        io::ErrorKind::TimedOut,
        "ctmuxd hotreload candidate verification timed out",
      )
    })
    .and_then(|result| result);
  let candidate = match verified {
    Ok(candidate) => candidate,
    Err(error) => {
      control.record_failure(request.reload_id, error.to_string(), false);
      reject(&mut stream, error).await;
      return;
    }
  };
  let result = match prepare_cut(candidate, config, endpoints, restart).await {
    Ok(cut) => {
      let message = LocalControlServerMessage::HotreloadAccepted {
        reload_id: request.reload_id.clone(),
      };
      if matches!(
        timeout(
          RESPONSE_TIMEOUT,
          write_local_control_frame(&mut stream, &message)
        )
        .await,
        Ok(Ok(()))
      ) {
        drop(stream);
        cut
          .activate(
            request.clone(),
            generation,
            config,
            sessions,
            connections,
            workspace,
          )
          .await
      } else {
        Err(io::Error::other("could not acknowledge ctmuxd hotreload"))
      }
    }
    Err(error) => {
      let message = error.to_string();
      control.record_failure(request.reload_id, message, workspace);
      reject(&mut stream, error).await;
      return;
    }
  };
  let Err(error) = result;
  control.record_failure(request.reload_id, error.to_string(), workspace);
}

fn next_generation(status: &HotreloadStatus, request: &HotreloadRequest) -> io::Result<u64> {
  if request.expected_pid != status.pid
    || request.expected_instance != status.instance_id
    || request.expected_generation != status.generation
    || status
      .last_outcome
      .as_ref()
      .is_some_and(|last| last.reload_id == request.reload_id)
  {
    return Err(invalid(
      "ctmuxd hotreload owner or generation changed; prepare again",
    ));
  }
  if !valid_reload(&request.reload_id, &request.sha256) {
    return Err(invalid("invalid ctmuxd hotreload identity or digest"));
  }
  status
    .generation
    .checked_add(1)
    .ok_or_else(|| invalid("ctmuxd hotreload generation exhausted"))
}

pub(super) fn valid_reload(reload_id: &str, sha256: &str) -> bool {
  reload_id.len() == 36
    && uuid::Uuid::parse_str(reload_id).is_ok()
    && sha256.len() == 64
    && sha256
      .bytes()
      .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

async fn reject(stream: &mut ctmux_ipc::Stream, error: io::Error) {
  let message = error.to_string();
  let _sent = timeout(
    RESPONSE_TIMEOUT,
    send_local_control_error(stream, LocalControlErrorCode::InvalidRequest, &message),
  )
  .await;
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) async fn begin_cut(
  restart: &RestartCoordinator,
) -> io::Result<(HotreloadPause, Instant)> {
  let pause = restart.try_begin_hotreload().map_err(io::Error::other)?;
  let deadline = Instant::now() + DRAIN_TIMEOUT;
  if !pause.wait_drained(deadline).await {
    return Err(io::Error::new(
      io::ErrorKind::TimedOut,
      "ctmuxd still has an active native operation",
    ));
  }
  Ok((pause, deadline))
}

pub(super) async fn drain_connections(
  pause: &HotreloadPause,
  deadline: Instant,
  connections: &ConnectionTracker,
) -> io::Result<()> {
  pause.cancel_connections();
  timeout_at(deadline, async {
    while connections.count() != 0 {
      connections.changed().await;
    }
  })
  .await
  .map_err(|_| {
    io::Error::new(
      io::ErrorKind::TimedOut,
      "ctmuxd transports did not disconnect before hotreload",
    )
  })?;
  Ok(())
}
