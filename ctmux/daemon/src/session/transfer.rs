//! Framing and limits shared by native hotreload transports.
use super::checkpoint::CheckpointLimits;
use std::io::{self, Read, Write};
use std::sync::{Mutex, MutexGuard};

pub(crate) const MAX_CHECKPOINT_BYTES: usize = 256 * 1024 * 1024;
pub(super) const MAX_TERMINAL_BYTES: usize = 64 * 1024 * 1024;
pub(super) fn checkpoint_timeout() -> io::Error {
  io::Error::new(
    io::ErrorKind::TimedOut,
    "ctmuxd handoff checkpoint exceeded its deadline",
  )
}

pub(super) fn pane_limits(max_encoded_bytes: usize, max_journal_bytes: usize) -> CheckpointLimits {
  CheckpointLimits {
    max_encoded_bytes,
    max_journal_bytes,
    vt: avt::StateLimits::default(),
  }
}

pub(super) fn read_section(mut reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
  let mut header = [0; 4];
  reader.read_exact(&mut header)?;
  let size = u32::from_be_bytes(header) as usize;
  if !(1..=limit).contains(&size) {
    return Err(invalid("invalid daemon handoff section length"));
  }
  let mut section = Vec::new();
  reader.take(size as u64).read_to_end(&mut section)?;
  if section.len() != size {
    return Err(invalid("truncated daemon handoff section"));
  }
  Ok(section)
}

pub(super) fn write_section(mut writer: impl Write, bytes: &[u8]) -> io::Result<()> {
  let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
  writer.write_all(&size.to_be_bytes())?;
  writer.write_all(bytes)
}

pub(super) fn try_lock<T>(mutex: &Mutex<T>) -> io::Result<MutexGuard<'_, T>> {
  mutex.try_lock().map_err(|_| {
    io::Error::new(
      io::ErrorKind::WouldBlock,
      "terminal mutation is still active",
    )
  })
}

pub(super) fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) struct BoundedWriter<W> {
  pub(super) writer: W,
  pub(super) remaining: usize,
}

impl<W: Write> Write for BoundedWriter<W> {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    if bytes.len() > self.remaining {
      return Err(invalid("daemon checkpoint byte limit exceeded"));
    }
    let written = self.writer.write(bytes)?;
    self.remaining -= written;
    Ok(written)
  }

  fn flush(&mut self) -> io::Result<()> {
    self.writer.flush()
  }
}
