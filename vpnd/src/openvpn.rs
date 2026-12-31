//! `OpenVPN` 3 Core's external tunnel callbacks exchange IP packets with the
//! Rust stack. Core never installs a platform adapter or changes host routes.

mod options;

use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};
use openvpn_connect::{
  Client, Config, Event, EventHandler, ExternalTun, ExternalTunConfig, ExternalTunInfo,
  ExternalTunIo, ExternalTunStartConfig,
};
use serde::Deserialize;
use tokio::sync::mpsc;
use ts_netstack_smoltcp::{WakingPipe, WakingPipeReceiver, WakingPipeSender};
use zeroize::Zeroizing;

use crate::Ready;
use crate::network::{Interface, Network};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
  pub(super) config: Zeroizing<String>,
  pub(super) username: Option<String>,
  pub(super) password: Option<Zeroizing<String>>,
}

impl Profile {
  fn config(&self) -> Result<Config> {
    // Reuse ctl's allowlist, inline credentials and server verification.
    let mut rendered = ctl_ipc::openvpn_profile::render(
      &self.config,
      self.username.as_deref(),
      self.password.as_ref().map(|value| value.as_str()),
    )
    .map_err(anyhow::Error::msg)?;
    rendered.push_str("dev tun\n");
    let mut config = Config::new(std::mem::take(&mut *rendered));
    config.disable_client_cert = !config
      .content
      .lines()
      .any(|line| matches!(line, "<cert>" | "<pkcs12>"));
    config.connection_timeout_seconds = 60;
    Ok(config)
  }

  pub fn validate(&self) -> Result<()> {
    let client = Client::without_callbacks().context("initializing OpenVPN Core")?;
    self.evaluate(&client)
  }

  fn evaluate(&self, client: &Client) -> Result<()> {
    let config = self.config()?;
    let evaluation = client
      .evaluate(&config)
      .map_err(|_| anyhow::anyhow!("OpenVPN Core rejected the inline profile"))?;
    ensure!(
      (config.disable_client_cert || !evaluation.external_pki)
        && !evaluation.private_key_password_required,
      "OpenVPN requires a self-contained profile with an unlocked key"
    );
    ensure!(
      evaluation.autologin && evaluation.static_challenge.is_empty(),
      "OpenVPN requires a non-interactive login"
    );
    Ok(())
  }
}

pub async fn run(profile: Profile, ready: Ready) -> Result<()> {
  let (stack, pipe) = WakingPipe::bounded(256);
  let (events, receiver) = mpsc::unbounded_channel();
  let handler = Handler {
    events,
    packets: pipe.tx,
    info: Mutex::default(),
  };
  let client = Client::new(handler).context("initializing OpenVPN")?;
  profile.evaluate(&client)?;
  let _stop = Stop(client.clone());
  let worker = tokio::task::spawn_blocking(move || client.connect());
  tokio::select! {
    result = run_session(stack, pipe.rx, receiver, ready) => result,
    _ = worker => bail!("OpenVPN session ended"),
  }
}

struct Stop(Client);

impl Drop for Stop {
  fn drop(&mut self) {
    self.0.stop();
  }
}

enum Notice {
  Start(Interface, ExternalTunIo),
  Connected,
  Failed(&'static str),
}

struct Handler {
  events: mpsc::UnboundedSender<Notice>,
  packets: WakingPipeSender,
  info: Mutex<ExternalTunInfo>,
}

impl EventHandler for Handler {
  fn external_tun(&self) -> Option<&dyn ExternalTun> {
    Some(self)
  }

  fn event(&self, event: Event) {
    // Core logs and free-form event details can include credentials.
    let notice = match event.name.as_str() {
      "CONNECTED" => Notice::Connected,
      "AUTH_FAILED" => Notice::Failed("OpenVPN authentication failed"),
      "CERT_VERIFY_FAIL" => Notice::Failed("OpenVPN certificate verification failed"),
      "DISCONNECTED" | "RECONNECTING" => Notice::Failed("OpenVPN disconnected"),
      _ if event.fatal => Notice::Failed("OpenVPN negotiation failed"),
      _ => return,
    };
    let _ = self.events.send(notice);
  }
}

impl ExternalTun for Handler {
  fn configure(&self, config: &ExternalTunConfig) -> bool {
    self.info.lock().expect("OpenVPN state poisoned").mtu = config.mtu;
    config.layer == 3
  }

  fn start(&self, config: &ExternalTunStartConfig, io: ExternalTunIo) {
    let settings = options::parse(
      &config.options,
      &mut self.info.lock().expect("OpenVPN state poisoned"),
    );
    let Ok(interface) = settings else {
      let _ = self
        .events
        .send(Notice::Failed("invalid OpenVPN tunnel settings"));
      return;
    };
    // Core checks its connected flag as soon as this callback returns. These
    // calls run synchronously on its I/O thread and can call info() again.
    if self
      .events
      .send(Notice::Start(interface, io.clone()))
      .is_ok()
      && io
        .pre_tun_config()
        .and_then(|()| io.pre_route_config())
        .and_then(|()| io.connected())
        .is_err()
    {
      let _ = self
        .events
        .send(Notice::Failed("OpenVPN could not activate the tunnel"));
    }
  }

  fn info(&self) -> ExternalTunInfo {
    self.info.lock().expect("OpenVPN state poisoned").clone()
  }

  fn stop(&self) {
    let _ = self.events.send(Notice::Failed("OpenVPN tunnel stopped"));
  }

  fn send(&self, packet: &[u8]) -> bool {
    self.packets.try_send(packet)
  }

  fn apply_push_update(&self, _options: &str) {
    // Never keep serving with stale routes or DNS.
    let _ = self.events.send(Notice::Failed(
      "OpenVPN settings changed, reconnect required",
    ));
  }
}

async fn run_session(
  stack: WakingPipe,
  mut packets: WakingPipeReceiver,
  mut events: mpsc::UnboundedReceiver<Notice>,
  ready: Ready,
) -> Result<()> {
  let (interface, io) = match events.recv().await {
    Some(Notice::Start(interface, io)) => (interface, io),
    Some(Notice::Failed(reason)) => bail!(reason),
    _ => bail!("OpenVPN did not configure a tunnel"),
  };
  let network = Network::start(interface, stack).await?;
  let mut startup = Some((ready, network));
  loop {
    tokio::select! {
      event = events.recv() => match event {
        Some(Notice::Connected) => {
          if let Some((ready, network)) = startup.take() {
            ready.send(network).map_err(|_| anyhow::anyhow!("SOCKS5 startup cancelled"))?;
          }
        }
        Some(Notice::Failed(reason)) => bail!(reason),
        _ => bail!("OpenVPN tunnel changed or stopped"),
      },
      packet = packets.recv_async() => {
        io.receive(&packet.context("OpenVPN network stack stopped")?)?;
      }
    }
  }
}
