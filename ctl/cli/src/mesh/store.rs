use ctl_core::{paths, private_fs};
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use uuid::Uuid;

use super::{Error, State};

const MAX_STATE: u64 = 1024 * 1024;

pub(super) fn read(mut input: impl Read, limit: u64) -> Result<Vec<u8>, Error> {
  let mut bytes = Vec::new();
  input.by_ref().take(limit + 1).read_to_end(&mut bytes)?;
  if bytes.len() as u64 > limit {
    return Err(Error::Invalid("Mesh input is too large."));
  }
  Ok(bytes)
}

pub(super) fn directory(path: &Path, create: bool) -> Result<(), Error> {
  if create
    && let Err(error) = private_fs::create_directory(path)
    && error.kind() != io::ErrorKind::AlreadyExists
  {
    return Err(error.into());
  }
  if !private_fs::is_directory(&fs::symlink_metadata(path)?) {
    return Err(Error::Invalid(
      "Expected an owned directory without links or other writers.",
    ));
  }
  Ok(())
}

pub(super) fn root(create: bool) -> Result<PathBuf, Error> {
  let root = paths::directory()?.join("mesh");
  let anchor = paths::managed_storage_anchor(&root)?;
  let dirs = root
    .ancestors()
    .take_while(|dir| *dir != anchor)
    .collect::<Vec<_>>();
  directory(anchor, create && paths::data_override().is_some())?;
  for dir in dirs.into_iter().rev() {
    directory(dir, create)?;
  }
  Ok(root)
}

pub(super) fn check(file: &File, private: bool) -> Result<(), Error> {
  let metadata = file.metadata()?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt as _;
    if metadata.nlink() != 1 {
      return Err(Error::Invalid("Refusing a hard-linked file."));
    }
  }
  if !private_fs::is_owned_file(&metadata) || (private && !private_fs::is_private_file(&metadata)) {
    return Err(Error::Invalid(
      "Expected a regular file with safe ownership and permissions.",
    ));
  }
  Ok(())
}

pub(super) fn lock(path: &Path) -> Result<File, Error> {
  let mut options = private_fs::options();
  // Windows can reserve this dedicated file for the lifetime of the
  // handle even on shares without byte-range locks.
  #[cfg(windows)]
  {
    use std::os::windows::fs::OpenOptionsExt as _;
    options.share_mode(0);
  }
  let lock = options
    .read(true)
    .write(true)
    .create(true)
    .open(path)
    .map_err(|error| {
      #[cfg(windows)]
      if error.raw_os_error() == Some(32) {
        return Error::Conflict;
      }
      Error::Io(error)
    })?;
  check(&lock, true)?;
  #[cfg(unix)]
  lock.try_lock().map_err(|error| match error {
    fs::TryLockError::WouldBlock => Error::Conflict,
    fs::TryLockError::Error(error) => Error::Io(error),
  })?;
  Ok(lock)
}

pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), Error> {
  let directory = path
    .parent()
    .ok_or(Error::Invalid("Missing parent directory."))?;
  let temporary = directory.join(format!(".ctl-mesh-{}.tmp", Uuid::new_v4()));
  let mut file = private_fs::options()
    .write(true)
    .create_new(true)
    .open(&temporary)?;
  let result = (|| {
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
  })();
  if result.is_err() {
    let _ = fs::remove_file(&temporary);
  }
  result?;
  private_fs::sync_directory(directory)?;
  Ok(())
}

pub(super) fn existing() -> Result<Option<State>, Error> {
  let open = || {
    Ok::<_, Error>(
      private_fs::options()
        .read(true)
        .open(root(false)?.join("state.json"))?,
    )
  };
  let file = match open() {
    Ok(file) => file,
    Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
    Err(error) => return Err(error),
  };
  check(&file, true)?;
  let state: State = serde_json::from_slice(&read(file, MAX_STATE)?)?;
  state.validate()?;
  Ok(Some(state))
}

pub(super) fn load() -> Result<State, Error> {
  existing()?
    .filter(|state| state.enabled)
    .ok_or(Error::Disabled)
}

pub(super) fn init(name: String) -> Result<State, Error> {
  let previous = existing()?;
  let next = if let Some(mut state) = previous.clone() {
    if state.enabled && state.local.name != name {
      return Err(Error::Invalid(
        "This profile already has a machine name. Use ctl mesh rename to change it.",
      ));
    }
    state.local.name = name;
    state.enabled = true;
    state
  } else {
    State::new(name)
  };
  save(previous.as_ref(), &next)?;
  Ok(next)
}

// Don't hold a filesystem lock during SSH or user interaction. A concurrent
// edit (including disabling mesh) invalidates the update instead.
pub(super) fn save(previous: Option<&State>, state: &State) -> Result<(), Error> {
  state.validate()?;
  let bytes = serde_json::to_vec_pretty(state)?;
  if bytes.len() as u64 > MAX_STATE {
    return Err(Error::Invalid("The local mesh directory is full."));
  }
  let root = root(true)?;
  let _lock = guard(previous)?;
  #[cfg(unix)]
  if let Some(old) = previous.and_then(|s| s.trust.as_ref())
    && let Some(new) = &state.trust
  {
    super::keys::reconcile(old, new)?;
  }
  replace(&root.join("state.json"), &bytes)
}

pub(super) fn guard(previous: Option<&State>) -> Result<File, Error> {
  let held = lock(&root(false)?.join("state.lock"))?;
  if existing()?.as_ref() != previous {
    return Err(Error::Conflict);
  }
  Ok(held)
}

pub(super) fn verify_account(account: Uuid) -> Result<(), Error> {
  let file = private_fs::options()
    .read(true)
    .open(paths::directory()?.join("remote-id"))
    .map_err(|_| Error::Identity)?;
  check(&file, false)?;
  let bytes = read(file, ctl_proto::MAX_REMOTE_ID_FILE_BYTES as u64)?;
  if ctl_proto::parse_remote_id_file(&bytes) != Some(account.to_string().as_str()) {
    return Err(Error::Identity);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn lock_lasts_until_the_owner_closes_its_handle() {
    let path = std::env::temp_dir().join(format!("ctl-mesh-{}.lock", Uuid::new_v4()));
    let held = lock(&path).unwrap();
    assert!(matches!(lock(&path), Err(Error::Conflict)));
    drop(held);
    drop(lock(&path).unwrap());
    fs::remove_file(&path).unwrap();
  }
}
