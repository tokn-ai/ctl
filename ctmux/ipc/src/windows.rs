//! Owner-restricted local Windows named pipes.
use interprocess::local_socket::{
  GenericFilePath, ListenerOptions, ToFsName, tokio, traits::tokio::Listener as _,
};
use interprocess::os::windows::{
  local_socket::ListenerOptionsExt, security_descriptor::SecurityDescriptor,
};
use std::{
  io,
  os::windows::ffi::OsStrExt,
  path::{Path, PathBuf},
};
use widestring::u16cstr;

pub(crate) fn endpoint(directory: &Path) -> PathBuf {
  let bytes: Vec<u8> = directory
    .as_os_str()
    .encode_wide()
    .flat_map(u16::to_le_bytes)
    .collect();
  let id = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, &bytes);
  PathBuf::from(format!(r"\\.\pipe\ctl-ctmuxd-{id}"))
}

/// A local-only listener. Windows removes its endpoint when handles close.
pub struct Listener(tokio::Listener);
impl Listener {
  /// Creates an exclusive first instance with an owner-only DACL.
  ///
  /// # Errors
  /// Returns a name, ACL, or pipe creation error.
  pub fn bind(path: &Path) -> io::Result<Self> {
    let descriptor = SecurityDescriptor::deserialize(u16cstr!("D:P(A;;GA;;;OW)"))?;
    ListenerOptions::new()
      .name(path.to_fs_name::<GenericFilePath>()?)
      .security_descriptor(descriptor)
      .create_tokio()
      .map(Self)
  }
  /// Register an additional owner-only duplex pipe instance in the new
  /// daemon runtime. Normal startup always uses an exclusive first instance.
  ///
  /// # Errors
  /// Returns a name, ACL or completion port registration error.
  #[doc(hidden)]
  pub fn from_handoff(path: &Path, pipe: std::os::windows::io::OwnedHandle) -> io::Result<Self> {
    use interprocess::os::windows::named_pipe::{
      PipeListenerOptions, local_socket::tokio::Listener as LocalListener, pipe_mode::Bytes,
      tokio::PipeListener,
    };
    let descriptor = SecurityDescriptor::deserialize(u16cstr!("D:P(A;;GA;;;OW)"))?;
    let options = PipeListenerOptions::new()
      .path(path.as_os_str().to_owned())
      .security_descriptor(Some(descriptor));
    let inner = PipeListener::<Bytes, Bytes>::from_handle_and_options(pipe, options)?;
    Ok(Self(LocalListener::from(inner).into()))
  }

  /// Accepts a local client.
  ///
  /// # Errors
  /// Returns the underlying pipe accept error.
  pub async fn accept(&self) -> io::Result<(super::Stream, ())> {
    self.0.accept().await.map(|stream| (stream, ()))
  }
}
