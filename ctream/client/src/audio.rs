//! Host-account audio streams over independent, cancellable agent channels.
use crate::{
  Query, Session,
  media::read_start,
  transport::{Cancellation, Channel, Transport, unsupported_operation},
};
use ctream_proto::{AUDIO_VERSION, AudioApplication, AudioCaptureSource, AudioStarted};
use std::io::{self, BufReader, Read, Write};

struct Applications;

fn audio_error(error: io::Error) -> io::Error {
  if unsupported_operation(&error) {
    return io::Error::new(
      io::ErrorKind::Unsupported,
      format!("update ctream-agent on the Linux host for audio (ctream_agent {AUDIO_VERSION})"),
    );
  }
  error
}

impl Query for Applications {
  type Reply = Vec<AudioApplication>;

  fn arguments(&self) -> io::Result<Vec<String>> {
    Ok(vec![AUDIO_VERSION.into(), "audio-applications".into()])
  }
}

struct Lane<R, W> {
  reader: BufReader<R>,
  writer: Option<W>,
  cancellation: Cancellation,
}

impl<R: Read, W> Lane<R, W> {
  fn start(channel: Channel<R, W>) -> io::Result<(Self, AudioStarted)> {
    let mut lane = Self {
      reader: BufReader::new(channel.reader),
      writer: Some(channel.writer),
      cancellation: channel.cancellation,
    };
    let started: AudioStarted = read_start(&mut lane.reader)?;
    if !started.supported() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "unexpected host PCM format",
      ));
    }
    Ok((lane, started))
  }
}

impl<R, W> Drop for Lane<R, W> {
  fn drop(&mut self) {
    // Signal EOF before starting the transport's bounded process cleanup.
    drop(self.writer.take());
    self.cancellation.cancel();
  }
}

pub struct AudioCapture<R, W>(Lane<R, W>);

impl<R, W> AudioCapture<R, W> {
  pub fn cancellation(&self) -> Cancellation {
    self.0.cancellation.clone()
  }
}

impl<R: Read, W> Read for AudioCapture<R, W> {
  fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
    self.0.reader.read(buffer)
  }
}

pub struct AudioMicrophone<R, W> {
  lane: Lane<R, W>,
  source_name: String,
}

impl<R, W> AudioMicrophone<R, W> {
  /// Host source name that applications can select as their microphone.
  pub fn source_name(&self) -> &str {
    &self.source_name
  }

  pub fn cancellation(&self) -> Cancellation {
    self.lane.cancellation.clone()
  }
}

impl<R, W: Write> Write for AudioMicrophone<R, W> {
  fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
    self
      .lane
      .writer
      .as_mut()
      .expect("active microphone")
      .write(buffer)
  }

  fn flush(&mut self) -> io::Result<()> {
    self
      .lane
      .writer
      .as_mut()
      .expect("active microphone")
      .flush()
  }
}

impl<T: Transport> Session<T> {
  /// Active application audio sources in the remote desktop account.
  pub fn audio_applications(&self) -> io::Result<Vec<AudioApplication>> {
    self.client.query(Applications).map_err(audio_error)
  }

  /// Open a PCM reader for one host output or process. Call once per source
  /// to capture several concurrently. Dropping a reader closes its stream.
  pub fn audio_capture(
    &self,
    source: AudioCaptureSource,
  ) -> io::Result<AudioCapture<T::Reader, T::Writer>> {
    let mut args = vec![AUDIO_VERSION.into(), "audio-capture".into()];
    match source {
      AudioCaptureSource::System => args.push("system".into()),
      AudioCaptureSource::Application { process_id: 0 } => {
        return Err(io::Error::new(
          io::ErrorKind::InvalidInput,
          "invalid audio application process ID",
        ));
      }
      AudioCaptureSource::Application { process_id } => {
        args.extend(["application".into(), process_id.to_string()]);
      }
    }
    let (lane, started) = self
      .client
      .transport
      .open(&args)
      .and_then(Lane::start)
      .map_err(audio_error)?;
    if started.source_name.is_some() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "unexpected microphone handshake",
      ));
    }
    Ok(AudioCapture(lane))
  }

  /// Create a virtual microphone on the host, tied to the returned writer.
  pub fn audio_microphone(&self) -> io::Result<AudioMicrophone<T::Reader, T::Writer>> {
    let args = [AUDIO_VERSION.into(), "audio-microphone".into()];
    let (lane, started) = self
      .client
      .transport
      .open(&args)
      .and_then(Lane::start)
      .map_err(audio_error)?;
    let source_name = started
      .source_name
      .filter(|name| !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control))
      .ok_or_else(|| {
        io::Error::new(
          io::ErrorKind::InvalidData,
          "invalid virtual microphone name",
        )
      })?;
    Ok(AudioMicrophone { lane, source_name })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::{
    io::Cursor,
    sync::{
      Arc,
      atomic::{AtomicBool, Ordering},
    },
  };

  struct Input(Arc<AtomicBool>);

  impl Drop for Input {
    fn drop(&mut self) {
      self.0.store(true, Ordering::SeqCst);
    }
  }

  #[test]
  fn older_agent_audio_rejection_reports_the_required_upgrade() {
    let old = io::Error::other(
      "agent channel exited with failure\nctream-agent: usage: ctream-agent VERSION OPERATION [DISPLAY [WINDOW]]",
    );
    let error = audio_error(old);
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains(AUDIO_VERSION));
    assert_eq!(
      audio_error(io::Error::other("no audio server")).to_string(),
      "no audio server"
    );
  }

  #[test]
  fn audio_start_failure_closes_input_before_cancel_and_bounds_header_size() {
    let closed = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let header = vec![b'x'; ctream_proto::CAPTURE_STARTED_LIMIT + 1];
    let channel = Channel {
      reader: Cursor::new(header),
      writer: Input(closed.clone()),
      cancellation: Cancellation::new({
        let cancelled = cancelled.clone();
        move || {
          assert!(closed.load(Ordering::SeqCst));
          cancelled.store(true, Ordering::SeqCst);
        }
      }),
    };
    assert!(Lane::start(channel).is_err());
    assert!(cancelled.load(Ordering::SeqCst));
  }
}
