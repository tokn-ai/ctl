//! A forward has one owner even when its host's SSH connection method changes.

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use tests::assert_socket_released;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ctl_ipc::{LocalPortForward, PortForwardState, PortForwardStatus, SshTarget};

use super::{RequestError, State, control_master_is_ready, remote_forward_host};

fn occupied_port_message(forward: &LocalPortForward) -> String {
  format!(
    "Local address {}:{} is already in use. Reuse or stop the existing listener through its owning ctld/application, or choose another local port.",
    remote_forward_host(&forward.bind_address),
    forward.local_port
  )
}

pub(super) fn local_bind_error(forward: &LocalPortForward, error: &io::Error) -> RequestError {
  RequestError::PortForwardFailed(if error.kind() == io::ErrorKind::AddrInUse {
    format!("{} ({error})", occupied_port_message(forward))
  } else {
    format!(
      "Cannot listen on {}:{}: {error}",
      remote_forward_host(&forward.bind_address),
      forward.local_port
    )
  })
}

/// A single observable timestamp per rule, shared by both listeners of Any.
/// This measures attempts by a local client, independent of remote health.
/// Only a control response reads it. No events or disk writes on the data path.
#[derive(Clone, Default)]
pub(super) struct ForwardUsage(Arc<AtomicU64>);

impl ForwardUsage {
  pub(super) fn record(&self) {
    if let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH)
      && let Ok(ms) = u64::try_from(elapsed.as_millis())
      && ms > self.0.load(Ordering::Relaxed)
    {
      self.0.fetch_max(ms, Ordering::Relaxed);
    }
  }

  pub(super) fn last_used_at_ms(&self) -> Option<u64> {
    match self.0.load(Ordering::Relaxed) {
      0 => None,
      ms => Some(ms),
    }
  }
}

pub(super) enum ListenerChange {
  Start(ForwardUsage),
  Stop,
}

use ListenerChange::{Start, Stop};

struct OwnedForward<T> {
  usage: ForwardUsage,
  target: T,
  status: PortForwardStatus,
  // Status polls may report an unavailable master without proving that its
  // listener stopped. Keep cancellation responsibility independently.
  listener_present: bool,
}

impl<T> OwnedForward<T> {
  fn snapshot(&self) -> PortForwardStatus {
    PortForwardStatus {
      last_used_at_ms: self.usage.last_used_at_ms(),
      ..self.status.clone()
    }
  }
}

/// Callers hold `State::forwards` throughout each operation, including listener
/// teardown. Master activation cannot replay a stale list after a move/disable.
pub(super) struct ForwardRegistry<T = SshTarget> {
  records: HashMap<String, OwnedForward<T>>,
  paused: HashSet<T>,
}

impl<T> Default for ForwardRegistry<T> {
  fn default() -> Self {
    Self {
      records: HashMap::new(),
      paused: HashSet::new(),
    }
  }
}

pub(super) trait ForwardControl<T = SshTarget>: Sync {
  fn is_ready(&self, target: &T) -> impl Future<Output = bool> + Send;

  /// Observe an owned listener without authenticating or creating a replacement.
  fn check(
    &self,
    _target: &T,
    _forward: &LocalPortForward,
  ) -> impl Future<Output = Result<(), RequestError>> + Send {
    std::future::ready(Ok(()))
  }

  fn change(
    &self,
    target: &T,
    forward: &LocalPortForward,
    change: ListenerChange,
  ) -> impl Future<Output = Result<(), RequestError>> + Send;
}

pub(super) struct SshForwardControl<'a> {
  pub(super) state: &'a State,
}

impl ForwardControl for SshForwardControl<'_> {
  async fn is_ready(&self, target: &SshTarget) -> bool {
    if cfg!(windows) {
      // Explicit Configure can authenticate a native tunnel without a master.
      return true;
    }
    let Ok(Some(endpoint)) = self.state.existing_endpoint(target) else {
      return false;
    };
    // Unknown health cannot authorize installing listeners. This observation
    // does not start authentication or replace the master.
    control_master_is_ready(target, &endpoint.control_path)
      .await
      .unwrap_or(false)
  }

  async fn check(
    &self,
    target: &SshTarget,
    forward: &LocalPortForward,
  ) -> Result<(), RequestError> {
    if forward.protocol.includes_udp() {
      self
        .state
        .udp_forwards
        .lock()
        .await
        .check(target, forward)?;
    }
    #[cfg(unix)]
    if forward.protocol.includes_tcp() {
      self
        .state
        .shared_forwards
        .lock()
        .await
        .check(target, forward)?;
    }
    #[cfg(windows)]
    if forward.protocol.includes_tcp() {
      self
        .state
        .native_forwards
        .lock()
        .await
        .check(target, forward)?;
    }
    Ok(())
  }

  async fn change(
    &self,
    target: &SshTarget,
    forward: &LocalPortForward,
    change: ListenerChange,
  ) -> Result<(), RequestError> {
    if !forward.protocol.includes_udp() {
      return self.change_tcp(target, forward, change).await;
    }
    let Start(usage) = change else {
      if forward.protocol.includes_tcp() {
        self.change_tcp(target, forward, Stop).await?;
      }
      self
        .state
        .udp_forwards
        .lock()
        .await
        .cancel(target, forward)
        .await;
      return Ok(());
    };
    let path = if cfg!(windows) {
      None
    } else {
      let endpoint = self
        .state
        .existing_endpoint(target)?
        .ok_or(RequestError::HostDisconnected)?;
      self.state.remember_endpoint(target, &endpoint, None);
      Some(endpoint.control_path)
    };
    let mut udp = self.state.udp_forwards.lock().await;
    // Keep startup ownership local until every requested protocol is ready.
    // Dropping this future (client EOF/shutdown) aborts the provisional owner.
    let prepared = udp
      .prepare(
        target,
        path.as_deref(),
        forward,
        &self.state.agent_transports,
        usage.clone(),
      )
      .await?;
    if forward.protocol.includes_tcp()
      && let Err(error) = self.change_tcp(target, forward, Start(usage)).await
    {
      // Any is one rule: a TCP collision must release its newly bound UDP half.
      prepared.stop().await;
      return Err(error);
    }
    // No suspension between committing listeners and recording the rule.
    udp.commit(prepared);
    Ok(())
  }
}

impl SshForwardControl<'_> {
  async fn change_tcp(
    &self,
    target: &SshTarget,
    forward: &LocalPortForward,
    change: ListenerChange,
  ) -> Result<(), RequestError> {
    #[cfg(windows)]
    {
      let mut native = self.state.native_forwards.lock().await;
      match change {
        Stop => {
          native.cancel(target, forward).await;
          Ok(())
        }
        Start(usage) => native.start(target, forward, usage).await,
      }
    }
    #[cfg(unix)]
    {
      let mut listeners = self.state.shared_forwards.lock().await;
      match change {
        Stop => {
          listeners.cancel(target, forward).await;
          Ok(())
        }
        Start(usage) => {
          let endpoint = self
            .state
            .existing_endpoint(target)?
            .ok_or(RequestError::HostDisconnected)?;
          self.state.remember_endpoint(target, &endpoint, None);
          listeners
            .start(target, &endpoint.control_path, forward, usage)
            .await
        }
      }
    }
  }
}

impl<T: Eq + std::hash::Hash> ForwardRegistry<T> {
  /// Cancel exact listeners before forgetting their ownership. Shared SSH
  /// masters and unrelated forwarding definitions remain outside our scope.
  pub(super) async fn shutdown(&mut self, control: &impl ForwardControl<T>) -> bool {
    let mut complete = true;
    for record in self.records.values_mut() {
      if record.listener_present {
        if control
          .change(&record.target, &record.status.forward, Stop)
          .await
          .is_ok()
        {
          record.listener_present = false;
        } else {
          complete = false;
        }
      }
    }
    complete
  }

  pub(super) async fn configure(
    &mut self,
    control: &impl ForwardControl<T>,
    target: T,
    forward: LocalPortForward,
    enabled: bool,
  ) -> Result<PortForwardStatus, RequestError> {
    if let Some(existing) = self.records.get_mut(&forward.forward_id)
      && existing.listener_present
    {
      if enabled
        && !self.paused.contains(&target)
        && existing.target == target
        && existing.status.forward == forward
        && control.is_ready(&existing.target).await
        && control
          .check(&existing.target, &existing.status.forward)
          .await
          .is_ok()
      {
        existing.status = forward_status(existing.status.forward.clone(), Ok(()));
        return Ok(existing.snapshot());
      }
      // Use the retained owner and definition, including an edited/deleted
      // connection method. A failed cancellation must retain that ownership.
      control
        .change(&existing.target, &existing.status.forward, Stop)
        .await?;
    }

    let usage = self
      .records
      .get(&forward.forward_id)
      .filter(|entry| entry.target == target && entry.status.forward == forward)
      .map(|entry| entry.usage.clone());
    if !enabled {
      self.records.remove(&forward.forward_id);
      return Ok(PortForwardStatus {
        forward,
        last_used_at_ms: usage.and_then(|usage| usage.last_used_at_ms()),
        state: PortForwardState::WaitingForAuthentication,
        message: None,
      });
    }

    let usage = usage.unwrap_or_default();
    let status = if !self.paused.contains(&target) && control.is_ready(&target).await {
      let result = control
        .change(&target, &forward, Start(usage.clone()))
        .await;
      forward_status(forward, result)
    } else {
      waiting_status(forward)
    };
    let record = OwnedForward {
      target,
      usage,
      listener_present: status.state == PortForwardState::Active,
      status,
    };
    let snapshot = record.snapshot();
    self
      .records
      .insert(snapshot.forward.forward_id.clone(), record);
    Ok(snapshot)
  }

  pub(super) async fn list(
    &mut self,
    control: &impl ForwardControl<T>,
    target: &T,
  ) -> Vec<PortForwardStatus> {
    let ready = !self.paused.contains(target) && control.is_ready(target).await;
    let mut statuses = Vec::new();
    for record in self
      .records
      .values_mut()
      .filter(|record| record.target == *target)
    {
      if !ready {
        record.status = waiting_status(record.status.forward.clone());
      } else if record.listener_present {
        record.status = forward_status(
          record.status.forward.clone(),
          control.check(target, &record.status.forward).await,
        );
      }
      statuses.push(record.snapshot());
    }
    statuses.sort_by(|left, right| left.forward.forward_id.cmp(&right.forward.forward_id));
    statuses
  }
}

impl ForwardRegistry {
  pub(super) async fn activate(&mut self, control: &impl ForwardControl, target: &SshTarget) {
    if self.paused.contains(target) {
      return;
    }
    for record in self
      .records
      .values_mut()
      .filter(|record| record.target == *target && !record.listener_present)
    {
      let result = control
        .change(target, &record.status.forward, Start(record.usage.clone()))
        .await;
      record.listener_present = result.is_ok();
      record.status = forward_status(record.status.forward.clone(), result);
    }
  }

  pub(super) fn pause(&mut self, target: &SshTarget) {
    self.paused.insert(target.clone());
    for record in self
      .records
      .values_mut()
      .filter(|record| record.target == *target)
    {
      record.status = waiting_status(record.status.forward.clone());
    }
  }

  /// A shared master's lifetime is outside ctld's control. Disconnect only
  /// this client's listeners, retaining definitions for an explicit reconnect.
  pub(super) async fn disconnect(
    &mut self,
    control: &impl ForwardControl,
    target: &SshTarget,
  ) -> Result<(), RequestError> {
    self.pause(target);
    for record in self
      .records
      .values_mut()
      .filter(|record| record.target == *target)
    {
      if record.listener_present {
        control.change(target, &record.status.forward, Stop).await?;
        record.listener_present = false;
      }
    }
    Ok(())
  }

  pub(super) fn resume(&mut self, target: &SshTarget) {
    self.paused.remove(target);
  }
}

fn waiting_status(forward: LocalPortForward) -> PortForwardStatus {
  PortForwardStatus {
    forward,
    last_used_at_ms: None,
    state: PortForwardState::WaitingForAuthentication,
    message: Some("Connect this host to activate the forward.".into()),
  }
}

fn forward_status(
  forward: LocalPortForward,
  result: Result<(), RequestError>,
) -> PortForwardStatus {
  match result {
    Ok(()) => PortForwardStatus {
      forward,
      last_used_at_ms: None,
      state: PortForwardState::Active,
      message: None,
    },
    Err(error) => PortForwardStatus {
      forward,
      last_used_at_ms: None,
      state: PortForwardState::Error,
      message: Some(error.to_string()),
    },
  }
}
