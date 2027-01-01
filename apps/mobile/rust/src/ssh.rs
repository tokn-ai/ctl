//! One authenticated SSH connection per host. Each ctmux exchange gets a
//! separate exec channel. A reconnection must verify both identities again.
use ctmux_client::ClientIdentity;
use ctmux_terminal::{
  Result,
  transport::{ConnectFuture, Stream, Transport},
};
use russh::{
  client,
  keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key},
};
use std::{
  fmt,
  sync::{Arc, OnceLock},
  time::Duration,
};
use tokio::{
  io::{AsyncRead, AsyncReadExt, AsyncWrite},
  sync::Mutex,
  time::timeout,
};
use zeroize::Zeroizing;

mod device;
pub(crate) use device::{COPY_ID, DeviceKey};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const UNIX_COMMAND: &str = concat!(
  r#"PATH="$HOME/.tokn/ctl/bin:$HOME/.tokn/ctl/current:$PATH"; export PATH; "#,
  r#"command -v ctl-agent >/dev/null 2>&1 || { printf 'ctl-ssh-nf\n'; exit 127; }; "#,
  "exec ctl-agent connect --identity",
);
const WINDOWS_COMMAND: &str = concat!(
  r#"if exist "%USERPROFILE%\.tokn\ctl\bin\ctl-agent.exe" "#,
  r#"("%USERPROFILE%\.tokn\ctl\bin\ctl-agent.exe" connect --identity) "#,
  "else (ctl-agent.exe connect --identity)",
);

/// The user must check an identity, credentials or host installation before
/// reconnecting. Do not resubmit a password automatically in this case.
#[derive(Debug)]
struct NeedsAttention(&'static str);

impl fmt::Display for NeedsAttention {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.0)
  }
}
impl std::error::Error for NeedsAttention {}

#[derive(Clone)]
struct Verify {
  pin: Option<String>,
  seen: Arc<OnceLock<String>>,
}

impl client::Handler for Verify {
  type Error = russh::Error;
  fn check_server_key(
    &mut self,
    key: &PublicKeyOrCertificate,
  ) -> impl Future<Output = std::result::Result<bool, Self::Error>> {
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let _ = self.seen.set(fingerprint.clone());
    // A probe deliberately stops before user authentication.
    std::future::ready(Ok(self.pin.as_ref() == Some(&fingerprint)))
  }
}

fn config() -> Arc<client::Config> {
  let mut config = client::Config::default();
  config.keepalive_interval = Some(Duration::from_secs(15));
  config.keepalive_max = 2;
  Arc::new(config)
}

pub async fn probe(host: &str, port: u16) -> Result<String> {
  let seen = Arc::new(OnceLock::new());
  let handler = Verify {
    pin: None,
    seen: seen.clone(),
  };
  let result = timeout(
    CONNECT_TIMEOUT,
    client::connect(config(), (host, port), handler),
  )
  .await?;
  match (seen.get(), result) {
    (Some(key), _) => Ok(key.clone()),
    (_, Err(e)) => Err(e.into()),
    _ => Err("SSH server did not present a host key".into()),
  }
}

pub enum Credentials {
  Password(Zeroizing<String>),
  Key(Arc<russh::keys::PrivateKey>),
  Device(DeviceKey),
}

impl Credentials {
  pub fn parse(password: String, private_key: Option<String>) -> Result<Self> {
    let password = Zeroizing::new(password);
    if let Some(key) = private_key {
      let key = Zeroizing::new(key);
      let pass = (!password.is_empty()).then_some(password.as_str());
      let decoded = decode_secret_key(&key, pass)
        .map_err(|_| "Could not unlock the SSH key. Check its format and passphrase.")?;
      return Ok(Self::Key(Arc::new(decoded)));
    }
    if password.is_empty() {
      return Err("Enter an SSH password or private key".into());
    }
    Ok(Self::Password(password))
  }
}

pub struct Ssh {
  host: String,
  port: u16,
  user: String,
  credentials: Credentials,
  pin: String,
  command: &'static str,
  remote_id: OnceLock<String>,
  session: Mutex<Option<client::Handle<Verify>>>,
}

impl Ssh {
  pub fn new(
    host: String,
    port: u16,
    user: String,
    credentials: Credentials,
    pin: String,
    windows: bool,
  ) -> Self {
    Self {
      host,
      port,
      user,
      credentials,
      pin,
      command: if windows {
        WINDOWS_COMMAND
      } else {
        UNIX_COMMAND
      },
      remote_id: OnceLock::new(),
      session: Mutex::new(None),
    }
  }

  async fn authenticate(&self) -> Result<client::Handle<Verify>> {
    let handler = Verify {
      pin: Some(self.pin.clone()),
      seen: Arc::default(),
    };
    let mut session = client::connect(config(), (self.host.as_str(), self.port), handler.clone())
      .await
      .map_err(|e| -> ctmux_terminal::Error {
        if handler.seen.get().is_some_and(|key| key != &self.pin) {
          NeedsAttention("SSH host key changed. Verify this host before connecting again.").into()
        } else {
          format!("Could not connect to SSH: {e}").into()
        }
      })?;
    let result = match &self.credentials {
      Credentials::Password(secret) => {
        session
          .authenticate_password(&self.user, secret.as_str())
          .await?
      }
      Credentials::Key(key) => {
        let hash = session.best_supported_rsa_hash().await?.flatten();
        session
          .authenticate_publickey(&self.user, PrivateKeyWithHashAlg::new(key.clone(), hash))
          .await?
      }
      Credentials::Device(key) => {
        let result = session
          .authenticate_publickey_with(&self.user, key.public.clone(), None, &mut key.clone())
          .await
          .map_err(|_| NeedsAttention("Could not sign in with the device key. Unlock the device or use another login method."))?;
        if !result.success() {
          return Err(
            NeedsAttention(
              "The server rejected this device key. Sign in another way to set it up again.",
            )
            .into(),
          );
        }
        result
      }
    };
    if !result.success() {
      return Err(
        NeedsAttention("SSH authentication failed. Check the username and credentials.").into(),
      );
    }
    Ok(session)
  }

  /// Use only the already authenticated connection for installation. A fresh
  /// transport must prove access with the device key and the same agent ID.
  pub async fn install_device_key(&self, key: &DeviceKey) -> Result<Self> {
    if self.command == WINDOWS_COMMAND {
      return Err("Copy the public key manually for Windows OpenSSH.".into());
    }
    let remote_id = self
      .remote_id
      .get()
      .ok_or("Connect to ctl-agent before installing a key")?;
    let mut channel = self
      .session
      .lock()
      .await
      .as_ref()
      .ok_or("Reconnect before installing a device key")?
      .channel_open_session()
      .await?;
    channel.exec(true, COPY_ID).await?;
    channel
      .data_bytes(format!("{}\n", key.public.to_openssh()?))
      .await?;
    channel.eof().await?;
    while let Some(message) = channel.wait().await {
      match message {
        russh::ChannelMsg::ExitStatus { exit_status: 0 } => {
          let device = Self::new(
            self.host.clone(),
            self.port,
            self.user.clone(),
            Credentials::Device(key.clone()),
            self.pin.clone(),
            false,
          );
          device.remote_id.get_or_init(|| remote_id.clone());
          return Ok(device);
        }
        russh::ChannelMsg::ExitStatus { .. }
        | russh::ChannelMsg::Failure
        | russh::ChannelMsg::ExitSignal { .. }
        | russh::ChannelMsg::Close => break,
        _ => {}
      }
    }
    Err(
      "Could not install the device key. Check ~/.ssh/authorized_keys and its permissions.".into(),
    )
  }

  async fn open_channel(&self) -> Result<Stream> {
    let mut slot = self.session.lock().await;
    if slot.as_ref().is_none_or(client::Handle::is_closed) {
      *slot = Some(self.authenticate().await?);
    }
    let session = slot.as_ref().ok_or("SSH client closed")?;
    let channel = match session.channel_open_session().await {
      Ok(channel) => channel,
      Err(error) => {
        slot.take();
        return Err(error.into());
      }
    };
    drop(slot);
    channel.exec(true, self.command).await?;
    let mut stream = channel.into_stream();
    let id = handshake(&mut stream).await?;
    if self.remote_id.get_or_init(|| id.clone()) != &id {
      return Err(NeedsAttention("ctl-agent identity changed. Reconnect to the host.").into());
    }
    Ok(Box::new(stream))
  }

  pub async fn reset(&self) {
    if let Some(session) = self.session.lock().await.take() {
      let _ = timeout(
        Duration::from_secs(1),
        session.disconnect(russh::Disconnect::ByApplication, "", "en"),
      )
      .await;
    }
  }
}

impl Transport for Ssh {
  fn connect(&self) -> ConnectFuture<'_> {
    Box::pin(async {
      timeout(CONNECT_TIMEOUT, self.open_channel())
        .await
        .map_err(|_| "Timed out opening ctl-agent over SSH")?
    })
  }
  fn client_identity(&self) -> ClientIdentity {
    ClientIdentity {
      name: "ctl-mobile".into(),
      version: env!("CARGO_PKG_VERSION").into(),
    }
  }
  fn archive_key(&self) -> String {
    format!("ssh:{}@{}:{}", self.user, self.host, self.port)
  }
  fn label(&self) -> &str {
    &self.host
  }
  fn is_local(&self) -> bool {
    false
  }
  fn is_retryable(&self, error: &ctmux_terminal::Error) -> bool {
    !error.is::<NeedsAttention>()
  }
}

// Banners and shell diagnostics can precede readiness. Stop exactly at the
// marker to leave the rest of the channel for binary contract negotiation.
async fn preface(stream: &mut (impl AsyncRead + Unpin)) -> Result<()> {
  let mut marker = Vec::new();
  for _ in 0..65536 {
    let byte = stream
      .read_u8()
      .await
      .map_err(|_| "SSH closed before ctl-agent was ready. Check the remote installation.")?;
    marker.push(byte);
    if marker == ctl_proto::IDENTITY_PREFACE {
      return Ok(());
    }
    if marker == b"ctl-ssh-nf\n" {
      return Err(NeedsAttention("Install ctl-agent on this host before attaching.").into());
    }
    if marker.starts_with(b"ctl-ssh-") && (byte == b'\n' || marker.len() >= 128) {
      return Err(NeedsAttention("Unsupported ctl-agent startup marker").into());
    }
    while !marker.is_empty()
      && !b"ctl-ssh-".starts_with(&marker)
      && !marker.starts_with(b"ctl-ssh-")
    {
      marker.remove(0);
    }
  }
  Err(NeedsAttention("ctl-agent startup exceeded 64 KiB").into())
}

async fn handshake(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> Result<String> {
  preface(stream).await?;
  let (mut reader, mut writer) = tokio::io::split(stream);
  let client = ctl_core::presence::process_identity(env!("CARGO_PKG_VERSION"));
  let selected =
    ctl_proto::negotiate_identity_contract_with_client(&mut reader, &mut writer, Some(&client))
      .await?;
  let identity = ctl_proto::read_identity(&mut reader).await?;
  if !identity
    .protocols
    .iter()
    .any(|p| p.name == "ctl_identity" && p.supports(selected))
  {
    return Err("Remote agent does not support its selected identity contract".into());
  }
  Ok(identity.remote_id)
}

#[cfg(test)]
mod tests {
  use super::*;
  use russh::client::Handler as _;
  use russh::keys::{PublicKey, ssh_key};

  #[test]
  fn accepts_a_trimmed_openssh_key_and_redacts_bad_keys() {
    let pair = ssh_key::private::Ed25519Keypair::from_seed(&[42; 32]);
    let key = ssh_key::PrivateKey::new(pair.into(), "").unwrap();
    let encoded = key.to_openssh(ssh_key::LineEnding::LF).unwrap();
    let parsed = Credentials::parse(String::new(), Some(encoded.trim().into())).unwrap();
    let Credentials::Key(decoded) = parsed else {
      panic!("Expected key authentication");
    };
    assert_eq!(decoded.public_key(), key.public_key());
    let error = Credentials::parse("passphrase123".into(), Some("private123".into()))
      .err()
      .unwrap()
      .to_string();
    assert!(!error.contains("123"));
  }

  #[tokio::test]
  async fn host_pin_gates_authentication() {
    let bytes = ssh_key::public::Ed25519PublicKey([42; 32]);
    let server = PublicKeyOrCertificate::from(PublicKey::new(bytes.into(), ""));
    let mut verifier = Verify {
      pin: None,
      seen: Arc::default(),
    };
    assert!(!verifier.check_server_key(&server).await.unwrap());
    verifier.pin = Some("SHA256:wrong".into());
    assert!(!verifier.check_server_key(&server).await.unwrap());
    verifier.pin = verifier.seen.get().cloned();
    assert!(verifier.check_server_key(&server).await.unwrap());
  }

  #[tokio::test]
  async fn preface_is_bounded_and_leaves_the_protocol_untouched() {
    let mut bytes = b"welcome\nctl-ssh-identity\n\0\x02ok".as_slice();
    preface(&mut bytes).await.unwrap();
    assert_eq!(bytes, b"\0\x02ok");
    assert!(preface(&mut b"ctl-ssh-nf\n".as_slice()).await.is_err());
    assert!(
      preface(&mut b"ctl-ssh-unknown\nctl-ssh-identity\n".as_slice())
        .await
        .is_err()
    );
    assert!(preface(&mut vec![0; 65536].as_slice()).await.is_err());
  }
}
