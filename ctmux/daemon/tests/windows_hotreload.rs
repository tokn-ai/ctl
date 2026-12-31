#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
  windows::main();
}

#[cfg(windows)]
#[path = "windows_hotreload/fixture.rs"]
mod windows;

#[cfg(windows)]
#[path = "support/windows.rs"]
mod support;
