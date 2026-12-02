use interprocess::local_socket::{
  GenericFilePath, ListenerOptions, ToFsName,
  tokio::{Listener, Stream},
  traits::tokio::Stream as _,
};
use std::{
  io,
  path::{Path, PathBuf},
  process::{Command, Stdio},
  thread,
  time::Duration,
};
use tokio::time::{Instant, sleep, timeout};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub(super) struct Endpoint {
  // Drop the listener (including its pathname) before releasing the Unix election lock.
  pub(super) listener: Listener,
  #[cfg(unix)]
  _lock: std::fs::File,
  _authority: std::fs::File,
}

pub(super) use platform::check_client;

pub(super) fn discard_pending(_stream: &Stream) {
  // Dropping an unread Windows named pipe can otherwise retain its handle in
  // a background flush until the evicted peer decides to read again.
  #[cfg(windows)]
  {
    let Stream::NamedPipe(pipe) = _stream;
    pipe.inner().assume_flushed();
  }
}

pub(super) fn bind() -> io::Result<Endpoint> {
  let path = platform::path()?;
  let authority = lock("authority.lock")?;
  authority.try_lock()?;
  #[cfg(unix)]
  let lock = platform::acquire(&path)?;
  let options = ListenerOptions::new().name(path.to_fs_name::<GenericFilePath>()?);
  #[cfg(windows)]
  let options = platform::restrict(options)?;
  Ok(Endpoint {
    listener: options.create_tokio()?,
    #[cfg(unix)]
    _lock: lock,
    _authority: authority,
  })
}

pub(super) fn binding_busy(error: &io::Error) -> bool {
  // On Windows a client may still be closing the final instance of the old
  // named pipe after its server has released the authority lock.
  matches!(
    error.kind(),
    io::ErrorKind::WouldBlock | io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
  )
}

pub(super) async fn bind_after_handoff() -> io::Result<Endpoint> {
  let deadline = Instant::now() + super::generation::HANDOFF_TIMEOUT;
  loop {
    match bind() {
      Ok(endpoint) => return Ok(endpoint),
      Err(error) if binding_busy(&error) && Instant::now() < deadline => {
        sleep(Duration::from_millis(15)).await
      }
      Err(error) => return Err(error),
    }
  }
}

async fn try_connect(path: &Path) -> io::Result<Stream> {
  let stream = timeout(
    Duration::from_secs(2),
    Stream::connect(path.to_fs_name::<GenericFilePath>()?),
  )
  .await??;
  platform::check_server(&stream)?;
  Ok(stream)
}

pub(super) fn directory() -> io::Result<PathBuf> {
  platform::directory()
}

pub(super) fn lock(name: &str) -> io::Result<std::fs::File> {
  platform::private_file(&directory()?.join(name))
}

pub(super) fn detached(command: &mut Command) -> io::Result<std::process::Child> {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt as _;
    const DETACHED_PROCESS: u32 = 0x00000008;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x01000000;
    match command
      .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
      .spawn()
    {
      Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
        command.creation_flags(DETACHED_PROCESS).spawn()
      }
      other => other,
    }
  }
  #[cfg(not(windows))]
  command.spawn()
}

fn spawn_daemon(executable: Option<&Path>) -> io::Result<()> {
  let (path, context) = match super::generation::selected_launch()? {
    Some(selected) => selected,
    None => (
      match executable {
        Some(path) => path.to_owned(),
        None => std::env::current_exe()?,
      },
      None,
    ),
  };
  let local = ctream_client::transport::Local { agent: path };
  let mut command = local.command(&local.agent)?;
  super::rollback::clear_retry(&mut command);
  if let Some(context) = context {
    context.apply(&mut command)?;
  }
  command
    .arg("daemon")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
  reap(detached(&mut command)?)
}

pub(super) fn reap(mut child: std::process::Child) -> io::Result<()> {
  thread::Builder::new()
    .name("ctream-daemon-exit".into())
    .spawn(move || {
      let _ = child.wait();
    })?;
  Ok(())
}

pub(super) fn offline(error: &io::Error) -> bool {
  matches!(
    error.kind(),
    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset
  )
}

pub(super) async fn connect() -> io::Result<Stream> {
  connect_via(None).await
}

pub(super) async fn connect_via(executable: Option<&Path>) -> io::Result<Stream> {
  let path: PathBuf = platform::path()?;
  match try_connect(&path).await {
    Err(error) if offline(&error) => {}
    result => return result,
  }
  if !super::rollback::supervising()? {
    spawn_daemon(executable)?;
  }
  let deadline = Instant::now() + Duration::from_secs(4);
  loop {
    sleep(Duration::from_millis(25)).await;
    match try_connect(&path).await {
      Err(error) if offline(&error) && Instant::now() < deadline => {}
      result => return result,
    }
  }
}

#[cfg(target_os = "linux")]
pub(super) use platform::fence_file;

pub(super) fn gesture_fence() -> io::Result<std::fs::File> {
  let file = platform::fence_file()?;
  file.try_lock_shared()?;
  Ok(file)
}

pub(super) fn gestures_drained() -> io::Result<bool> {
  match platform::fence_file()?.try_lock() {
    Ok(()) => Ok(true),
    Err(std::fs::TryLockError::WouldBlock) => Ok(false),
    Err(std::fs::TryLockError::Error(error)) => Err(error),
  }
}

pub(super) fn wait_for_old_gestures() -> io::Result<()> {
  // Controllers and native drivers retain shared handles through completion or
  // held-input cleanup. A replacement daemon must drain these process-owned
  // pins before recovering with an empty in-memory turn table.
  platform::fence_file()?.lock()
}

#[cfg(windows)]
pub(crate) use windows::host_account_id;

#[cfg(target_os = "macos")]
pub(super) fn picker_directory() -> io::Result<PathBuf> {
  platform::path()?
    .parent()
    .map(Path::to_owned)
    .ok_or_else(|| io::Error::other("missing desktop runtime directory"))
}
pub(super) async fn connect_existing() -> io::Result<Stream> {
  try_connect(&platform::path()?).await
}
