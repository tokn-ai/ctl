use std::{
  io::{self, Cursor, Read},
  sync::mpsc::{self, Receiver, TrySendError},
  thread::{self, JoinHandle},
};
use tokio::sync::watch;

const CHUNK_BYTES: usize = 8192;
const QUEUED_CHUNKS: usize = 16;

pub(super) struct MonitoredInput {
  pub requests: Requests,
  pub saturated: watch::Receiver<bool>,
  pub reader: JoinHandle<io::Result<()>>,
}

pub(super) struct Requests {
  chunks: Receiver<Box<[u8]>>,
  current: Cursor<Box<[u8]>>,
}

impl Read for Requests {
  fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
    if bytes.is_empty() {
      return Ok(0);
    }
    if self.current.position() == self.current.get_ref().len() as u64 {
      let Ok(chunk) = self.chunks.recv() else {
        return Ok(0);
      };
      self.current = Cursor::new(chunk);
    }
    self.current.read(bytes)
  }
}

/// Read ahead so SSH/stdin EOF can release a timed hold while the session is
/// waiting for its action receipt. Signal before blocking on a full queue,
/// since the reader cannot detect peer closure again until space is available.
pub(super) fn monitor(mut input: impl Read + Send + 'static) -> io::Result<MonitoredInput> {
  let (sender, chunks) = mpsc::sync_channel(QUEUED_CHUNKS);
  let (pressure, saturated) = watch::channel(false);
  let reader = thread::Builder::new()
    .name("ctream-sdk-input".into())
    .spawn(move || {
      let mut bytes = [0; CHUNK_BYTES];
      loop {
        let count = match input.read(&mut bytes) {
          Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
          result => result?,
        };
        if count == 0 {
          return Ok(());
        }
        match sender.try_send(Box::from(&bytes[..count])) {
          Ok(()) => {}
          Err(TrySendError::Full(chunk)) => {
            pressure.send_replace(true);
            if sender.send(chunk).is_err() {
              return Ok(());
            }
            pressure.send_replace(false);
          }
          Err(TrySendError::Disconnected(_)) => return Ok(()),
        }
      }
    })?;
  Ok(MonitoredInput {
    requests: Requests {
      chunks,
      current: Cursor::new(Box::default()),
    },
    saturated,
    reader,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::{io::Write, time::Duration};

  #[tokio::test]
  async fn full_queue_interrupts_holds_and_preserves_all_pipelined_bytes() {
    let expected = b"{\"operation\":\"capabilities\"}\n".repeat(CHUNK_BYTES);
    let mut input = monitor(Cursor::new(expected.clone())).unwrap();
    // No further reads are possible while a hold is executing. The sender
    // must report saturation before it gets a chance to observe the EOF.
    assert!(
      *tokio::time::timeout(
        Duration::from_secs(2),
        input.saturated.wait_for(|full| *full)
      )
      .await
      .unwrap()
      .unwrap()
    );
    let mut output = Vec::new();
    input.requests.read_to_end(&mut output).unwrap();
    input.reader.join().unwrap().unwrap();
    assert_eq!(output, expected);
  }

  #[tokio::test]
  async fn eof_without_a_backlog_interrupts_a_hold() {
    let (reader, mut writer) = io::pipe().unwrap();
    let mut input = monitor(reader).unwrap();
    writer.write_all(b"hold\n").unwrap();
    let mut command = [0; 5];
    input.requests.read_exact(&mut command).unwrap();
    assert_eq!(&command, b"hold\n");
    assert!(!*input.saturated.borrow());
    drop(writer);
    assert!(
      tokio::time::timeout(
        Duration::from_secs(2),
        input.saturated.wait_for(|full| *full)
      )
      .await
      .unwrap()
      .is_err()
    );
    input.reader.join().unwrap().unwrap();
  }
}
