//! One short-lived, ordered connection. Prove the one-time code before
//! disclosing identities. No socket or session key is retained by the profile.
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::{
  io::{AsyncReadExt as _, AsyncWriteExt as _},
  net::{TcpListener, TcpStream},
  time::timeout,
};
use zeroize::Zeroizing;

use super::Error;

const HEADER: &[u8] = b"ctl_mesh/1.0.4/invite\n";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH: Error = Error::Invalid("Invitation authentication failed. Check the address and code.");
const CLOSED: Error =
  Error::Invalid("The other machine closed the invitation or declined to join.");
const INVALID: Error = Error::Invalid("Invalid encrypted mesh invitation message.");

pub(super) struct Channel {
  stream: TcpStream,
  noise: snow::TransportState,
  pub binding: String,
}

#[derive(Clone, Copy)]
enum Side {
  Join,
  Invite,
}

async fn write(stream: &mut TcpStream, packet: &[u8]) -> io::Result<()> {
  let len = u16::try_from(packet.len()).map_err(|_| io::ErrorKind::InvalidData)?;
  stream.write_u16(len).await?;
  stream.write_all(packet).await
}

async fn read(stream: &mut TcpStream, limit: usize) -> io::Result<Vec<u8>> {
  let len = usize::from(stream.read_u16().await?);
  if len == 0 || len > limit {
    return Err(io::ErrorKind::InvalidData.into());
  }
  let mut packet = vec![0u8; len];
  stream.read_exact(&mut packet).await?;
  Ok(packet)
}

impl Channel {
  pub async fn connect(address: SocketAddr, code: &str) -> Result<Self, Error> {
    timeout(HANDSHAKE_TIMEOUT, async {
      let stream = TcpStream::connect(address).await.map_err(|_| {
        Error::Invalid(
          "Could not reach the inviter. Check the address, network and invitation lifetime.",
        )
      })?;
      Self::open(stream, code, Side::Join).await
    })
    .await
    .map_err(|_| Error::Invalid("The invitation connection timed out."))?
  }

  // Close the listener as soon as one peer proves knowledge of the code.
  // A stalled TCP client consumes at most one bounded attempt.
  pub async fn accept(listener: TcpListener, code: &str) -> Result<Self, Error> {
    for _ in 0..3 {
      let (stream, _) = listener.accept().await?;
      let attempt = Self::open(stream, code, Side::Invite);
      if let Ok(Ok(channel)) = timeout(HANDSHAKE_TIMEOUT, attempt).await {
        return Ok(channel);
      }
    }
    Err(Error::Invalid(
      "Three connections failed to authenticate. Create a new invitation.",
    ))
  }

  async fn open(mut stream: TcpStream, code: &str, side: Side) -> Result<Self, Error> {
    stream.set_nodelay(true)?;
    match side {
      Side::Join => stream.write_all(HEADER).await.map_err(|_| AUTH)?,
      Side::Invite => {
        let mut header = [0; HEADER.len()];
        stream.read_exact(&mut header).await.map_err(|_| AUTH)?;
        if header != HEADER {
          return Err(AUTH);
        }
      }
    }
    let password = Password::new(code.as_bytes());
    let join = Identity::new(b"ctl_mesh/1.0.4/join");
    let invite = Identity::new(b"ctl_mesh/1.0.4/invite");
    let (pake, hello) = match side {
      Side::Join => Spake2::<Ed25519Group>::start_a(&password, &join, &invite),
      Side::Invite => Spake2::<Ed25519Group>::start_b(&password, &join, &invite),
    };
    write(&mut stream, &hello).await.map_err(|_| AUTH)?;
    let peer = read(&mut stream, 64).await.map_err(|_| AUTH)?;
    let key = Zeroizing::new(pake.finish(&peer).map_err(|_| AUTH)?);
    // The decimal code is used only by SPAKE2. Noise consumes its 32-byte
    // result and handles key confirmation, transport keys and sequence numbers.
    let params = "Noise_NNpsk0_25519_ChaChaPoly_SHA256"
      .parse()
      .map_err(|_| AUTH)?;
    let builder = snow::Builder::new(params)
      .prologue(HEADER)
      .map_err(|_| AUTH)?
      .psk(0, key.as_slice().try_into().map_err(|_| AUTH)?)
      .map_err(|_| AUTH)?;
    let mut handshake = match side {
      Side::Join => builder.build_initiator(),
      Side::Invite => builder.build_responder(),
    }
    .map_err(|_| AUTH)?;
    let mut buffer = [0; 128];
    while !handshake.is_handshake_finished() {
      if handshake.is_my_turn() {
        let len = handshake
          .write_message(&[], &mut buffer)
          .map_err(|_| AUTH)?;
        write(&mut stream, &buffer[..len]).await.map_err(|_| AUTH)?;
      } else {
        let packet = read(&mut stream, buffer.len()).await.map_err(|_| AUTH)?;
        if handshake
          .read_message(&packet, &mut buffer)
          .map_err(|_| AUTH)?
          != 0
        {
          return Err(AUTH);
        }
      }
    }
    let binding = hex::encode(handshake.get_handshake_hash());
    let noise = handshake.into_transport_mode().map_err(|_| AUTH)?;
    Ok(Self {
      stream,
      noise,
      binding,
    })
  }

  pub async fn send(&mut self, payload: &impl Serialize) -> Result<(), Error> {
    let plaintext = serde_json::to_vec(payload)?;
    let mut packet = vec![0; usize::from(u16::MAX)];
    let len = self
      .noise
      .write_message(&plaintext, &mut packet)
      .map_err(|_| INVALID)?;
    write(&mut self.stream, &packet[..len])
      .await
      .map_err(|_| CLOSED)
  }

  // During a review the peer is waiting for our answer. A closed stream
  // or unexpected data ends the prompt without granting membership.
  pub async fn interrupted(&self) -> Error {
    match self.stream.peek(&mut [0]).await {
      Ok(0) | Err(_) => CLOSED,
      Ok(_) => INVALID,
    }
  }

  pub async fn receive<T: DeserializeOwned>(&mut self) -> Result<T, Error> {
    let packet = read(&mut self.stream, usize::from(u16::MAX))
      .await
      .map_err(|_| CLOSED)?;
    let mut buffer = vec![0; packet.len()];
    let len = self
      .noise
      .read_message(&packet, &mut buffer)
      .map_err(|_| INVALID)?;
    serde_json::from_slice(&buffer[..len]).map_err(|_| INVALID)
  }
}
