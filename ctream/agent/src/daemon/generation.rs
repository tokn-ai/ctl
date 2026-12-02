//! Host-side selection and the one-shot standby handshake. The successor owns
//! the upgrade reservation while the old process still owns desktop input.
use super::context::LaunchContext;
use super::{CONTROL_LIMIT, Opening, endpoint, read_json, runtime, server, write_json};
use serde::{Deserialize, Serialize};
use std::{
  fs,
  io::{self, BufRead as _, Write as _},
  path::{Path, PathBuf},
  process::{Command, Stdio},
  time::{Duration, SystemTime},
};
use tokio::{io::BufReader, time::timeout};
use uuid::Uuid;

pub(super) const FORMAT: u32 = 1;
pub(super) const UPGRADE_FORMAT: u32 = 2;
pub(super) const UPGRADE_TICKET_ENV: &str = "CTREAM_DAEMON_UPGRADE_TICKET";
pub(super) const HANDOFF_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Maintenance {
  Status,
  EnableMouseButtons { lane: Uuid },
  StopInput,
  ResumeInput,
  LaunchContext,
  Upgrade { format: u32, ticket: Uuid },
}

pub(super) fn mouse_buttons_unsupported() -> io::Error {
  io::Error::new(
    io::ErrorKind::Unsupported,
    "the running ctream daemon does not support scoped mouse buttons",
  )
}

pub(super) async fn enable_mouse_buttons(lane: Uuid) -> io::Result<()> {
  // Probe on a disposable socket. An older daemon disconnects on an
  // unknown command; no byte of the new mutation reaches the control lane.
  let mut transferring = false;
  timeout(server::handoff::RESUME_GRACE, async {
    loop {
      let result = timeout(super::IO_TIMEOUT, async {
        probe_mouse_buttons(endpoint::connect_existing().await?, lane).await
      })
      .await?;
      match result {
        Ok(true) => return Ok(()),
        Ok(false) => transferring = true,
        Err(error) if transferring && endpoint::offline(&error) => {}
        Err(error) => return Err(error),
      }
      tokio::time::sleep(Duration::from_millis(25)).await;
    }
  })
  .await?
}

pub(super) async fn probe_mouse_buttons(
  socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
  lane: Uuid,
) -> io::Result<bool> {
  let mut socket = BufReader::new(socket);
  let probe = async {
    write_json(
      socket.get_mut(),
      &Opening::Maintenance {
        maintenance: Maintenance::EnableMouseButtons { lane },
      },
    )
    .await?;
    read_json::<super::authority::Reply>(&mut socket, CONTROL_LIMIT).await
  };
  match probe.await {
    Ok(Some(reply)) => match reply.result()?.as_deref() {
      None => Ok(true),
      Some("pending") => Ok(false),
      _ => Err(super::invalid("invalid mouse button negotiation reply")),
    },
    Ok(None) => Err(mouse_buttons_unsupported()),
    Err(error)
      if matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof
      ) =>
    {
      Err(mouse_buttons_unsupported())
    }
    Err(error) => Err(error),
  }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Response {
  Prepared { ticket: Uuid },
  Validated { ticket: Uuid, executable: PathBuf },
  Committed { ticket: Uuid },
  Error { message: String },
}

pub(super) fn checkpoint_path(ticket: Uuid) -> io::Result<PathBuf> {
  Ok(endpoint::directory()?.join(format!("handoff-{ticket}.json")))
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Decision {
  pub(super) ticket: Uuid,
  pub(super) executable: PathBuf,
  pub(super) committed_at: SystemTime,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) previous_executable: Option<PathBuf>,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub(super) retried: bool,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub(super) rolled_back: bool,
}

pub(super) async fn recover_disconnected() -> io::Result<()> {
  if !super::rollback::supervising()? && decision()?.is_some() {
    let lock = endpoint::lock("upgrade.lock")?;
    if lock.try_lock_shared().is_ok() && decision()?.is_some() {
      // A new launcher checks the election again. Releasing the probe lock
      // lets an orphaned format-2 supervisor acquire the exclusive reservation.
      drop(lock);
      drop(endpoint::connect_via(None).await?);
    }
  }
  Ok(())
}

pub(super) fn read_selection() -> io::Result<Option<Decision>> {
  match selected_path(false).and_then(|p| crate::private_fs::open_current(&p)) {
    Ok(file) => {
      let selected: Decision = serde_json::from_reader(file)?;
      if !selected.executable.is_absolute()
        || selected
          .previous_executable
          .as_ref()
          .is_some_and(|p| !p.is_absolute())
      {
        return Err(io::Error::other("invalid selected daemon executable"));
      }
      Ok(Some(selected))
    }
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error),
  }
}

pub(super) fn decision() -> io::Result<Option<Decision>> {
  let Some(selected) = read_selection()? else {
    return Ok(None);
  };
  Ok(
    checkpoint_path(selected.ticket)?
      .try_exists()?
      .then_some(selected),
  )
}

/// A selected build can survive many logins. Only an outstanding, recent
/// handoff can carry the predecessor's desktop locators into a recovery spawn.
pub(super) fn selected_launch() -> io::Result<Option<(PathBuf, Option<LaunchContext>)>> {
  let Some(selected) = read_selection()? else {
    return Ok(None);
  };
  let pending = checkpoint_path(selected.ticket)?.try_exists()?;
  let context = if pending
    && selected
      .committed_at
      .elapsed()
      .is_ok_and(|age| age <= server::handoff::RESUME_GRACE)
  {
    match server::handoff::launch_context(selected.ticket) {
      Ok(context) => Some(context),
      Err(error) if error.kind() == io::ErrorKind::NotFound => None,
      Err(error) => return Err(error),
    }
  } else {
    None
  };
  let executable = if pending {
    selected.previous_executable.unwrap_or(selected.executable)
  } else {
    selected.executable
  };
  Ok(Some((executable, context)))
}

async fn launch_context() -> io::Result<(
  Option<LaunchContext>,
  Option<interprocess::local_socket::tokio::Stream>,
)> {
  let socket = match endpoint::connect_existing().await {
    Ok(socket) => socket,
    Err(error) if endpoint::offline(&error) => {
      return Ok((selected_launch()?.and_then(|(_, context)| context), None));
    }
    Err(error) => return Err(error),
  };
  let mut stream = BufReader::new(socket);
  write_json(
    stream.get_mut(),
    &Opening::Maintenance {
      maintenance: Maintenance::LaunchContext,
    },
  )
  .await?;
  let context = timeout(
    super::IO_TIMEOUT,
    read_json(&mut stream, super::context::LIMIT),
  )
  .await??
  .ok_or_else(|| {
    io::Error::new(
      io::ErrorKind::Unsupported,
      "running daemon cannot hand off; let its existing sessions finish",
    )
  })?;
  Ok((Some(context), Some(stream.into_inner())))
}

// Changing the selected build *is* the commit point. A failure to write the
// selector leaves the old daemon serving. The ticket only authorizes one resume
// while its matching private checkpoint exists.
pub(super) fn record_commit(ticket: Uuid, executable: PathBuf) -> io::Result<()> {
  persist_selection(&Decision {
    ticket,
    executable,
    committed_at: SystemTime::now(),
    previous_executable: None,
    retried: false,
    rolled_back: false,
  })
}

pub(super) fn persist_selection(selected: &Decision) -> io::Result<()> {
  let result = store(&selected_path(true)?, selected);
  // Once the rename is visible the successor can observe the decision, even
  // if syncing the directory reports a delayed filesystem error.
  match result {
    Err(_) if read_selection()?.as_ref() == Some(selected) => Ok(()),
    result => result,
  }
}

pub(super) fn discard_unused_images() -> io::Result<()> {
  // Called only while holding both election and startup locks, after any
  // committed image was consumed. An uncommitted image can survive SIGKILL.
  for entry in fs::read_dir(endpoint::directory()?)?.flatten() {
    if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
      continue;
    }
    let name = entry.file_name();
    if name
      .to_str()
      .and_then(|name| name.strip_prefix("handoff-"))
      .and_then(|name| name.strip_suffix(".json"))
      .is_some_and(|id| Uuid::try_parse(id).is_ok())
    {
      let _ = fs::remove_file(entry.path());
    }
  }
  Ok(())
}

pub(super) fn finish_activation(ticket: Uuid) -> io::Result<()> {
  // The caller holds the permanent desktop election. Consume the image before
  // serving a single command so a later crash cannot resurrect a previous turn.
  fs::remove_file(checkpoint_path(ticket)?)?;
  #[cfg(unix)]
  // Live relays see activation as soon as unlink succeeds. A later directory
  // sync error cannot undo it or make it safe to exit before serving.
  let _ = fs::File::open(endpoint::directory()?).and_then(|dir| dir.sync_all());
  Ok(())
}

pub(super) fn recover() -> io::Result<Option<server::handoff::Generation>> {
  let Some(decision) = decision()? else {
    return Ok(None);
  };
  if std::env::current_exe()?.canonicalize()? != decision.executable.canonicalize()? {
    return Err(io::Error::other(
      "pending desktop handoff belongs to a different executable",
    ));
  }
  // Only relays from this short, planned transition can still be waiting.
  // A later cold start must not resurrect yesterday's participants or turns.
  let restored = if decision
    .committed_at
    .elapsed()
    .is_ok_and(|age| age <= server::handoff::RESUME_GRACE)
  {
    Some(server::handoff::restore(decision.ticket)?)
  } else {
    None
  };
  finish_activation(decision.ticket)?;
  Ok(restored)
}

fn selected_path(create: bool) -> io::Result<PathBuf> {
  state_path("selected.json", create)
}

fn state_path(name: &str, create: bool) -> io::Result<PathBuf> {
  #[cfg(any(test, all(debug_assertions, feature = "test-fixtures")))]
  if let Some(dir) = std::env::var_os("CTREAM_TEST_DAEMON_RUNTIME") {
    return Ok(PathBuf::from(dir).join(name));
  }
  #[cfg(windows)]
  let directory = {
    let _ = create;
    endpoint::directory()?
  };
  #[cfg(unix)]
  let directory = {
    // SSH and GUI launchers can set different HOME/CTL_DATA_DIR values.
    // Their elected daemon and its cold-start selection belong to the OS user.
    use nix::unistd::{Uid, User};
    match User::from_uid(Uid::effective())? {
      Some(user) if user.dir.is_absolute() => {
        if !create {
          // With no selection, ordinary on-demand startup needs no storage.
          fs::symlink_metadata(user.dir.join(".tokn/ctl/ctream/daemon").join(name))?;
        }
        crate::private_fs::prepare(
          &user.dir,
          &[
            (".tokn", false),
            ("ctl", false),
            ("ctream", false),
            ("daemon", true),
          ],
          create,
        )?
      }
      _ => endpoint::directory()?,
    }
  };
  Ok(directory.join(name))
}

pub(super) fn input_stopped() -> io::Result<bool> {
  match state_path("input-stopped.json", false)
    .and_then(|path| crate::private_fs::open_current(&path))
  {
    Ok(file) if file.metadata()?.len() <= 32 => Ok(serde_json::from_reader(file)?),
    Ok(_) => Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "invalid desktop input latch",
    )),
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
    Err(error) => Err(error),
  }
}

pub(super) fn persist_input(stopped: bool) -> io::Result<()> {
  store(&state_path("input-stopped.json", true)?, &stopped)
}

/// Change the display host's durable input latch using the local management endpoint.
pub fn set_input_stopped(stopped: bool) -> io::Result<()> {
  runtime()?.block_on(async {
    let mut peer = BufReader::new(endpoint::connect().await?);
    let operation = if stopped {
      Maintenance::StopInput
    } else {
      Maintenance::ResumeInput
    };
    write_json(
      peer.get_mut(),
      &Opening::Maintenance {
        maintenance: operation,
      },
    )
    .await?;
    let reply = timeout(
      HANDOFF_TIMEOUT,
      read_json::<super::authority::Reply>(&mut peer, CONTROL_LIMIT),
    )
    .await??
    .ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::Unsupported,
        "the active desktop daemon could not confirm the input latch",
      )
    })?;
    reply.result()?;
    println!("{}", serde_json::json!({"input_stopped":stopped}));
    Ok(())
  })
}

pub(super) fn selection() -> io::Result<Option<PathBuf>> {
  Ok(read_selection()?.map(|choice| choice.executable))
}

pub(super) fn store(path: &Path, value: &impl Serialize) -> io::Result<()> {
  let dir = path
    .parent()
    .ok_or_else(|| io::Error::other("missing daemon directory"))?;
  let mut builder = fs::DirBuilder::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::DirBuilderExt as _;
    builder.mode(0o700);
  }
  builder.recursive(true).create(dir)?;
  // A regular Windows staging file can be flushed and renamed directly
  // without tempfile's FILE_ATTRIBUTE_TEMPORARY handling.
  #[cfg(windows)]
  let mut temp = tempfile::Builder::new().make_in(dir, |path| {
    fs::OpenOptions::new()
      .write(true)
      .create_new(true)
      .open(path)
  })?;
  #[cfg(not(windows))]
  let mut temp = tempfile::NamedTempFile::new_in(dir)?;
  serde_json::to_writer(temp.as_file_mut(), value)?;
  temp.as_file().sync_all()?;
  #[cfg(windows)]
  {
    // The operator can be reading the selector while the supervisor replaces
    // it. std's rename supports POSIX replacement of an open destination.
    let mut temp = temp.into_temp_path();
    fs::rename(&temp, path)?;
    temp.disable_cleanup(true);
  }
  #[cfg(not(windows))]
  temp.persist(path).map_err(|e| e.error)?;
  #[cfg(unix)]
  fs::File::open(dir)?.sync_all()?;
  Ok(())
}

async fn running_status() -> io::Result<Option<serde_json::Value>> {
  let socket = match endpoint::connect_existing().await {
    Ok(socket) => socket,
    Err(error) if endpoint::offline(&error) => return Ok(None),
    Err(error) => return Err(error),
  };
  let mut stream = BufReader::new(socket);
  write_json(
    stream.get_mut(),
    &Opening::Maintenance {
      maintenance: Maintenance::Status,
    },
  )
  .await?;
  let status = timeout(super::IO_TIMEOUT, read_json(&mut stream, CONTROL_LIMIT))
    .await??
    .ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::Unsupported,
        "running daemon predates lifecycle status",
      )
    })?;
  Ok(Some(status))
}

pub fn status() -> io::Result<()> {
  let mut value = runtime()?
    .block_on(running_status())?
    .unwrap_or_else(|| serde_json::json!({"state":"offline"}));
  if value["state"] == "offline" {
    value["input_stopped"] = input_stopped()?.into();
  }
  value["selected_executable"] = serde_json::to_value(selection()?)?;
  println!("{}", serde_json::to_string(&value)?);
  Ok(())
}

pub fn upgrade(candidate: Option<&str>) -> io::Result<()> {
  let ticket = Uuid::new_v4();
  let executable = match candidate {
    Some(path) => fs::canonicalize(path)?,
    None => std::env::current_exe()?,
  };
  let mut command = Command::new(executable);
  super::rollback::clear_retry(&mut command);
  let cold = endpoint::lock("cold-upgrade.lock")?;
  cold
    .try_lock()
    .map_err(|_| io::Error::other("desktop input or upgrade management is busy"))?;
  let (context, predecessor) = runtime()?.block_on(launch_context())?;
  // With a live predecessor, its context socket prevents idle exit while the
  // candidate starts. Without one, even old candidates can cold-select
  // themselves. Serialize that entire path with durable stop/resume and
  // require an online, checkpoint-validated transition on a stopped host.
  let _cold = if predecessor.is_none() {
    if input_stopped()? {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "input is stopped; start the current daemon before upgrading",
      ));
    }
    Some(cold)
  } else {
    drop(cold);
    None
  };
  if let Some(context) = context {
    context.apply(&mut command)?;
  }
  command
    .args(["daemon", "standby"])
    .env(UPGRADE_TICKET_ENV, ticket.to_string())
    .env_remove("CTREAM_INPUT_DELEGATION")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
  let mut standby = endpoint::detached(&mut command)?;
  let stdout = standby.stdout.take().unwrap();
  let mut line = String::new();
  std::io::BufReader::new(stdout).read_line(&mut line)?;
  if line != "active\n" {
    let status = standby.wait()?;
    match super::rollback::operator_result(ticket)? {
      Some(true) => return Ok(()),
      Some(false) => {
        return Err(io::Error::other(
          "candidate failed to activate; the previous daemon was restored",
        ));
      }
      None => {}
    }
    let message = serde_json::from_str::<String>(&line)
      .unwrap_or_else(|_| "candidate exited before confirming activation".into());
    return Err(io::Error::other(format!(
      "successor did not activate ({status}): {message}"
    )));
  }
  // A long-lived parent embedding the command must also reap the detached child.
  std::thread::Builder::new()
    .name("ctream-upgrade-exit".into())
    .spawn(move || {
      let _ = standby.wait();
    })?;
  Ok(())
}

pub fn standby() -> io::Result<()> {
  super::detach_session()?;
  runtime()?.block_on(async {
    let reservation = endpoint::lock("upgrade.lock")?;
    reservation
      .try_lock()
      .map_err(|_| io::Error::other("another daemon start or upgrade is in progress"))?;
    // A supervisor can die between attempts. Its pending decision still owns
    // the upgrade until an ordinary daemon startup adopts it.
    if super::rollback::supervising()?
      || decision()?.is_some_and(|s| s.previous_executable.is_some())
    {
      return Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "another daemon upgrade is under supervision",
      ));
    }
    let ticket = match std::env::var(UPGRADE_TICKET_ENV) {
      Ok(value) => Uuid::parse_str(&value).map_err(io::Error::other)?,
      Err(std::env::VarError::NotPresent) => Uuid::new_v4(),
      Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidInput, error)),
    };
    let executable = std::env::current_exe()?;
    let prepared = match running_status().await? {
      Some(status) => {
        // A build-1 daemon has no upgrade_format field. Lane and checkpoint
        // records retain format 1 whichever management handshake is used.
        let format = if status["upgrade_format"]
          .as_u64()
          .is_some_and(|v| v >= u64::from(UPGRADE_FORMAT))
        {
          UPGRADE_FORMAT
        } else {
          FORMAT
        };
        let socket = endpoint::connect_existing().await?;
        let mut stream = BufReader::new(socket);
        write_json(
          stream.get_mut(),
          &Opening::Maintenance {
            maintenance: Maintenance::Upgrade { format, ticket },
          },
        )
        .await?;
        let read = |message| io::Error::new(io::ErrorKind::Unsupported, message);
        match timeout(HANDOFF_TIMEOUT, read_json(&mut stream, CONTROL_LIMIT)).await?? {
          Some(Response::Prepared { ticket: id }) if id == ticket => {}
          Some(Response::Error { message }) => return Err(io::Error::other(message)),
          _ => {
            return Err(read(
              "running daemon cannot hand off; let its existing sessions finish",
            ));
          }
        }
        let restored = server::handoff::restore(ticket)?;
        write_json(
          stream.get_mut(),
          &Response::Validated {
            ticket,
            executable: executable.clone(),
          },
        )
        .await?;
        match timeout(HANDOFF_TIMEOUT, read_json(&mut stream, CONTROL_LIMIT)).await {
          Ok(Ok(Some(Response::Committed { ticket: id }))) if id == ticket => {}
          Ok(Ok(Some(Response::Error { message }))) => return Err(io::Error::other(message)),
          _ if decision()?.is_some_and(|d| d.ticket == ticket && d.executable == executable) => {}
          _ => return Err(io::Error::other("predecessor did not commit the handoff")),
        }
        Some(restored)
      }
      None => None,
    };
    // The old process sends its final receipts and SWITCH frames before
    // releasing the sole endpoint. Windows also waits for its pipe instances.
    let endpoint = endpoint::bind_after_handoff().await?;
    endpoint::wait_for_old_gestures()?;
    let state = if let Some(prepared) = prepared {
      super::rollback::verify_startup(&endpoint, ticket).await?;
      finish_activation(ticket)?;
      prepared
    } else if let Some(restored) = recover()? {
      restored
    } else {
      record_commit(ticket, executable)?;
      server::handoff::Generation::default()
    };
    let _ = discard_unused_images();
    drop(reservation);
    // The operator may have disconnected after the commit. The daemon still
    // owns its desktop and must keep serving the original sessions.
    let _ = writeln!(io::stdout().lock(), "active");
    server::serve_generation(endpoint, state).await
  })
}

#[cfg(all(test, windows))]
mod tests {
  use super::*;

  #[test]
  fn store_replaces_the_selector_while_a_reader_is_open() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("selected.json");
    store(&path, &"candidate")?;
    let old_reader = crate::private_fs::open_current(&path)?;

    store(&path, &"previous")?;

    let old_choice: String = serde_json::from_reader(old_reader)?;
    let new_choice: String = serde_json::from_reader(crate::private_fs::open_current(&path)?)?;
    assert_eq!(old_choice, "candidate");
    assert_eq!(new_choice, "previous");
    Ok(())
  }
}
