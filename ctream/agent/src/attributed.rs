//! Host-side SDK adapter. The daemon owns all input and its audit lifecycle.
use ctream_agent::{
  daemon::{Authority, DisconnectGuard},
  desktop_input::{DesktopTransport, InputRequest},
};
use ctream_client::{
  Client,
  sdk::{self, Mutation, SessionAuthority, SessionProtocol},
};
use ctream_proto::Target;
use std::{
  io,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};
use tokio::sync::watch;

mod input;

#[cfg(target_os = "macos")]
use crate::macos::original_frame;
#[cfg(any(target_os = "linux", windows))]
use ctream_agent::daemon::original_frame;

pub(super) fn serve(
  target: Target,
  agent_id: &str,
  window: Option<&str>,
  protocol: SessionProtocol,
) -> ctream_driver::Result<()> {
  let session_id = uuid::Uuid::new_v4().to_string();
  let authority = Authority::connect(target, window, agent_id, &session_id)?;
  serve_with(authority, target, window, protocol, io::stdin())
}

pub(super) fn serve_with(
  authority: Authority,
  target: Target,
  window: Option<&str>,
  protocol: SessionProtocol,
  input: impl io::Read + Send + 'static,
) -> ctream_driver::Result<()> {
  let client = Client::new(DesktopTransport::new(None)?);
  let input = input::monitor(input)?;
  let mut controller = Controller {
    authority,
    input_saturated: input.saturated,
    held_button: None,
    input_interrupted: Arc::default(),
  };
  let session = sdk::run_host_session(
    &client,
    target,
    window.map(str::to_owned),
    input.requests,
    io::stdout().lock(),
    protocol,
    &mut controller,
  );
  // A public EOF can already have closed the private lane while stdout was
  // blocked. This is a successful caller-initiated disconnect.
  let closed = controller.authority.close().or_else(|error| {
    if controller.input_interrupted.load(Ordering::Acquire)
      && matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
          | io::ErrorKind::BrokenPipe
          | io::ErrorKind::ConnectionReset
          | io::ErrorKind::NotConnected
      )
    {
      Ok(())
    } else {
      Err(error)
    }
  });
  session.and(closed)?;
  input
    .reader
    .join()
    .map_err(|_| io::Error::other("SDK input reader stopped"))??;
  Ok(())
}

struct Controller {
  authority: Authority,
  input_saturated: watch::Receiver<bool>,
  held_button: Option<(uuid::Uuid, DisconnectGuard)>,
  input_interrupted: Arc<AtomicBool>,
}

impl SessionAuthority for Controller {
  fn original_frame(
    &self,
    target: Target,
    window: Option<&str>,
  ) -> io::Result<ctream_driver::Frame> {
    original_frame(target, window)
  }
  fn acquire(&mut self, ttl_ms: u64) -> io::Result<String> {
    self.authority.acquire(ttl_ms)
  }
  fn release(&mut self, token: &str) -> io::Result<()> {
    self.authority.release(token)?;
    self.held_button.take();
    Ok(())
  }
  fn dispatch(&mut self, token: Option<&str>, action: Mutation) -> io::Result<String> {
    if let Mutation::ButtonDown { gesture_id, .. } = action {
      let mut input = self.input_saturated.clone();
      let interrupted = self.input_interrupted.clone();
      let guard = self.authority.interrupt_on_disconnect(async move {
        let _ = input.wait_for(|full| *full).await;
        interrupted.store(true, Ordering::Release);
      })?;
      let receipt = self
        .authority
        .execute(token, InputRequest::Sdk { action })?;
      self.held_button = Some((gesture_id, guard));
      Ok(receipt)
    } else if let Mutation::ButtonUp { gesture_id, .. } = action {
      let receipt = self
        .authority
        .execute(token, InputRequest::Sdk { action })?;
      if self
        .held_button
        .as_ref()
        .is_some_and(|(id, _)| *id == gesture_id)
      {
        self.held_button.take();
      }
      Ok(receipt)
    } else if matches!(action, Mutation::HoldKeys { .. }) {
      self
        .authority
        .execute_until(token, InputRequest::Sdk { action }, async {
          // Saturation can hide an upstream EOF until the hold releases.
          // Dropping the sender is EOF even when no backlog formed.
          let _ = self.input_saturated.wait_for(|full| *full).await;
        })
    } else {
      self.authority.execute(token, InputRequest::Sdk { action })
    }
  }
}
