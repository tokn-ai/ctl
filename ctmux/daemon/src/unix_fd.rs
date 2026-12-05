use filedescriptor::{Error, FileDescriptor};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, RawFd};

/// Duplicates a descriptor with close-on-exec set. The caller must keep the
/// source descriptor valid and prevent its number from being reused.
pub(crate) fn duplicate(fd: RawFd) -> io::Result<File> {
  FileDescriptor::dup(&RawDescriptor(fd))
    .and_then(|descriptor| descriptor.as_file())
    .map_err(|error| match error {
      Error::Dup { source, .. } | Error::Cloexec(source) | Error::Fcntl(source) => source,
      other => io::Error::other(other),
    })
}

struct RawDescriptor(RawFd);

impl AsRawFd for RawDescriptor {
  fn as_raw_fd(&self) -> RawFd {
    self.0
  }
}
