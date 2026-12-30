//! One userspace VPN per process. Only the provider can reach the host network.

mod dns;
mod network;
#[cfg(all(unix, feature = "openconnect"))]
mod openconnect;
#[cfg(feature = "openvpn")]
mod openvpn;
mod profile;
mod socks;
#[cfg(feature = "tailscale")]
mod tailnet;
mod wireguard;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::timeout;

use network::Network;
use profile::Profile;

type Ready = oneshot::Sender<Network>;

#[derive(Parser)]
#[command(version, about, after_help = providers())]
struct Args {
  /// Read one JSON profile from this file or from stdin (-).
  #[arg(long, default_value = "-")]
  config: PathBuf,

  /// Numeric loopback address. Port 0 selects an available port.
  #[arg(long, default_value = "127.0.0.1:0")]
  listen: SocketAddr,

  /// Validate the profile without opening sockets or logging in.
  #[arg(long)]
  check: bool,
}

fn providers() -> String {
  let names = [
    "wireguard",
    #[cfg(feature = "openvpn")]
    "openvpn",
    #[cfg(all(unix, feature = "openconnect"))]
    "openconnect",
    #[cfg(feature = "tailscale")]
    "tailscale (experimental)",
  ];
  format!("This build supports {}.", names.join(", "))
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
  let args = Args::parse();
  ensure!(
    args.listen.ip().is_loopback(),
    "SOCKS5 requires a loopback address"
  );
  let profile = Profile::read(&args.config)?;
  if args.check {
    return Ok(());
  }
  let listener = TcpListener::bind(args.listen)
    .await
    .context("binding SOCKS5 listener")?;
  let (ready, started) = oneshot::channel();
  let provider = profile.run(ready);
  tokio::pin!(provider);
  tokio::select! {
    biased;
    result = shutdown_signal() => result,
    result = &mut provider => result,
    result = serve(listener, started) => result,
  }
}

async fn serve(listener: TcpListener, started: oneshot::Receiver<Network>) -> Result<()> {
  let network = timeout(Duration::from_secs(300), started)
    .await
    .context("VPN startup timed out")?
    .context("VPN stopped during startup")?;
  println!("socks5h://{}", listener.local_addr()?);
  socks::serve(listener, network).await
}

async fn shutdown_signal() -> Result<()> {
  #[cfg(unix)]
  {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
      result = tokio::signal::ctrl_c() => result?,
      _ = terminate.recv() => (),
    }
  }
  #[cfg(not(unix))]
  tokio::signal::ctrl_c().await?;
  Ok(())
}
