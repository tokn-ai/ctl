//! Identify the executable a future cold start would use for rollback.
use std::{
  fs, io,
  path::{Path, PathBuf},
  sync::OnceLock,
  time::SystemTime,
};

#[derive(PartialEq, Eq)]
struct Identity {
  device: u64,
  file: u64,
  length: u64,
  modified: SystemTime,
}

impl Identity {
  fn at(path: &Path) -> io::Result<Self> {
    #[cfg(unix)]
    let (device, file, metadata) = {
      use std::os::unix::fs::MetadataExt;
      let metadata = fs::metadata(path)?;
      (metadata.dev(), metadata.ino(), metadata)
    };
    #[cfg(windows)]
    let (device, file, metadata) = {
      use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
      use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
      };
      let handle = fs::File::options().access_mode(0).open(path)?;
      let mut info = BY_HANDLE_FILE_INFORMATION::default();
      // SAFETY: handle stays open and info is a writable structure of the required size.
      if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
      }
      let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
      (
        u64::from(info.dwVolumeSerialNumber),
        index,
        handle.metadata()?,
      )
    };
    Ok(Self {
      device,
      file,
      length: metadata.len(),
      modified: metadata.modified()?,
    })
  }
}

struct Installed {
  path: PathBuf,
  identity: Identity,
}

impl Installed {
  fn capture(path: &Path) -> io::Result<Self> {
    let path = path.canonicalize()?;
    let identity = Identity::at(&path)?;
    Ok(Self { path, identity })
  }

  fn verified_path(&self) -> io::Result<&Path> {
    match Identity::at(&self.path) {
      Ok(current) if current == self.identity => Ok(&self.path),
      Ok(_) => Err(io::Error::other(
        "running daemon executable changed on disk; keep the previous build installed for rollback",
      )),
      Err(error) => Err(io::Error::new(
        error.kind(),
        format!("previous daemon executable unavailable for rollback: {error}"),
      )),
    }
  }
}

static RUNNING: OnceLock<io::Result<Installed>> = OnceLock::new();

pub(in crate::daemon) fn remember_running_executable() {
  // An unreadable install can serve the desktop. Only a supervised upgrade
  // requires proof that the running executable is still available.
  RUNNING.get_or_init(|| Installed::capture(&std::env::current_exe()?));
}

pub(super) fn fallback_executable() -> io::Result<PathBuf> {
  let installed = RUNNING
    .get()
    .ok_or_else(|| io::Error::other("running daemon executable was not recorded"))?
    .as_ref()
    .map_err(|e| {
      io::Error::new(
        e.kind(),
        format!("could not identify rollback executable: {e}"),
      )
    })?;
  installed.verified_path().map(Path::to_owned)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn refuses_a_replaced_executable_with_matching_length_and_write_time() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let original = dir.path().join("agent");
    let replacement = dir.path().join("replacement");
    fs::write(&original, b"first")?;
    let installed = Installed::capture(&original)?;
    assert_eq!(installed.verified_path()?, original.canonicalize()?);
    fs::write(&replacement, b"other")?;
    fs::File::options()
      .write(true)
      .open(&replacement)?
      .set_modified(installed.identity.modified)?;
    fs::rename(replacement, original)?;
    assert!(installed.verified_path().is_err());
    Ok(())
  }

  #[test]
  fn refuses_an_overwritten_or_removed_executable() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("agent");
    fs::write(&path, b"old")?;
    let installed = Installed::capture(&path)?;
    fs::write(&path, b"updated")?;
    assert!(installed.verified_path().is_err());
    fs::remove_file(path)?;
    assert_eq!(
      installed.verified_path().unwrap_err().kind(),
      io::ErrorKind::NotFound
    );
    Ok(())
  }
}
