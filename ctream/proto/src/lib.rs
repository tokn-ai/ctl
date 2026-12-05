//! Shared data and wire contracts for ctream clients and agents.

use serde::{Deserialize, Serialize};
use std::fmt;

pub mod audio;
pub use audio::{AudioApplication, AudioCaptureSource, AudioStarted};
pub mod live;
pub mod video;
pub use video::{
  VideoCapabilities, VideoCodec, VideoInfo, VideoOptions, VideoQuality, VideoRequest, VideoStarted,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
  Left = 1,
  Middle = 2,
  Right = 3,
}

pub const VERSION: &str = AUDIO_VERSION;
pub const AUDIO_VERSION: &str = "1.1.23";
pub const MOUSE_GESTURE_VERSION: &str = "1.1.22";
pub const EXTENDED_INPUT_VERSION: &str = "1.1.21";
pub const ORIGINAL_SCREENSHOT_VERSION: &str = "1.1.20";
pub const DAEMON_VERSION: &str = "1.1.19";
pub const TURN_VERSION: &str = "1.1.18";
pub const LIVE_VERSION: &str = "1.1.17";
pub const TAGGED_AGENT_ID_VERSION: &str = "1.1.16";
pub const ATTRIBUTED_SESSION_VERSION: &str = "1.1.15";

/// The earliest attributed-session contract that accepts this agent label.
pub fn agent_id_version(id: &str) -> Option<&'static str> {
  if !(1..=64).contains(&id.len()) {
    return None;
  }
  if let Some((word, tag)) = id.split_once('#') {
    return (!word.is_empty()
      && word.bytes().all(|b| b.is_ascii_lowercase())
      && tag.len() == 4
      && tag
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(TAGGED_AGENT_ID_VERSION);
  }
  (id.as_bytes()[0].is_ascii_alphanumeric()
    && id
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
  .then_some(ATTRIBUTED_SESSION_VERSION)
}

/// Private macOS viewer/capture lease used to bind independently opened channels.
pub fn valid_capture_lease(lease: &str) -> bool {
  lease.len() == 32
    && lease
      .bytes()
      .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// IDs accepted by the current agent and its activity journal.
pub fn valid_agent_id(id: &str) -> bool {
  agent_id_version(id).is_some()
}

pub const INPUT_SYNC_VERSION: &str = "1.1.14";
pub const VIDEO_STREAM_VERSION: &str = "1.1.13";
pub const X11_WINDOW_INPUT_VERSION: &str = "1.1.12";
pub const MACOS_WINDOW_VERSION: &str = "1.0.11";
pub const LATENCY_VERSION: &str = "1.0.10";
pub const WINDOWS_DESKTOP_VERSION: &str = "1.0.9";
pub const CAPTURE_CATALOG_VERSION: &str = "1.0.8";
pub const CAPTURE_DRIVER_VERSION: &str = "1.0.7";
pub const WINDOWS_WINDOW_VERSION: &str = "1.0.6";
pub const WINDOWS_DISPLAY_VERSION: &str = "1.0.5";
pub const BOUNDS_VERSION: &str = "1.0.4";
pub const X11_WINDOW_VERSION: &str = "1.0.3";
pub const WAYLAND_WINDOW_VERSION: &str = "1.0.2";
pub const X11_FRAME_SIZE: [usize; 2] = [960, 540];

pub const PING_HELLO: u8 = b'!';
pub const PING_TOKEN: u8 = b'?';

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct InputCapabilities {
  pub sync: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureScope {
  Display,
  Window,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CaptureDriverInfo {
  pub id: String,
  pub name: String,
  pub scopes: Vec<CaptureScope>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSystem {
  X11,
  Wayland,
  Windows,
  Macos,
}

/// A compiled provider's capabilities, independent of any running session.
/// Custom providers declare their systems explicitly; IDs carry no semantics.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CaptureDriverDescriptor {
  #[serde(flatten)]
  pub info: CaptureDriverInfo,
  pub systems: Vec<CaptureSystem>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CaptureFormat {
  Ppm,
  FixedRgb { size: [usize; 2] },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CaptureStarted {
  pub driver: String,
  pub format: CaptureFormat,
}

pub const CAPTURE_STARTED_LIMIT: usize = 4096;

/// Provider IDs remain extensible strings, independent of the bundled catalog.
pub fn valid_capture_driver(id: &str) -> bool {
  !id.is_empty()
    && id.len() <= 128
    && id
      .bytes()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Display {
  X11(u32),
  Wayland {
    uid: u32,
    socket: String,
  },
  Windows {
    number: u32,
    name: String,
    /// Physical desktop coordinates: left, top, right, bottom.
    bounds: [i32; 4],
  },
  MacosDesktop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
  X11(u32),
  Wayland(u32),
  Windows(u32),
  /// Desktop-wide window selection. Display capture still uses a monitor.
  WindowsDesktop,
  /// Desktop-wide window selection. Full display capture is unavailable.
  MacosDesktop,
}

impl Target {
  pub const fn system(self) -> CaptureSystem {
    match self {
      Self::X11(_) => CaptureSystem::X11,
      Self::Wayland(_) => CaptureSystem::Wayland,
      Self::Windows(_) | Self::WindowsDesktop => CaptureSystem::Windows,
      Self::MacosDesktop => CaptureSystem::Macos,
    }
  }

  pub const fn window_only(self) -> bool {
    matches!(self, Self::WindowsDesktop | Self::MacosDesktop)
  }

  pub fn parse(name: &str) -> Result<Self, &'static str> {
    match name {
      "windows" => return Ok(Self::WindowsDesktop),
      "macos" => return Ok(Self::MacosDesktop),
      _ => {}
    }
    let (digits, constructor): (_, fn(u32) -> Self) = if let Some(digits) = name.strip_prefix(':') {
      (digits, Self::X11)
    } else if let Some(digits) = name.strip_prefix("wayland-") {
      (digits, Self::Wayland)
    } else if let Some(digits) = name.strip_prefix("windows-") {
      (digits, Self::Windows)
    } else {
      return Err("expected :DISPLAY, wayland-N, windows-N, windows, or macos");
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
      return Err("invalid display number");
    }
    let number = digits.parse().map_err(|_| "invalid display number")?;
    let target = constructor(number);
    if target == Self::Windows(0) {
      return Err("Windows display numbers start at 1");
    }
    Ok(target)
  }
}

impl fmt::Display for Target {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::X11(number) => write!(f, ":{number}"),
      Self::Wayland(number) => write!(f, "wayland-{number}"),
      Self::Windows(number) => write!(f, "windows-{number}"),
      Self::WindowsDesktop => f.write_str("windows"),
      Self::MacosDesktop => f.write_str("macos"),
    }
  }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Session {
  pub display: Display,
  pub class: Option<String>,
  pub selectable: bool,
}

pub const DISPLAY_VERSION: &str = "1.0.1";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Window {
  pub id: String,
  pub title: String,
  pub app_id: String,
}

/// An opaque identity for a discovered window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowId(String);

impl WindowId {
  pub fn x11_xid(value: &str) -> Option<u32> {
    let hex = value.strip_prefix("x11-")?;
    if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
      return None;
    }
    u32::from_str_radix(hex, 16).ok().filter(|&id| id != 0)
  }

  /// Bind the WindowServer ID to the selected process.
  pub fn macos(id: u32, pid: i32) -> Option<Self> {
    (id != 0 && pid > 0).then(|| Self(format!("macos-{pid}-{id}")))
  }

  pub fn as_macos(&self) -> Option<(u32, i32)> {
    Self::macos_parts(&self.0)
  }

  pub fn macos_parts(value: &str) -> Option<(u32, i32)> {
    let (pid, id) = value.strip_prefix("macos-")?.split_once('-')?;
    fn decimal<T: std::str::FromStr>(value: &str) -> Option<T> {
      let first = *value.as_bytes().first()?;
      if first == b'0' || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
      }
      value.parse().ok()
    }
    Some((decimal(id)?, decimal(pid)?))
  }
}

impl fmt::Display for WindowId {
  fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    out.write_str(&self.0)
  }
}

impl From<WindowId> for String {
  fn from(id: WindowId) -> Self {
    id.0
  }
}

pub fn valid_window_id(id: &str) -> bool {
  !id.is_empty()
    && id.len() <= 128
    && id
      .bytes()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Element {
  pub path: String,
  pub name: String,
  pub role: String,
  pub actions: Vec<String>,
  pub editable: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub bounds: Option<ControlBounds>,
}

/// Window capture coordinates expressed as fractions of the image dimensions.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct ControlBounds {
  pub x: f32,
  pub y: f32,
  pub width: f32,
  pub height: f32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Action {
  Invoke {
    path: String,
    index: usize,
    name: String,
  },
  SetText {
    path: String,
    text: String,
  },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ActionResult {
  pub applied: bool,
  pub error: Option<String>,
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn agent_ids_select_the_earliest_matching_wire_contract() {
    for id in ["Worker", "7.qa_1-x", &"x".repeat(64)] {
      assert_eq!(agent_id_version(id), Some(ATTRIBUTED_SESSION_VERSION));
      assert!(valid_agent_id(id));
    }
    for id in ["w#0000", "custom#12af", &format!("{}#ffff", "a".repeat(59))] {
      assert_eq!(agent_id_version(id), Some(TAGGED_AGENT_ID_VERSION));
      assert!(valid_agent_id(id));
    }
    for id in [
      "",
      "-abc",
      "a/b",
      "w #1234",
      "#1234",
      "W#1234",
      "w1#1234",
      "foo-bar#0123",
      "w#123",
      "w#12345",
      "w#Abcd",
      "w#xy00",
      "w##1234",
      "é#0123",
      "w#1234\n",
      &"x".repeat(65),
      &format!("{}#0000", "a".repeat(60)),
    ] {
      assert_eq!(agent_id_version(id), None, "{id:?}");
      assert!(!valid_agent_id(id));
    }
  }

  #[test]
  fn target_names_round_trip_and_reject_shell_text() {
    for (target, system) in [
      (Target::X11(0), CaptureSystem::X11),
      (Target::Wayland(1), CaptureSystem::Wayland),
      (Target::Windows(2), CaptureSystem::Windows),
      (Target::WindowsDesktop, CaptureSystem::Windows),
      (Target::MacosDesktop, CaptureSystem::Macos),
    ] {
      assert_eq!(Target::parse(&target.to_string()).unwrap(), target);
      assert_eq!(target.system(), system);
    }
    for invalid in [
      "windows-0",
      "windows-",
      "windows--1",
      "windows-1;id",
      "windows-4294967296",
    ] {
      assert!(Target::parse(invalid).is_err(), "{invalid}");
    }
  }

  #[test]
  fn macos_window_identity_binds_window_to_its_process() {
    let id = WindowId::macos(42, 123).unwrap();
    assert_eq!(id.to_string(), "macos-123-42");
    assert_eq!(id.as_macos(), Some((42, 123)));
    assert_eq!(
      WindowId::macos_parts("macos-2147483647-4294967295"),
      Some((u32::MAX, i32::MAX))
    );
    assert!(WindowId::macos(0, 123).is_none());
    assert!(WindowId::macos(42, -1).is_none());
    for invalid in [
      "macos-0-42",
      "macos-123-0",
      "macos-0123-42",
      "macos-+123-42",
      "macos-123-42-1",
      "macos-2147483648-42",
      "macos-123-4294967296",
    ] {
      assert_eq!(WindowId::macos_parts(invalid), None, "{invalid}");
    }
    assert_eq!(
      serde_json::to_string(&Display::MacosDesktop).unwrap(),
      r#""macos_desktop""#
    );
  }

  #[test]
  fn catalog_metadata_is_explicit_for_custom_multisystem_drivers() {
    let wire = r#"{"id":"user.surface","name":"User surface","scopes":["display","window"],"systems":["x11","windows"]}"#;
    let driver: CaptureDriverDescriptor = serde_json::from_str(wire).unwrap();
    assert_eq!(driver.info.id, "user.surface");
    assert_eq!(driver.systems, [CaptureSystem::X11, CaptureSystem::Windows]);
    assert_eq!(
      driver.info.scopes,
      [CaptureScope::Display, CaptureScope::Window]
    );
    assert_eq!(serde_json::to_string(&driver).unwrap(), wire);

    // The retained target catalog keeps its original fields and has no systems.
    assert_eq!(
      serde_json::to_string(&driver.info).unwrap(),
      r#"{"id":"user.surface","name":"User surface","scopes":["display","window"]}"#
    );
  }

  #[test]
  fn windows_discovery_preserves_physical_bounds_and_linux_shapes() {
    let display = Display::Windows {
      number: 2,
      name: "display".into(),
      bounds: [-1920, 0, 0, 1080],
    };
    let bytes = serde_json::to_vec(&display).unwrap();
    assert_eq!(serde_json::from_slice::<Display>(&bytes).unwrap(), display);
    assert_eq!(
      serde_json::to_string(&Display::X11(7)).unwrap(),
      r#"{"x11":7}"#
    );
  }
}
