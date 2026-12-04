//! Official host audio capture, injection, and native viewer device drivers.
#[cfg(feature = "native-device")]
pub mod device;

#[cfg(target_os = "linux")]
pub mod linux;
