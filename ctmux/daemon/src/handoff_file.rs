//! Anonymous, bounded storage shared with a same-process exec successor.

use crate::{session::handoff::MAX_CHECKPOINT_BYTES, unix_fd::duplicate};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, fchmod, fcntl_getfl, openat, unlinkat};
use rustix::io::fcntl_dupfd_cloexec;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd as _, RawFd};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

const MAGIC: [u8; 8] = *b"CTMUXHF1";
const PREFIX_BYTES: usize = MAGIC.len() + size_of::<u32>();
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_FILE_BYTES: usize = PREFIX_BYTES + MAX_HEADER_BYTES + MAX_CHECKPOINT_BYTES;

pub(crate) struct HandoffFile(File);

impl HandoffFile {
  pub(crate) fn new(runtime_directory: &Path) -> io::Result<Self> {
    let directory = File::from(openat(
      CWD,
      runtime_directory,
      OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
      Mode::empty(),
    )?);
    let metadata = directory.metadata()?;
    if metadata.uid() != rustix::process::getuid().as_raw() || metadata.mode() & 0o077 != 0 {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "ctmuxd handoff requires a private runtime directory",
      ));
    }
    let name = format!(".handoff-{}", uuid::Uuid::new_v4().simple());
    let mode = Mode::RUSR | Mode::WUSR;
    let file = File::from(openat(
      &directory,
      name.as_str(),
      OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
      mode,
    )?);
    // Unlink before writing even the header. The descriptor lifetime owns
    // all checkpoint bytes on both the exec and returned-error paths.
    unlinkat(&directory, name.as_str(), AtFlags::empty())?;
    fchmod(&file, mode)?;
    let file = if file.as_raw_fd() < 3 {
      File::from(fcntl_dupfd_cloexec(&file, 3)?)
    } else {
      file
    };
    Ok(Self(file))
  }

  pub(crate) fn write_header(&mut self, header: impl Serialize) -> io::Result<()> {
    let encoded = serde_json::to_vec(&header).map_err(io::Error::other)?;
    if encoded.len() > MAX_HEADER_BYTES {
      return Err(invalid("ctmuxd handoff header exceeds its byte limit"));
    }
    let len = u32::try_from(encoded.len()).expect("bounded header length fits u32");
    self.0.write_all(&MAGIC)?;
    self.0.write_all(&len.to_le_bytes())?;
    self.0.write_all(&encoded)
  }

  pub(crate) fn as_file_mut(&mut self) -> &mut File {
    &mut self.0
  }

  /// Verify the entire file bound before the caller makes it inheritable.
  pub(crate) fn finish(mut self) -> io::Result<File> {
    read_header_length(&mut self.0)?;
    self.0.rewind()?;
    Ok(self.0)
  }
}

/// Consume an inherited slot only after validating the file and header. The
/// caller owns this slot exclusively during bootstrap and must reserve its
/// original number against claims elsewhere in the handoff manifest.
pub(crate) fn read_inherited<T: DeserializeOwned>(raw: RawFd) -> io::Result<(T, File)> {
  if raw < 3 {
    return Err(invalid("ctmuxd handoff descriptor must be at least 3"));
  }
  let mut file = duplicate(raw)?;
  let len = read_header_length(&mut file)?;
  let mut header = vec![0; len];
  file.read_exact(&mut header)?;
  let header = serde_json::from_slice(&header).map_err(io::Error::other)?;
  nix::unistd::close(raw).map_err(io::Error::from)?;
  Ok((header, file))
}

fn read_header_length(file: &mut File) -> io::Result<usize> {
  let metadata = file.metadata()?;
  let flags = fcntl_getfl(&*file)?;
  if !metadata.is_file()
    || metadata.nlink() != 0
    || metadata.uid() != rustix::process::getuid().as_raw()
    || metadata.mode() & 0o7777 != 0o600
    || flags.intersection(OFlags::ACCMODE) != OFlags::RDWR
    || flags.contains(OFlags::APPEND)
  {
    return Err(invalid("ctmuxd handoff requires a private anonymous file"));
  }
  if metadata.len() > MAX_FILE_BYTES as u64 {
    return Err(invalid("ctmuxd handoff exceeds its byte limit"));
  }
  file.rewind()?;
  let mut magic = [0; MAGIC.len()];
  let mut encoded_len = [0; size_of::<u32>()];
  file.read_exact(&mut magic)?;
  file.read_exact(&mut encoded_len)?;
  let len = u32::from_le_bytes(encoded_len) as usize;
  if magic != MAGIC || !(1..=MAX_HEADER_BYTES).contains(&len) {
    return Err(invalid("invalid ctmuxd handoff header framing"));
  }
  let body = metadata.len().saturating_sub((PREFIX_BYTES + len) as u64);
  if !(1..=MAX_CHECKPOINT_BYTES as u64).contains(&body) {
    return Err(invalid("ctmuxd handoff checkpoint length is out of bounds"));
  }
  Ok(len)
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
  use super::*;
  use rustix::io::{FdFlags, fcntl_getfd};
  use std::fs::{self, DirBuilder, OpenOptions};
  use std::os::fd::IntoRawFd as _;
  use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
  use std::path::PathBuf;

  struct Scratch(PathBuf);

  impl Scratch {
    fn new() -> Self {
      let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ctmux-handoff-file");
      fs::create_dir_all(&root).unwrap();
      let path = root.join(uuid::Uuid::new_v4().simple().to_string());
      DirBuilder::new().mode(0o700).create(&path).unwrap();
      Self(path)
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn anonymous_handoff_leaves_the_checkpoint_ready_to_read() {
    let scratch = Scratch::new();
    let mut staged = HandoffFile::new(&scratch.0).unwrap();
    assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
    staged.write_header(17).unwrap();
    staged.as_file_mut().write_all(b"{}").unwrap();
    let file = staged.finish().unwrap();
    assert!(fcntl_getfd(&file).unwrap().contains(FdFlags::CLOEXEC));
    let (header, mut file): (u32, _) = read_inherited(file.into_raw_fd()).unwrap();
    let mut state = String::new();
    file.read_to_string(&mut state).unwrap();
    assert_eq!(header, 17);
    assert_eq!(state, "{}");
    assert!(fcntl_getfd(file).unwrap().contains(FdFlags::CLOEXEC));
    assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
  }

  #[test]
  fn refuses_linked_files_and_checks_total_size_before_inheritance() {
    let scratch = Scratch::new();
    let linked = OpenOptions::new()
      .create_new(true)
      .read(true)
      .write(true)
      .mode(0o600)
      .open(scratch.0.join("linked"))
      .unwrap();
    assert_eq!(
      read_inherited::<u32>(linked.as_raw_fd())
        .unwrap_err()
        .kind(),
      io::ErrorKind::InvalidData
    );
    assert_eq!(linked.metadata().unwrap().nlink(), 1);

    let mut staged = HandoffFile::new(&scratch.0).unwrap();
    staged.write_header(17).unwrap();
    let state = staged.as_file_mut();
    let body_start = state.stream_position().unwrap();
    state
      .set_len(body_start + MAX_CHECKPOINT_BYTES as u64 + 1)
      .unwrap();
    assert_eq!(
      staged.finish().unwrap_err().kind(),
      io::ErrorKind::InvalidData
    );
  }
}
