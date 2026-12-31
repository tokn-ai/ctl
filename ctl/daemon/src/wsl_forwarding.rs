//! Windows loopback listeners whose peers are opened in the default distribution.
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ctl_ipc::{LocalPortForward, PortForwardStatus};
use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;

use super::child_process::Process;
use super::port_forwarding::{ForwardControl, ForwardRegistry, ForwardUsage, ListenerChange};
use super::shared_forwarding::{OwnedListener, relay_stream_with_eof_timeout};
use super::{RequestError, udp_forwarding, validate_forward};

const RELAY: &str = include_str!("wsl_forwarding.sh");
const READY: &[u8] = b"ctl-wsl-tcp-v1\n";
const RAW: &[u8] = b"ctl-wsl-raw-v1\n";
const START_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Hash, PartialEq, Eq)]
struct Wsl;

#[derive(Default)]
pub(super) struct Registry {
  rules: ForwardRegistry<Wsl>,
  control: Control,
}

impl Registry {
  pub(super) async fn configure(
    &mut self,
    forward: LocalPortForward,
    enabled: bool,
  ) -> Result<PortForwardStatus, RequestError> {
    validate_forward(&forward)?;
    ctl_proto::forwarding::Request {
      host: forward.remote_host.clone(),
      port: forward.remote_port,
    }
    .validate()
    .map_err(|_| RequestError::InvalidRequest("invalid local-wsl destination"))?;
    self
      .rules
      .configure(&self.control, Wsl, forward, enabled)
      .await
  }

  pub(super) async fn list(&mut self) -> Vec<PortForwardStatus> {
    self.rules.list(&self.control, &Wsl).await
  }

  pub(super) async fn shutdown(&mut self) {
    self.rules.shutdown(&self.control).await;
  }
}

struct Control {
  launcher: PathBuf,
  listeners: Mutex<HashMap<LocalPortForward, Listener>>,
  udp: udp_forwarding::Relay,
}

impl Default for Control {
  fn default() -> Self {
    Self {
      launcher: "wsl.exe".into(),
      listeners: Mutex::default(),
      udp: udp_forwarding::Relay::default(),
    }
  }
}

struct Listener {
  tcp: Option<OwnedListener>,
  udp: Option<udp_forwarding::Listener>,
  error: Arc<Mutex<Option<String>>>,
}

impl Listener {
  fn check(&self) -> Result<(), String> {
    if let Some(udp) = &self.udp {
      udp.check()?;
    }
    if self.tcp.as_ref().is_some_and(OwnedListener::is_finished) {
      return Err("The TCP listener closed. Enable the forward again.".into());
    }
    self.error.lock().unwrap().clone().map_or(Ok(()), Err)
  }

  async fn stop(self) {
    if let Some(tcp) = self.tcp {
      tcp.stop().await;
    }
    if let Some(udp) = self.udp {
      udp.stop().await;
    }
  }
}

impl ForwardControl<Wsl> for Control {
  fn is_ready(&self, _: &Wsl) -> impl Future<Output = bool> + Send {
    // Enabling a rule can start WSL. Listing rules must never wake a distro.
    std::future::ready(true)
  }

  fn check(
    &self,
    _: &Wsl,
    rule: &LocalPortForward,
  ) -> impl Future<Output = Result<(), RequestError>> + Send {
    let listeners = self.listeners.lock().unwrap();
    let result = listeners
      .get(rule)
      .ok_or_else(|| "The listener closed. Enable the forward again.".into())
      .and_then(Listener::check);
    std::future::ready(result.map_err(RequestError::WslForwardFailed))
  }

  async fn change(
    &self,
    _: &Wsl,
    rule: &LocalPortForward,
    change: ListenerChange,
  ) -> Result<(), RequestError> {
    let ListenerChange::Start(usage) = change else {
      let listener = self.listeners.lock().unwrap().remove(rule);
      if let Some(listener) = listener {
        listener.stop().await;
      }
      return Ok(());
    };

    // Reserve TCP before opening the agent. A failed or cancelled combined
    // rule drops the reservation without accepting any client connections.
    let socket = if rule.protocol.includes_tcp() {
      Some(self.prepare_tcp(rule).await?)
    } else {
      None
    };
    let udp = if rule.protocol.includes_udp() {
      Some(
        self
          .udp
          .open_wsl(&self.launcher, rule, usage.clone())
          .await?,
      )
    } else {
      None
    };
    let error = Arc::new(Mutex::new(None));
    let tcp = socket.map(|socket| self.start_tcp(socket, rule, usage, Arc::clone(&error)));
    self
      .listeners
      .lock()
      .unwrap()
      .insert(rule.clone(), Listener { tcp, udp, error });
    Ok(())
  }
}

impl Control {
  async fn prepare_tcp(&self, rule: &LocalPortForward) -> Result<TcpListener, RequestError> {
    let listener = TcpListener::bind((rule.bind_address.as_str(), rule.local_port))
      .await
      .map_err(|error| {
        RequestError::WslForwardFailed(format!(
          "Cannot listen on {}:{}: {error}",
          rule.bind_address, rule.local_port
        ))
      })?;
    // Verify the selected distribution before reporting an active listener.
    // A probe never contacts the forwarded service.
    let mut probe = start(&self.launcher, None)
      .await
      .map_err(|error| RequestError::WslForwardFailed(error.to_string()))?
      .0;
    wait_success(&mut probe)
      .await
      .map_err(|error| RequestError::WslForwardFailed(error.to_string()))?;
    Ok(listener)
  }

  fn start_tcp(
    &self,
    listener: TcpListener,
    rule: &LocalPortForward,
    usage: ForwardUsage,
    health: Arc<Mutex<Option<String>>>,
  ) -> OwnedListener {
    let program = self.launcher.clone();
    let destination = rule.clone();
    OwnedListener::spawn(
      listener,
      usage,
      move |stream| {
        let program = program.clone();
        let destination = destination.clone();
        let health = Arc::clone(&health);
        async move {
          let result = relay(stream, &program, &destination).await;
          *health.lock().unwrap() = result.err().map(|error| error.to_string());
        }
      },
      std::future::pending(),
    )
  }
}

async fn start(
  launcher: &Path,
  destination: Option<&LocalPortForward>,
) -> io::Result<(Process, tokio::process::ChildStdout, Option<Duration>)> {
  let mut command = Command::new(launcher);
  // A Windows checkout may have CRLF line endings. /bin/sh needs LF.
  command.args([
    "--cd",
    "~",
    "--exec",
    "/bin/sh",
    "-c",
    &RELAY.replace("\r\n", "\n"),
    "ctl-wsl",
  ]);
  if let Some(rule) = destination {
    command
      .arg(&rule.remote_host)
      .arg(rule.remote_port.to_string());
  }
  command
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
  let mut child = Process::spawn(command)
    .map_err(|error| io::Error::new(error.kind(), format!("Cannot start wsl.exe: {error}")))?;
  let mut stdout = child.stdout().expect("WSL stdout is piped");
  let mut marker = [0; READY.len()];
  match tokio::time::timeout(START_TIMEOUT, stdout.read_exact(&mut marker)).await {
    Ok(Ok(_)) if marker == READY => Ok((child, stdout, None)),
    Ok(Ok(_)) if marker == RAW => Ok((child, stdout, Some(Duration::from_secs(15)))),
    _ => Err(io::Error::other(
      child
        .failure("Could not start the default WSL distribution. Check wsl.exe --status.")
        .await,
    )),
  }
}

async fn wait_success(child: &mut Process) -> io::Result<()> {
  let status = tokio::time::timeout(START_TIMEOUT, child.wait())
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "The WSL relay did not exit."))??;
  if !status.success() {
    return Err(io::Error::other(
      child
        .failure(&format!("The WSL relay exited ({status})"))
        .await,
    ));
  }
  Ok(())
}

async fn relay(stream: TcpStream, program: &Path, rule: &LocalPortForward) -> io::Result<()> {
  let (mut child, stdout, eof_timeout) = start(program, Some(rule)).await?;
  let stdin = child.stdin().expect("WSL stdin is piped");
  let mut exit = None;
  let closed = async { exit = Some(child.wait().await) };
  relay_stream_with_eof_timeout(stream, stdin, stdout, closed, eof_timeout).await?;
  match exit {
    Some(Ok(status)) if status.success() => Ok(()),
    Some(Ok(status)) => Err(io::Error::other(
      child
        .failure(&format!("The WSL relay exited ({status})"))
        .await,
    )),
    Some(Err(error)) => Err(error),
    None => wait_success(&mut child).await,
  }
}

#[cfg(test)]
mod tests;
