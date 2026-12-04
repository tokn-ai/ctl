//! Wire request validation reusable by agents composed with ctream drivers.

pub mod activity;
#[cfg(target_os = "linux")]
pub mod audio;
pub mod capture;
pub mod daemon;
pub mod desktop_input;
pub mod native_input;
mod private_fs;
pub mod protocol;
pub mod runtime;
