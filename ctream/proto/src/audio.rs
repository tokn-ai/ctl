//! Independent native audio lanes carry interleaved 48 kHz stereo S16LE PCM.
use serde::{Deserialize, Serialize};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
pub const FRAME_BYTES: usize = 2 * CHANNELS as usize;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AudioApplication {
  pub process_id: u32,
  pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AudioCaptureSource {
  System,
  Application { process_id: u32 },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct AudioStarted {
  pub format: String,
  pub sample_rate_hz: u32,
  pub channels: u32,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub source_name: Option<String>,
}

impl AudioStarted {
  pub fn new(source_name: Option<String>) -> Self {
    Self {
      format: "s16le".into(),
      sample_rate_hz: SAMPLE_RATE,
      channels: CHANNELS,
      source_name,
    }
  }

  pub fn supported(&self) -> bool {
    self.format == "s16le" && self.sample_rate_hz == SAMPLE_RATE && self.channels == CHANNELS
  }
}
