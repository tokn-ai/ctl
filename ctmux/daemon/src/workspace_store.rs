//! Bounded, private storage for the workspace restored by a cold start.

use ctl_core::private_fs;
#[cfg(test)]
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::ffi::OsStr;
#[cfg(test)]
use std::ffi::OsString;
#[cfg(any(windows, test))]
use std::fs;
use std::fs::{File, Metadata};
use std::io::{self, Read};
#[cfg(test)]
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[cfg(all(unix, test))]
use rustix::fs::renameat;
#[cfg(unix)]
use rustix::fs::{AtFlags, CWD, Mode, OFlags, openat, unlinkat};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;

pub(crate) const MAX_WORKSPACE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Store {
  path: PathBuf,
}

impl Store {
  pub(crate) fn new(path: PathBuf) -> Self {
    Self { path }
  }

  pub(crate) fn load<T: DeserializeOwned>(&self) -> io::Result<Option<T>> {
    let (parent, name) = self.location()?;
    let directory = match Directory::open(parent) {
      Ok(directory) => directory,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
      Err(error) => return Err(error),
    };
    let Some(file) = directory.open_existing(name)? else {
      return Ok(None);
    };
    let len = file.metadata()?.len();
    if len > MAX_WORKSPACE_BYTES {
      return Err(size_limit());
    }
    let mut encoded = Vec::with_capacity(usize::try_from(len).map_err(io::Error::other)?);
    file
      .take(MAX_WORKSPACE_BYTES + 1)
      .read_to_end(&mut encoded)?;
    if encoded.len() as u64 > MAX_WORKSPACE_BYTES {
      return Err(size_limit());
    }
    serde_json::from_slice(&encoded)
      .map(Some)
      .map_err(io::Error::from)
  }

  /// Retires the old inline checkpoint after the history transaction commits.
  pub(crate) fn retire(&self) -> io::Result<()> {
    let (parent, name) = self.location()?;
    let directory = match Directory::open(parent) {
      Ok(directory) => directory,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
      Err(error) => return Err(error),
    };
    if directory.open_existing(name)?.is_some() {
      directory.remove(name)?;
      directory.sync()?;
    }
    Ok(())
  }

  #[cfg(test)]
  pub(crate) fn save(&self, workspace: &impl Serialize) -> io::Result<()> {
    let (parent, name) = self.location()?;
    ensure_directory(parent)?;
    let directory = Directory::open(parent)?;
    drop(directory.open_existing(name)?);

    let temporary_name = OsString::from(format!(".workspace-next-{}", uuid::Uuid::new_v4()));
    let file = directory.create(&temporary_name)?;
    let temporary = Temporary {
      directory: &directory,
      name: temporary_name,
    };
    let mut writer = BoundedWriter {
      inner: BufWriter::new(file),
      remaining: MAX_WORKSPACE_BYTES,
    };
    serde_json::to_writer(&mut writer, workspace).map_err(io::Error::from)?;
    writer.flush()?;
    writer.inner.get_ref().sync_all()?;
    drop(writer);

    directory.publish(&temporary.name, name)?;
    directory.sync()
  }

  fn location(&self) -> io::Result<(&Path, &OsStr)> {
    self
      .path
      .parent()
      .filter(|parent| !parent.as_os_str().is_empty())
      .zip(self.path.file_name())
      .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid workspace file path"))
  }
}

struct Directory {
  #[cfg(unix)]
  file: File,
  #[cfg(windows)]
  path: PathBuf,
}

impl Directory {
  fn open(path: &Path) -> io::Result<Self> {
    #[cfg(unix)]
    {
      // A held directory descriptor pins the private directory while it is
      // read, published, and synchronized, even if an ancestor is replaced.
      let file = File::from(openat(
        CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
      )?);
      let metadata = file.metadata()?;
      if !private_fs::is_directory(&metadata) || metadata.mode() & 0o077 != 0 {
        return Err(permission(
          "workspace directory must be private and owned by the current user",
        ));
      }
      Ok(Self { file })
    }
    #[cfg(windows)]
    {
      if !private_fs::is_directory(&fs::symlink_metadata(path)?) {
        return Err(permission("invalid workspace directory"));
      }
      Ok(Self { path: path.into() })
    }
  }

  fn open_existing(&self, name: &OsStr) -> io::Result<Option<File>> {
    #[cfg(unix)]
    let opened = openat(
      &self.file,
      name,
      OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
      Mode::empty(),
    )
    .map(File::from)
    .map_err(io::Error::from);
    #[cfg(windows)]
    let opened = private_fs::options().read(true).open(self.path.join(name));

    match opened {
      Ok(file) => {
        if !private_file(&file.metadata()?) {
          return Err(permission(
            "workspace file must be private and owned by the current user",
          ));
        }
        Ok(Some(file))
      }
      Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
      Err(error) => Err(error),
    }
  }

  #[cfg(test)]
  fn create(&self, name: &OsStr) -> io::Result<File> {
    #[cfg(unix)]
    return Ok(File::from(openat(
      &self.file,
      name,
      OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
      Mode::RUSR | Mode::WUSR,
    )?));
    #[cfg(windows)]
    return private_fs::options()
      .write(true)
      .create_new(true)
      .open(self.path.join(name));
  }

  #[cfg(test)]
  fn publish(&self, temporary: &OsStr, name: &OsStr) -> io::Result<()> {
    #[cfg(unix)]
    return Ok(renameat(&self.file, temporary, &self.file, name)?);
    #[cfg(windows)]
    return fs::rename(self.path.join(temporary), self.path.join(name));
  }

  fn sync(&self) -> io::Result<()> {
    #[cfg(unix)]
    return self.file.sync_all();
    #[cfg(windows)]
    return private_fs::sync_directory(&self.path);
  }

  fn remove(&self, name: &OsStr) -> io::Result<()> {
    #[cfg(unix)]
    let result = unlinkat(&self.file, name, AtFlags::empty()).map_err(io::Error::from);
    #[cfg(windows)]
    let result = fs::remove_file(self.path.join(name));
    match result {
      Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
      result => result,
    }
  }
}

#[cfg(test)]
struct Temporary<'a> {
  directory: &'a Directory,
  name: OsString,
}

#[cfg(test)]
impl Drop for Temporary<'_> {
  fn drop(&mut self) {
    let _ = self.directory.remove(&self.name);
  }
}

#[cfg(test)]
fn ensure_directory(path: &Path) -> io::Result<()> {
  match fs::symlink_metadata(path) {
    Ok(_) => return Ok(()),
    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
    Err(error) => return Err(error),
  }
  let parent = path.parent().ok_or_else(|| {
    io::Error::new(
      io::ErrorKind::InvalidInput,
      "workspace directory has no parent",
    )
  })?;
  let parent = if parent.as_os_str().is_empty() {
    Path::new(".")
  } else {
    parent
  };
  ensure_directory(parent)?;
  match private_fs::create_directory(path) {
    Ok(()) => private_fs::sync_directory(parent),
    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
    Err(error) => Err(error),
  }
}

fn private_file(metadata: &Metadata) -> bool {
  #[cfg(unix)]
  if metadata.nlink() != 1 {
    return false;
  }
  private_fs::is_private_file(metadata)
}

#[cfg(test)]
struct BoundedWriter<W> {
  inner: W,
  remaining: u64,
}

#[cfg(test)]
impl<W: Write> Write for BoundedWriter<W> {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    if bytes.len() as u64 > self.remaining {
      return Err(size_limit());
    }
    let written = self.inner.write(bytes)?;
    self.remaining -= written as u64;
    Ok(written)
  }

  fn flush(&mut self) -> io::Result<()> {
    self.inner.flush()
  }
}

fn permission(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn size_limit() -> io::Error {
  io::Error::new(
    io::ErrorKind::InvalidData,
    "workspace file exceeds its size limit",
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  struct Scratch(PathBuf);

  impl Scratch {
    fn new() -> Self {
      let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ctmux-workspace-store");
      fs::create_dir_all(&root).unwrap();
      let path = root.join(uuid::Uuid::new_v4().simple().to_string());
      private_fs::create_directory(&path).unwrap();
      Self(path)
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn workspace_round_trips_and_replaces() {
    let scratch = Scratch::new();
    let path = scratch.0.join("nested").join("workspace.json");
    let store = Store::new(path.clone());
    assert_eq!(store.load::<Vec<u8>>().unwrap(), None);
    store.save(&vec![1_u8, 2]).unwrap();
    assert_eq!(store.load::<Vec<u8>>().unwrap(), Some(vec![1, 2]));
    store.save(&vec![3_u8]).unwrap();
    assert_eq!(store.load::<Vec<u8>>().unwrap(), Some(vec![3]));
    assert!(private_file(&fs::symlink_metadata(path).unwrap()));
  }

  #[test]
  fn failed_write_leaves_previous_workspace_and_cleans_up() {
    struct Broken;
    impl Serialize for Broken {
      fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{Error as _, SerializeSeq as _};
        let mut seq = serializer.serialize_seq(Some(2))?;
        seq.serialize_element(&1)?;
        Err(S::Error::custom("fixture failure"))
      }
    }

    let scratch = Scratch::new();
    let store = Store::new(scratch.0.join("workspace.json"));
    store.save(&"previous").unwrap();
    assert!(store.save(&Broken).is_err());
    assert_eq!(store.load::<String>().unwrap().as_deref(), Some("previous"));
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
  }

  #[test]
  fn bounds_workspace_reads_and_writes() {
    let scratch = Scratch::new();
    let path = scratch.0.join("workspace.json");
    let store = Store::new(path.clone());
    private_fs::options()
      .write(true)
      .create_new(true)
      .open(path)
      .unwrap()
      .set_len(MAX_WORKSPACE_BYTES + 1)
      .unwrap();
    assert_eq!(
      store.load::<String>().unwrap_err().kind(),
      io::ErrorKind::InvalidData
    );

    let mut writer = BoundedWriter {
      inner: Vec::new(),
      remaining: 2,
    };
    writer.write_all(b"ok").unwrap();
    assert_eq!(
      writer.write_all(b"!").unwrap_err().kind(),
      io::ErrorKind::InvalidData
    );
    assert_eq!(writer.inner, b"ok");
  }

  #[cfg(unix)]
  #[test]
  fn refuses_links_and_public_permissions() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let scratch = Scratch::new();
    let path = scratch.0.join("workspace.json");
    let target = scratch.0.join("physical.json");
    let store = Store::new(path.clone());
    let physical_store = Store::new(target.clone());
    physical_store.save(&"unchanged").unwrap();

    symlink(&target, &path).unwrap();
    assert!(store.load::<String>().is_err());
    assert!(store.save(&"untrusted").is_err());
    fs::remove_file(&path).unwrap();

    fs::hard_link(&target, &path).unwrap();
    assert!(store.load::<String>().is_err());
    assert!(store.save(&"untrusted").is_err());
    fs::remove_file(&path).unwrap();
    assert_eq!(
      physical_store.load::<String>().unwrap().as_deref(),
      Some("unchanged")
    );

    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(physical_store.load::<String>().is_err());
    assert!(physical_store.save(&"untrusted").is_err());

    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(store.load::<String>().is_err());
    assert!(store.save(&"untrusted").is_err());
  }
}
