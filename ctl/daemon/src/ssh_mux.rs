//! OpenSSH multiplexing framing shared by local leases and TCP relays.
//! <https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.mux>

use std::io;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;

pub(super) const HELLO: u32 = 1;
pub(super) const VERSION: u32 = 4;
pub(super) const REQUEST_ID: u32 = 0;
const MAX_PACKET_BYTES: usize = 16 * 1024;

pub(super) async fn hello(control: &mut UnixStream) -> io::Result<()> {
  control.write_all(&words(&[8, HELLO, VERSION])).await?;
  check_hello(&read_packet(control).await?)
}

pub(super) async fn read_packet(control: &mut UnixStream) -> io::Result<Vec<u8>> {
  let len = packet_length(control.read_u32().await?)?;
  let mut bytes = vec![0; len];
  control.read_exact(&mut bytes).await?;
  Ok(bytes)
}

pub(super) fn check_hello(hello: &[u8]) -> io::Result<()> {
  if !hello.starts_with(&words(&[HELLO, VERSION])) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "unsupported SSH mux version",
    ));
  }
  Ok(())
}

pub(super) fn packet_length(length: u32) -> io::Result<usize> {
  let length = length as usize;
  if !(8..=MAX_PACKET_BYTES).contains(&length) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "invalid SSH mux packet length",
    ));
  }
  Ok(length)
}

pub(super) fn words(values: &[u32]) -> Vec<u8> {
  values
    .iter()
    .flat_map(|value| value.to_be_bytes())
    .collect()
}
