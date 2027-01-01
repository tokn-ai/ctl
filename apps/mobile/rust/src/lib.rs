//! Native mobile session and terminal integration.

mod api;
#[allow(
  unsafe_code,
  clippy::all,
  clippy::pedantic,
  reason = "generated Flutter Rust Bridge bindings"
)]
mod frb_generated;
mod runtime;
mod ssh;
mod surface;

#[cfg(all(test, unix, not(any(target_os = "android", target_os = "ios"))))]
mod integration;
