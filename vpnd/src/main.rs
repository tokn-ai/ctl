//! One userspace VPN per process. Only the provider can reach the host network.

mod dns;
mod managed;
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

use std::io::{self, Write as _};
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

// Native libraries (in particular OpenConnect's Array backend) can print
// directly to fd 1, even with all progress callbacks disabled. Reserve a
// separate descriptor for the endpoint or the managed event stream.
#[cfg(unix)]
static OUTPUT: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

#[cfg(unix)]
fn reserve_output() -> io::Result<()> {
  let output = rustix::io::fcntl_dupfd_cloexec(rustix::stdio::stdout(), 3)?;
  let null = std::fs::OpenOptions::new().write(true).open("/dev/null")?;
  rustix::stdio::dup2_stdout(null)?;
  OUTPUT
    .set(output.into())
    .map_err(|_| io::Error::other("stdout already reserved"))
}

fn publish(bytes: &[u8]) -> io::Result<()> {
  #[cfg(unix)]
  let mut output = OUTPUT
    .get()
    .ok_or_else(|| io::Error::other("missing output pipe"))?;
  #[cfg(windows)]
  let mut output = io::stdout().lock();
  output.write_all(bytes)?;
  output.flush()
}

#[derive(Parser)]
#[command(version, about, after_help = providers())]
struct Args {
  /// A private lifetime-bound pipe owned by ctld.
  #[arg(long, hide = true, conflicts_with_all = ["config", "check", "listen"])]
  managed: bool,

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
    "tailscale",
  ];
  format!("This build supports {}.", names.join(", "))
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
  let args = Args::parse();
  #[cfg(unix)]
  reserve_output()?;
  if args.managed {
    return managed::run().await;
  }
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
  publish(format!("socks5h://{}\n", listener.local_addr()?).as_bytes())?;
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
