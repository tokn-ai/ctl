//! Host driver capabilities for interleaved 48 kHz stereo signed 16-bit little-endian PCM.
use ctream_proto::{AudioApplication, AudioCaptureSource};
use std::{future::Future, io};

/// A driver discovers and opens playback streams and a session-owned virtual input.
pub trait AudioDriver {
  type Recording: Recording;
  type Microphone: Microphone;

  fn applications(&self) -> impl Future<Output = io::Result<Vec<AudioApplication>>> + Send;
  fn capture(
    &self,
    source: AudioCaptureSource,
  ) -> impl Future<Output = io::Result<Self::Recording>> + Send;
  fn microphone(&self) -> impl Future<Output = io::Result<Self::Microphone>> + Send;
}

/// Capture of the selected output. Closing the reader releases its host resources.
pub trait Recording {
  fn read(&mut self, pcm: &mut [u8]) -> impl Future<Output = io::Result<usize>> + Send;
  fn close(&mut self) -> impl Future<Output = io::Result<()>> + Send;
}

/// Input device that host applications can select by its published source name.
pub trait Microphone {
  fn source_name(&self) -> &str;
  fn write_all(&mut self, pcm: &[u8]) -> impl Future<Output = io::Result<()>> + Send;
  fn close(&mut self) -> impl Future<Output = io::Result<()>> + Send;
}
