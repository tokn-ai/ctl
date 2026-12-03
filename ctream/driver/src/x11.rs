//! Connections to the local X11 displays used by Linux capture and input drivers.
use std::{
  io,
  os::{
    linux::net::SocketAddrExt,
    unix::net::{SocketAddr, UnixStream},
  },
};
use x11rb::{
  errors::ConnectError,
  reexports::x11rb_protocol::{
    parse_display::{ConnectAddress, parse_display},
    xauth::get_auth,
  },
  rust_connection::{DefaultStream, RustConnection},
};

/// Connect to a display, including Linux X servers that expose only an abstract socket.
pub fn connect(display: &str) -> Result<(RustConnection, usize), ConnectError> {
  let parsed = parse_display(Some(display))?;
  if !parsed.host.is_empty() || parsed.protocol.is_some() {
    return x11rb::connect(Some(display));
  }

  let path = format!("/tmp/.X11-unix/X{}", parsed.display);
  let (stream, (family, address)) = match UnixStream::connect(&path) {
    Ok(socket) => DefaultStream::from_unix_stream(socket)?,
    Err(path_error) => {
      let addr = SocketAddr::from_abstract_name(path.as_bytes())?;
      if let Ok(socket) = UnixStream::connect_addr(&addr) {
        // Abstract socket names have no filesystem ownership or permissions.
        // Authenticate the peer before passing it the user's Xauthority cookie.
        let uid = rustix::net::sockopt::socket_peercred(&socket)
          .map_err(io::Error::from)?
          .uid;
        if !uid.is_root() && uid != rustix::process::geteuid() {
          return Err(
            io::Error::new(
              io::ErrorKind::PermissionDenied,
              "untrusted abstract X11 socket owner",
            )
            .into(),
          );
        }
        DefaultStream::from_unix_stream(socket)?
      } else {
        let port = 6000u16.checked_add(parsed.display).ok_or(path_error)?;
        DefaultStream::connect(&ConnectAddress::Hostname("localhost", port))?
      }
    }
  };
  // Match x11rb's handling of servers that also allow connections without a cookie.
  let (name, data) = get_auth(family, &address, parsed.display)
    .ok()
    .flatten()
    .unwrap_or_default();
  let screen = usize::from(parsed.screen);
  Ok((
    RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data)?,
    screen,
  ))
}
