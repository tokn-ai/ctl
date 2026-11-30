//! During a format-2 handoff the predecessor releases the desktop endpoint,
//! but stays alive to supervise startup. The checkpoint is usable only until
//! activation: no candidate can accept application traffic before consuming it.
use super::{
  CONTROL_LIMIT, IO_TIMEOUT, Opening,
  endpoint::{self, Endpoint},
  generation::{self, Decision, Maintenance},
  read_json,
  server::handoff,
  write_json,
};
use interprocess::local_socket::traits::tokio::Listener as _;
use std::{
  fs::File,
  io,
  path::PathBuf,
  process::{Child, Command, Stdio},
  time::{Duration, Instant, SystemTime},
};
use tokio::{io::BufReader, task::JoinSet, time::sleep};
use uuid::Uuid;

pub(super) mod installed;

const POLL: Duration = Duration::from_millis(25);
const SUPERVISOR_LOCK: &str = "startup-supervisor.lock";
const RETRY_TICKET: &str = "CTREAM_DAEMON_STARTUP_TICKET";

pub(super) fn supervising() -> io::Result<bool> {
  match endpoint::lock(SUPERVISOR_LOCK)?.try_lock_shared() {
    Ok(()) => Ok(false),
    Err(std::fs::TryLockError::WouldBlock) => Ok(true),
    Err(std::fs::TryLockError::Error(error)) => Err(error),
  }
}

fn selection_for(ticket: Uuid) -> io::Result<Option<Decision>> {
  Ok(generation::read_selection()?.filter(|s| s.ticket == ticket))
}

pub(super) fn operator_result(ticket: Uuid) -> io::Result<Option<bool>> {
  let deadline = Instant::now() + handoff::RESUME_GRACE;
  loop {
    let Some(selected) = selection_for(ticket)? else {
      return Ok(None);
    };
    if selected.previous_executable.is_none() && !selected.rolled_back {
      return Ok(None); // format 1
    }
    if !generation::checkpoint_path(ticket)?.try_exists()? {
      // Rollback publishes the previous path before unlinking the image.
      return Ok(selection_for(ticket)?.map(|choice| !choice.rolled_back));
    }
    if Instant::now() >= deadline {
      return Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "timed out waiting for daemon startup recovery",
      ));
    }
    std::thread::sleep(POLL);
  }
}

pub(super) struct StartupTrial {
  ticket: Uuid,
  _supervisor: File,
}

impl StartupTrial {
  pub(super) fn commit(ticket: Uuid, executable: PathBuf) -> io::Result<Self> {
    let supervisor = endpoint::lock(SUPERVISOR_LOCK)?;
    supervisor.try_lock()?;
    let previous = installed::fallback_executable()?;
    generation::persist_selection(&Decision {
      ticket,
      executable,
      committed_at: SystemTime::now(),
      previous_executable: Some(previous),
      rolled_back: false,
      retried: false,
    })?;
    Ok(Self {
      ticket,
      _supervisor: supervisor,
    })
  }

  // An ordinary cold launcher can also find the predecessor gone. Elect its
  // installed executable to finish the same decision. Losing that supervisor
  // never resets the persisted retry count.
  pub(super) fn adopt(selected: &Decision) -> io::Result<Self> {
    let supervisor = endpoint::lock(SUPERVISOR_LOCK)?;
    supervisor.try_lock()?;
    if selection_for(selected.ticket)?.is_none() {
      return Err(io::Error::other("startup decision has changed"));
    }
    if selected.previous_executable.as_ref() != Some(&std::env::current_exe()?.canonicalize()?) {
      return Err(io::Error::other(
        "startup supervision belongs to the previous executable",
      ));
    }
    Ok(Self {
      ticket: selected.ticket,
      _supervisor: supervisor,
    })
  }

  fn pending(&self) -> io::Result<Option<Decision>> {
    Ok(
      generation::decision()?
        .filter(|s| s.ticket == self.ticket && s.previous_executable.is_some()),
    )
  }

  /// The original standby owns upgrade.lock through activation. Only its exit
  /// releases the reservation while leaving a live checkpoint behind.
  pub(super) async fn supervise(self) -> io::Result<Option<(Endpoint, handoff::Generation)>> {
    let reservation = endpoint::lock("upgrade.lock")?;
    loop {
      if self.pending()?.is_none() {
        return Ok(None);
      }
      match reservation.try_lock() {
        Ok(()) => break,
        Err(std::fs::TryLockError::WouldBlock) => sleep(POLL).await,
        Err(std::fs::TryLockError::Error(error)) => return Err(error),
      }
    }
    let Some(mut selected) = self.pending()? else {
      return Ok(None);
    };
    let previous = selected
      .previous_executable
      .clone()
      .expect("pending trial has a predecessor");
    if !selected.retried && recent(&selected) {
      selected.retried = true;
      generation::persist_selection(&selected)?;
      if let Ok(mut child) = retry(&selected) {
        loop {
          if self.pending()?.is_none() {
            endpoint::reap(child)?;
            return Ok(None);
          }
          if child.try_wait()?.is_some() {
            break;
          }
          sleep(POLL).await;
        }
      }
    }
    // The retry could have exited immediately after activation. The missing
    // checkpoint is authoritative even in the interval between our two polls.
    let deadline = Instant::now() + generation::HANDOFF_TIMEOUT;
    let endpoint = loop {
      if self.pending()?.is_none() {
        return Ok(None);
      }
      match endpoint::bind() {
        Ok(endpoint) => break endpoint,
        // An adopted supervisor can overlap the earlier supervisor's
        // still-running retry. Its OS election fences the final decision.
        Err(error) if endpoint::binding_busy(&error) && Instant::now() < deadline => {
          sleep(POLL).await
        }
        Err(error) => return Err(error),
      }
    };
    if self.pending()?.is_none() {
      return Ok(None);
    }
    endpoint::wait_for_old_gestures()?;
    let state = if recent(&selected) {
      handoff::restore(self.ticket)?
    } else {
      handoff::Generation::default()
    };
    selected.executable = previous;
    selected.rolled_back = true;
    generation::persist_selection(&selected)?;
    generation::finish_activation(self.ticket)?;
    Ok(Some((endpoint, state)))
  }
}

pub(super) fn recent(selected: &Decision) -> bool {
  selected
    .committed_at
    .elapsed()
    .is_ok_and(|age| age <= handoff::RESUME_GRACE)
}

fn retry(selected: &Decision) -> io::Result<Child> {
  let mut command = Command::new(&selected.executable);
  handoff::launch_context(selected.ticket)?.apply(&mut command)?;
  command
    .arg("daemon")
    .env(RETRY_TICKET, selected.ticket.to_string())
    .env_remove(generation::UPGRADE_TICKET_ENV)
    .env_remove("CTREAM_INPUT_DELEGATION")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
  endpoint::detached(&mut command)
}

pub(super) fn clear_retry(command: &mut Command) {
  command.env_remove(RETRY_TICKET);
}

pub(super) fn retry_ticket() -> io::Result<Option<Uuid>> {
  std::env::var_os(RETRY_TICKET)
    .map(|s| Uuid::try_parse(&s.to_string_lossy()).map_err(io::Error::other))
    .transpose()
}

pub(super) fn authorize_retry(selected: &Decision, ticket: Uuid) -> io::Result<()> {
  if selected.ticket == ticket
    && selected.retried
    && !selected.rolled_back
    && selected.previous_executable.is_some()
    && selected.executable.canonicalize()? == std::env::current_exe()?.canonicalize()?
  {
    Ok(())
  } else {
    Err(io::Error::other("startup retry is no longer selected"))
  }
}

/// Exercise the actual newly bound endpoint before activation. Resuming relays
/// get the existing "pending" handshake while the checkpoint is still usable.
pub(super) async fn verify_startup(endpoint: &Endpoint, ticket: Uuid) -> io::Result<()> {
  let selected =
    selection_for(ticket)?.ok_or_else(|| io::Error::other("daemon startup decision changed"))?;
  if selected.previous_executable.is_none() {
    return Ok(());
  }
  if selected.rolled_back || !recent(&selected) {
    return Err(io::Error::other("daemon startup trial is no longer active"));
  }
  let probe = async {
    let mut socket = BufReader::new(endpoint::connect_existing().await?);
    write_json(
      socket.get_mut(),
      &Opening::Maintenance {
        maintenance: Maintenance::Status,
      },
    )
    .await?;
    let reply: serde_json::Value = read_json(&mut socket, CONTROL_LIMIT)
      .await?
      .ok_or_else(|| io::Error::other("startup probe disconnected"))?;
    if reply["generation"] != ticket.to_string() || reply["state"] != "starting" {
      return Err(io::Error::other("unexpected startup probe response"));
    }
    Ok(())
  };
  tokio::pin!(probe);
  let mut peers = JoinSet::new();
  tokio::time::timeout(IO_TIMEOUT, async {
    loop {
      tokio::select! {
        biased;
        result = &mut probe => return result,
        _ = peers.join_next(), if !peers.is_empty() => {}
        stream = endpoint.listener.accept() => {
          let stream = stream?;
          if endpoint::check_client(&stream).is_ok() && peers.len() < super::server::MAX_CONNECTIONS + 2 {
            peers.spawn(async move {
              let mut stream = BufReader::new(stream);
              match read_json::<Opening>(&mut stream, CONTROL_LIMIT).await? {
                Some(Opening::Maintenance { maintenance: Maintenance::Status }) => {
                  write_json(stream.get_mut(), &serde_json::json!({
                    "state":"starting", "generation":ticket, "pid":std::process::id(),
                    "upgrade_format":generation::UPGRADE_FORMAT, "format":generation::FORMAT
                  })).await?;
                }
                Some(Opening::Lane { .. }) => write_json(stream.get_mut(), &"pending").await?,
                _ => {}
              }
              Ok::<_,io::Error>(())
            });
          }
        }
      }
    }
  }).await??;
  #[cfg(all(debug_assertions, feature = "test-fixtures"))]
  if std::env::var_os("CTREAM_TEST_DAEMON_FAIL_STARTUP")
    .and_then(|p| std::path::Path::new(&p).canonicalize().ok())
    .is_some_and(|bad| {
      std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .is_ok_and(|p| p == bad)
    })
  {
    std::process::exit(75);
  }
  Ok(())
}
