//! OpenSSH passenger-mode stdio forwarding, the same operation as SSH -W.
//! <https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.mux>
//!
//! The master owns the SSH transport. ctld owns the local listener, accepts
//! clients and passes one stdin/stdout pair per channel. This avoids both
//! per-connection SSH processes and a second loopback listener.

use std::io::{self, IoSlice};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::time::Duration;

use ctl_ipc::LocalPortForward;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, Interest};
use tokio::net::unix::pipe;
use tokio::net::{TcpStream, UnixStream};

const HELLO: u32 = 1;
const VERSION: u32 = 4;
const NEW_STDIO_FWD: u32 = 0x1000_0008;
const SESSION_OPENED: u32 = 0x8000_0006;
const REQUEST_ID: u32 = 0;
const MAX_PACKET_BYTES: usize = 16 * 1024;

pub(super) async fn relay(
  stream: TcpStream,
  path: &Path,
  forward: &LocalPortForward,
) -> io::Result<()> {
  // Separate pipes preserve TCP half-close in both directions. Keep the mux
  // client open until the final response drains, even after local EOF.
  let (upload, stdin) = pipe::pipe()?;
  let (stdout, download) = pipe::pipe()?;
  let mut control = tokio::time::timeout(Duration::from_secs(30), async {
    let mut control = UnixStream::connect(path).await?;
    if control.peer_cred()?.uid() != rustix::process::getuid().as_raw() {
      return Err(io::ErrorKind::PermissionDenied.into());
    }
    open(&mut control, forward, stdin, stdout).await?;
    Ok::<_, io::Error>(control)
  })
  .await
  .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
  super::relay_stream(stream, upload, download, channel_closed(&mut control)).await
}

async fn channel_closed(control: &mut UnixStream) {
  // Drain any exit messages until control EOF. A stdout half-close alone
  // doesn't mean the remote peer is done reading client data.
  while read_packet(control).await.is_ok() {}
}

async fn open(
  control: &mut UnixStream,
  forward: &LocalPortForward,
  stdin: pipe::Receiver,
  stdout: pipe::Sender,
) -> io::Result<()> {
  control.write_all(&words(&[8, HELLO, VERSION])).await?;
  if !read_packet(control)
    .await?
    .starts_with(&words(&[HELLO, VERSION]))
  {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "unsupported SSH mux version",
    ));
  }
  // Unlike SSH command arguments, the mux request encodes host and port
  // separately. Send raw IPv6 literals and an empty reserved field.
  let host = &forward.remote_host;
  let host = host
    .strip_prefix('[')
    .and_then(|value| value.strip_suffix(']'))
    .unwrap_or(host);
  let len = u32::try_from(host.len()).map_err(io::Error::other)?;
  let mut request = words(&[20 + len, NEW_STDIO_FWD, REQUEST_ID, 0, len]);
  request.extend_from_slice(host.as_bytes());
  request.extend_from_slice(&u32::from(forward.remote_port).to_be_bytes());
  control.write_all(&request).await?;
  send_fd(control, stdin.as_fd()).await?;
  send_fd(control, stdout.as_fd()).await?;
  let response = read_packet(control).await?;
  if response.len() != 12 || !response.starts_with(&words(&[SESSION_OPENED, REQUEST_ID])) {
    return Err(io::Error::new(
      io::ErrorKind::ConnectionAborted,
      "SSH forward failed",
    ));
  }
  Ok(())
}

fn words(values: &[u32]) -> Vec<u8> {
  values
    .iter()
    .flat_map(|value| value.to_be_bytes())
    .collect()
}

async fn read_packet(control: &mut UnixStream) -> io::Result<Vec<u8>> {
  let len = control.read_u32().await? as usize;
  if !(8..=MAX_PACKET_BYTES).contains(&len) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "invalid SSH mux packet length",
    ));
  }
  let mut bytes = vec![0; len];
  control.read_exact(&mut bytes).await?;
  Ok(bytes)
}

// OpenSSH expects one byte and one descriptor in each sendmsg.
async fn send_fd(control: &UnixStream, fd: BorrowedFd<'_>) -> io::Result<()> {
  control
    .async_io(Interest::WRITABLE, || {
      let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
      let mut ancillary = SendAncillaryBuffer::new(&mut space);
      let fds = [fd];
      if !ancillary.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::ErrorKind::InvalidInput.into());
      }
      if sendmsg(
        control,
        &[IoSlice::new(&[0])],
        &mut ancillary,
        SendFlags::empty(),
      )? != 1
      {
        return Err(io::ErrorKind::WriteZero.into());
      }
      Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
  use super::*;
  use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
  use std::io::IoSliceMut;
  use std::os::fd::OwnedFd;

  async fn receive_fd(control: &UnixStream) -> OwnedFd {
    control
      .async_io(Interest::READABLE, || {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut ancillary = RecvAncillaryBuffer::new(&mut space);
        let mut buf = [0];
        let message = recvmsg(
          control,
          &mut [IoSliceMut::new(&mut buf)],
          &mut ancillary,
          RecvFlags::empty(),
        )?;
        assert_eq!(message.bytes, 1);
        let Some(RecvAncillaryMessage::ScmRights(mut fds)) = ancillary.drain().next() else {
          panic!("missing SSH stdio descriptor")
        };
        Ok(fds.next().unwrap())
      })
      .await
      .unwrap()
  }

  fn forward() -> LocalPortForward {
    LocalPortForward {
      forward_id: "fixture".into(),
      protocol: ctl_ipc::PortForwardProtocol::Tcp,
      bind_address: "::1".into(),
      local_port: 15432,
      remote_host: "[2001:db8::1]".into(),
      remote_port: 5432,
    }
  }

  #[tokio::test]
  async fn control_eof_stops_an_idle_upload_but_drains_the_last_response() {
    let (mut control, master) = UnixStream::pair().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
      .await
      .unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let (upload, mut stdin) = pipe::pipe().unwrap();
    let (mut stdout, download) = pipe::pipe().unwrap();
    let relay = super::super::relay_stream(stream, upload, download, channel_closed(&mut control));
    let service = async move {
      assert_eq!(stdin.read_u8().await.unwrap(), 42);
      stdout.write_all(b"final reply").await.unwrap();
      drop(master);
      // The client keeps its write half open. Only control EOF can release
      // stdin, and the relay still needs to wait for stdout to close.
      assert_eq!(stdin.read(&mut [0]).await.unwrap(), 0);
      drop(stdout);
    };
    client.write_u8(42).await.unwrap();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
      tokio::join!(relay, service)
    })
    .await
    .unwrap();
    result.unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).await.unwrap();
    assert_eq!(response, b"final reply");
  }

  #[tokio::test]
  async fn mux_channel_passes_stdio_in_order_and_sends_an_unbracketed_ipv6_host() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    let (mut upload, stdin) = pipe::pipe().unwrap();
    let (stdout, mut download) = pipe::pipe().unwrap();
    let master = async move {
      assert_eq!(read_packet(&mut server).await.unwrap(), words(&[1, 4]));
      server.write_all(&words(&[8, 1, 4])).await.unwrap();
      let request = read_packet(&mut server).await.unwrap();
      assert_eq!(&request[..16], words(&[0x1000_0008, 0, 0, 11]));
      assert_eq!(&request[16..27], b"2001:db8::1");
      assert_eq!(&request[27..], &5432u32.to_be_bytes());
      let mut stdin = pipe::Receiver::from_owned_fd(receive_fd(&server).await).unwrap();
      let mut stdout = pipe::Sender::from_owned_fd(receive_fd(&server).await).unwrap();
      server
        .write_all(&words(&[12, 0x8000_0006, 0, 34]))
        .await
        .unwrap();
      assert_eq!(stdin.read_u8().await.unwrap(), 42);
      stdout.write_u8(43).await.unwrap();
    };
    let channel = async move {
      open(&mut client, &forward(), stdin, stdout).await.unwrap();
      upload.write_u8(42).await.unwrap();
      assert_eq!(download.read_u8().await.unwrap(), 43);
    };
    tokio::time::timeout(Duration::from_secs(2), async {
      tokio::join!(master, channel)
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn unsupported_or_oversized_control_hello_never_receives_descriptors() {
    for bytes in [words(&[8, 1, 3]), words(&[u32::MAX])] {
      let (mut client, mut server) = UnixStream::pair().unwrap();
      let (_upload, stdin) = pipe::pipe().unwrap();
      let (stdout, _download) = pipe::pipe().unwrap();
      server.write_all(&bytes).await.unwrap();
      let error = open(&mut client, &forward(), stdin, stdout)
        .await
        .unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::InvalidData);
      drop(client);
      let mut request = Vec::new();
      server.read_to_end(&mut request).await.unwrap();
      assert_eq!(request, words(&[8, 1, 4]));
    }
  }
}
