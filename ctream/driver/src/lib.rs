//! Capability contracts shared by official and user-supplied ctream drivers.
//!
//! A driver opens a session for its own target type. Implement only the
//! capabilities that session supports; a capture driver need not implement input
//! or discovery. A user crate can expose separate `capture` and `input` modules
//! using these same contracts without depending on an official driver crate.
//!
//! These are Rust composition interfaces. The host application chooses drivers
//! and adapts their capabilities to its transport and supported wire targets.

pub mod audio;
mod lifetime;
mod pacing;
#[cfg(target_os = "linux")]
pub mod x11;

pub use lifetime::{CaptureCancellation, CaptureLifetime};
pub use pacing::FramePacer;

#[derive(Default)]
pub struct Frame<B = Vec<u8>> {
  pub size: [usize; 2],
  pub pixels: B,
}

use ctream_proto::Window;
use std::{
  io::{self, Write},
  time::Duration,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Open a command for one Wayland display. Bundled ctream helpers share the
/// agent's directory, including when the daemon starts from a different shell.
#[cfg(target_os = "linux")]
pub fn wayland_command(display: u32, name: &str) -> std::process::Command {
  use std::{path::Path, process::Command};

  let companion = match name {
    "ctream-wayland-input" | "ctream-wayland-window" => std::env::current_exe()
      .ok()
      .and_then(|executable| executable.parent().map(|directory| directory.join(name)))
      .filter(|path| path.is_file()),
    _ => None,
  };
  let mut command = Command::new(companion.as_deref().unwrap_or_else(|| Path::new(name)));
  command
    .env_remove("WAYLAND_SOCKET")
    .env("WAYLAND_DISPLAY", format!("wayland-{display}"));
  command
}

/// A delegated child agent explicitly reported failure. Other exit codes,
/// including a launcher's general failure, cannot attest to a driver's result.
pub const DELEGATED_FAILURE_EXIT: u8 = 65;

/// The Wayland worker rejected the complete input batch before delivering it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedKey(String);

impl UnsupportedKey {
  pub const ACK_PREFIX: &'static str = "unsupported-key ";
  pub const ACK_LIMIT: usize = Self::ACK_PREFIX.len() + 121 + 1;
  const MESSAGE_PREFIX: &'static str = "unsupported Wayland key: ";

  fn parse_name(name: &str) -> Option<Self> {
    (!name.is_empty()
      && name.len() <= 121
      && name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    .then(|| Self(name.to_owned()))
  }

  pub fn from_ack(line: &str) -> Option<Self> {
    Self::parse_name(line.strip_prefix(Self::ACK_PREFIX)?.strip_suffix('\n')?)
  }

  pub fn from_message(message: &str) -> Option<Self> {
    Self::parse_name(message.strip_prefix(Self::MESSAGE_PREFIX)?)
  }

  pub fn from_error(error: &io::Error) -> Option<&Self> {
    error.get_ref()?.downcast_ref()
  }

  pub fn name(&self) -> &str {
    &self.0
  }

  pub fn into_error(self) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, self)
  }
}

impl std::fmt::Display for UnsupportedKey {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "{}{}", Self::MESSAGE_PREFIX, self.0)
  }
}

impl std::error::Error for UnsupportedKey {}

/// A mutation reached the next layer, but its outcome could not be confirmed.
#[derive(Debug)]
pub struct UnconfirmedDelivery(io::Error);

impl UnconfirmedDelivery {
  pub fn error(error: io::Error) -> io::Error {
    if Self::is(&error) {
      return error;
    }
    io::Error::new(error.kind(), Self(error))
  }

  pub fn is(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Self>())
  }
}

impl std::fmt::Display for UnconfirmedDelivery {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    self.0.fmt(f)
  }
}

impl std::error::Error for UnconfirmedDelivery {
  fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
    Some(&self.0)
  }
}

/// Source-side capture cadence. Timed providers default to their legacy 8 FPS;
/// native event-driven sources may use a different default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureOptions {
  max_fps: u16,
}

impl CaptureOptions {
  pub fn new(max_fps: u16) -> Result<Self> {
    if !(1..=120).contains(&max_fps) {
      return Err(
        io::Error::new(
          io::ErrorKind::InvalidInput,
          "capture frame rate must be between 1 and 120 FPS",
        )
        .into(),
      );
    }
    Ok(Self { max_fps })
  }

  pub fn max_fps(self) -> u16 {
    self.max_fps
  }

  pub fn interval(self) -> Duration {
    Duration::from_secs(1) / u32::from(self.max_fps)
  }
}

impl Default for CaptureOptions {
  fn default() -> Self {
    Self { max_fps: 8 }
  }
}

/// Opens a session without imposing capabilities or a platform-specific target.
///
/// Associated targets may be owned structures or borrowed types such as `str`.
/// A session must own any target information it needs after `open` returns.
pub trait Driver {
  type Target: ?Sized;
  type Session;

  fn open(&self, target: &Self::Target) -> Result<Self::Session>;
}

pub trait DiscoverWindows {
  fn windows(&self) -> Result<Vec<Window>>;
}

/// An owned capture resource writing bytes in the format agreed with its host adapter.
pub trait CaptureSource {
  fn run<W: Write + Send>(self, output: &mut W, lifetime: &CaptureLifetime) -> Result<()>;
}

pub trait CaptureDisplay {
  type Source: CaptureSource;

  fn capture_display(&self) -> Result<Self::Source>;

  /// Override to configure source cadence. Event-driven and custom sources may
  /// retain their native rate; the host also caps encoded frame delivery.
  fn capture_display_with_options(&self, _options: CaptureOptions) -> Result<Self::Source> {
    self.capture_display()
  }
}

pub trait CaptureWindow {
  type Source: CaptureSource;

  fn capture_window(&self, id: &str) -> Result<Self::Source>;

  fn capture_window_with_options(
    &self,
    id: &str,
    _options: CaptureOptions,
  ) -> Result<Self::Source> {
    self.capture_window(id)
  }
}

/// An input endpoint. Current helper adapters inherit the host's standard IO.
pub trait InputSource {
  fn run(self) -> Result<()>;

  /// Drive the same synchronized backend over private pipes. The host can
  /// arbitrate an event and wait for native completion before admitting a peer.
  fn run_piped(self, _input: io::PipeReader, _output: io::PipeWriter) -> Result<()>
  where
    Self: Sized,
  {
    Err(io::Error::new(io::ErrorKind::Unsupported, "piped input is unavailable").into())
  }

  /// Run the 1.1.14 input endpoint, including driver acknowledgements.
  fn run_synchronized(self) -> Result<()>
  where
    Self: Sized,
  {
    Err(
      io::Error::new(
        io::ErrorKind::Unsupported,
        "input synchronization is unavailable",
      )
      .into(),
    )
  }
}

pub trait ForwardInput {
  type Input: InputSource;

  fn input(&self) -> Result<Self::Input>;
}

/// Positional input scoped to an individual window selected within a session.
pub trait ForwardWindowInput {
  type Input: InputSource;

  fn input_window(&self, id: &str) -> Result<Self::Input>;
}

#[derive(Clone, Copy)]
pub enum ControlOperation {
  Inspect { bounds: bool },
  Act,
}

pub trait ControlSource {
  fn run(self, operation: ControlOperation) -> Result<()>;
}

pub trait AccessibleControls {
  type Controls: ControlSource;

  fn controls(&self, id: &str) -> Result<Self::Controls>;
}
