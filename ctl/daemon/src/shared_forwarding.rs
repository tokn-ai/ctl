//! TCP listeners owned by ctld, independent of the SSH master.

#[cfg(unix)]
mod mux;

#[cfg(all(unix, test))]
mod tests;

#[cfg(unix)]
use std::collections::HashMap;
use std::future::Future;
use std::io;
#[cfg(unix)]
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
use ctl_ipc::{LocalPortForward, SshTarget};
use tokio::io::AsyncWriteExt as _;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use super::port_forwarding::ForwardUsage;
#[cfg(unix)]
use super::{RequestError, validate_forward};

#[cfg(unix)]
#[derive(Default)]
pub(super) struct SharedForwardRegistry {
  listeners: HashMap<(SshTarget, LocalPortForward), OwnedListener>,
}

pub(super) struct OwnedListener {
  shutdown: Option<oneshot::Sender<()>>,
  task: Option<JoinHandle<()>>,
}

// An aborted client or a temporary descriptor shortage must not tear down
// existing channels. Keep the delay inside the accept future so shutdown
// and completed channels can always interrupt it.
async fn accept_with_backoff<T, F: Future<Output = io::Result<T>>>(
  mut accept: impl FnMut() -> F,
) -> io::Result<T> {
  let mut delay = Duration::from_millis(10);
  loop {
    match accept().await {
      Ok(client) => return Ok(client),
      Err(error)
        if matches!(
          error.kind(),
          io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
        ) =>
      {
        return Err(error);
      }
      Err(_) => {
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(1));
      }
    }
  }
}

impl Drop for OwnedListener {
  fn drop(&mut self) {
    if let Some(task) = &self.task {
      task.abort();
    }
  }
}

impl OwnedListener {
  pub(super) fn is_finished(&self) -> bool {
    self.task.as_ref().is_none_or(JoinHandle::is_finished)
  }

  pub(super) async fn stop(mut self) {
    if let Some(shutdown) = self.shutdown.take() {
      let _ = shutdown.send(());
    }
    if let Some(task) = self.task.take() {
      let _ = task.await;
    }
  }

  pub(super) fn spawn<F, Fut>(
    listener: TcpListener,
    usage: ForwardUsage,
    open_channel: F,
    supervisor: impl Future<Output = ()> + Send + 'static,
  ) -> Self
  where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
  {
    let (shutdown, mut stop) = oneshot::channel();
    let task = tokio::spawn(async move {
      tokio::pin!(supervisor);
      let mut channels = JoinSet::new();
      loop {
        tokio::select! {
          biased;
          _ = &mut stop => break,
          () = &mut supervisor => break,
          _ = channels.join_next(), if !channels.is_empty() => {},
          accepted = accept_with_backoff(|| listener.accept()) => match accepted {
            Ok((stream, _)) => {
              usage.record();
              channels.spawn(open_channel(stream));
            }
            Err(_) => break,
          },
        }
      }
      drop(listener);
      // Dropping the mux client closes just its channel. On Windows each
      // channel owns the SSH process and its ProxyCommand descendants.
      channels.shutdown().await;
    });
    Self {
      shutdown: Some(shutdown),
      task: Some(task),
    }
  }
}

#[cfg(unix)]
impl SharedForwardRegistry {
  pub(super) fn check(
    &self,
    target: &SshTarget,
    forward: &LocalPortForward,
  ) -> Result<(), RequestError> {
    if self
      .listeners
      .get(&(target.clone(), forward.clone()))
      .is_none_or(OwnedListener::is_finished)
    {
      return Err(RequestError::PortForwardFailed(
        "The TCP forwarding listener stopped. Enable it again to reconnect.".into(),
      ));
    }
    Ok(())
  }

  pub(super) async fn shutdown(&mut self) {
    for (_, listener) in self.listeners.drain() {
      listener.stop().await;
    }
  }

  pub(super) async fn start(
    &mut self,
    target: &SshTarget,
    control_path: &Path,
    forward: &LocalPortForward,
    usage: ForwardUsage,
  ) -> Result<(), RequestError> {
    let channel_path = control_path.to_owned();
    let channel_forward = forward.clone();
    self
      .start_with(target, forward, usage, move |stream| {
        let path = channel_path.clone();
        let forward = channel_forward.clone();
        async move {
          let _ = mux::relay(stream, &path, &forward).await;
        }
      })
      .await
  }

  async fn start_with<F, Fut>(
    &mut self,
    target: &SshTarget,
    forward: &LocalPortForward,
    usage: ForwardUsage,
    open_channel: F,
  ) -> Result<(), RequestError>
  where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
  {
    validate_forward(forward)?;
    let key = (target.clone(), forward.clone());
    if self.listeners.contains_key(&key) {
      return Ok(());
    }
    // Binding the exact address also detects a collision with a listener owned
    // by Terminal or another application. Never cancel the shared master's
    // forwarding configuration to make this port available.
    let listener = TcpListener::bind((forward.bind_address.as_str(), forward.local_port))
      .await
      .map_err(|error| super::port_forwarding::local_bind_error(forward, &error))?;
    self.start_listener(key, listener, usage, open_channel);
    Ok(())
  }

  fn start_listener<F, Fut>(
    &mut self,
    key: (SshTarget, LocalPortForward),
    listener: TcpListener,
    usage: ForwardUsage,
    open_channel: F,
  ) where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
  {
    self.listeners.insert(
      key,
      OwnedListener::spawn(listener, usage, open_channel, std::future::pending()),
    );
  }

  /// Returns whether this registry owned the exact forwarding definition.
  pub(super) async fn cancel(&mut self, target: &SshTarget, forward: &LocalPortForward) -> bool {
    let Some(listener) = self.listeners.remove(&(target.clone(), forward.clone())) else {
      return false;
    };
    listener.stop().await;
    true
  }
}

pub(super) async fn relay_stream(
  stream: TcpStream,
  stdin: impl tokio::io::AsyncWrite + Unpin,
  stdout: impl tokio::io::AsyncRead + Unpin,
  channel_closed: impl Future<Output = ()>,
) -> io::Result<()> {
  relay_stream_with_eof_timeout(stream, stdin, stdout, channel_closed, None).await
}

pub(super) async fn relay_stream_with_eof_timeout(
  stream: TcpStream,
  mut stdin: impl tokio::io::AsyncWrite + Unpin,
  mut stdout: impl tokio::io::AsyncRead + Unpin,
  channel_closed: impl Future<Output = ()>,
  eof_timeout: Option<Duration>,
) -> io::Result<()> {
  let (mut reader, mut writer) = stream.into_split();
  let upload = async move {
    // A local client can keep its write side open after the channel exits.
    // Stop waiting for its input, but still drain any buffered response.
    let result = tokio::select! {
      biased;
      result = tokio::io::copy(&mut reader, &mut stdin) => result,
      () = channel_closed => return Ok(()),
    };
    // Closing the pipe forwards a local TCP half-close as SSH channel EOF.
    // Keeping ChildStdin alive while awaiting stdout would deadlock peers
    // that produce their final response only after receiving EOF.
    drop(stdin);
    // A short-lived SSH channel may close stdin while its final response is
    // still buffered in stdout. Drain that response rather than cancelling
    // download as soon as a write observes the closed pipe.
    match result {
      Ok(_) => Ok(()),
      Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
      Err(error) => Err(error),
    }
  };
  let download = async {
    tokio::io::copy(&mut stdout, &mut writer).await?;
    writer.shutdown().await
  };
  let Some(limit) = eof_timeout else {
    tokio::try_join!(upload, download)?;
    return Ok(());
  };
  // A transport without shutdown(SHUT_WR) cannot tell the peer to stop
  // waiting for input. Bound the response only after the client sends EOF.
  tokio::pin!(upload, download);
  tokio::select! {
    result = &mut upload => {
      result?;
      tokio::time::timeout(limit, download).await.map_err(|_| {
        io::Error::new(io::ErrorKind::TimedOut, "Timed out waiting for the final TCP response")
      })?
    }
    result = &mut download => {
      result?;
      upload.await
    }
  }
}
