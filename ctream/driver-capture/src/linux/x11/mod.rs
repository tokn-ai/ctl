//! Independent X11 display and window capture providers.

pub mod composite;
pub mod ffmpeg;

mod windows;
pub use windows::root_frame;
