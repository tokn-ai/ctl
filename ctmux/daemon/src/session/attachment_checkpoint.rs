use super::{AttachmentRecord, Terminal, lock, presence::AttachmentPeer};
use crate::server::MAX_ATTACHMENT_LIVENESS_TIMEOUT;
use ctmux_proto::{BorrowTimeout, LeaseKind};
#[cfg(unix)]
use nix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use std::{
  collections::{HashMap, HashSet},
  sync::Arc,
  time::Duration,
};
use thiserror::Error;
use tokio::{sync::watch, time::Instant};
use uuid::Uuid;

#[derive(Debug, Error)]
pub(super) enum AttachmentCheckpointError {
  #[error("attachment transports must be suspended before checkpointing")]
  LiveAttachment,
  #[error("closing or uncommitted attachment lease ownership")]
  LeaseOwnership,
  #[error("invalid attachment checkpoint: {0}")]
  Invalid(&'static str),
  #[error("attachment reconnect clock is out of range")]
  Clock,
}

/// Tokens and peer labels stay in the private handoff manifest. Expiry is
/// transferred on the same host and boot as the PTY descriptors.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AttachmentCheckpoint {
  attachments: Vec<SavedAttachment>,
  input_owner: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  input_revision: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  loan: Option<SavedLoan>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedLoan {
  lender: Option<String>,
  timeout: BorrowTimeout,
  deadline_ns: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedAttachment {
  token: String,
  attachment_id: String,
  peer: AttachmentPeer,
  generation: u64,
  reconnect_deadline_ns: u64,
}

impl AttachmentCheckpoint {
  /// The caller has drained live transports and terminal writes. An expiry
  /// already between removing its record and releasing input is retriable.
  pub(super) fn capture(terminal: &Terminal) -> Result<Self, AttachmentCheckpointError> {
    let stamp = monotonic_ns()?;
    let now = Instant::now();
    let records = lock(&terminal.attachments);
    let leases = terminal
      .leases
      .try_lock()
      .map_err(|_| AttachmentCheckpointError::LeaseOwnership)?;
    if leases.owners.lease_owner(LeaseKind::Layout).is_some() {
      return Err(AttachmentCheckpointError::LeaseOwnership);
    }
    let mut attachments = Vec::with_capacity(records.len());
    for (token, record) in records.iter() {
      let deadline = record
        .reconnect_deadline
        .ok_or(AttachmentCheckpointError::LiveAttachment)?;
      attachments.push(SavedAttachment {
        token: token.clone(),
        attachment_id: record.attachment_id.clone(),
        peer: record.peer.clone(),
        generation: record.generation,
        reconnect_deadline_ns: absolute_deadline_ns(deadline, now, stamp)?,
      });
    }
    attachments.sort_unstable_by(|left, right| left.token.cmp(&right.token));
    let checkpoint = Self {
      attachments,
      input_owner: leases.owner().map(str::to_owned),
      input_revision: (leases.revision != 0).then_some(leases.revision),
      loan: match &leases.loan {
        Some(loan) => Some(SavedLoan {
          lender: loan.lender.clone(),
          timeout: loan.timeout,
          deadline_ns: absolute_deadline_ns(loan.deadline, now, stamp)?,
        }),
        None => None,
      },
    };
    checkpoint.validate_at(stamp)?;
    Ok(checkpoint)
  }

  pub(super) fn attachment_ids(&self) -> impl Iterator<Item = &str> {
    self
      .attachments
      .iter()
      .map(|record| record.attachment_id.as_str())
  }

  /// Validate before adopting native resources. Restore rechecks before install.
  pub(super) fn validate(&self) -> Result<(), AttachmentCheckpointError> {
    self.validate_at(monotonic_ns()?)
  }

  fn validate_at(&self, stamp: u64) -> Result<(), AttachmentCheckpointError> {
    let mut tokens = HashSet::with_capacity(self.attachments.len());
    let mut ids = HashSet::with_capacity(self.attachments.len());
    for saved in &self.attachments {
      if saved.token.len() != 32
        || Uuid::try_parse(&saved.token).is_err()
        || saved.attachment_id.len() != 36
        || Uuid::try_parse(&saved.attachment_id).is_err()
        || !valid_peer(&saved.peer)
        || !tokens.insert(saved.token.as_str())
        || !ids.insert(saved.attachment_id.as_str())
      {
        return Err(AttachmentCheckpointError::Invalid(
          "invalid or duplicate attachment",
        ));
      }
      let remaining = Duration::from_nanos(saved.reconnect_deadline_ns.saturating_sub(stamp));
      if remaining > MAX_ATTACHMENT_LIVENESS_TIMEOUT {
        return Err(AttachmentCheckpointError::Invalid(
          "reconnect deadline exceeds grace limit",
        ));
      }
    }
    if self.input_revision == Some(u64::MAX)
      || self
        .input_owner
        .as_deref()
        .is_some_and(|owner| !ids.contains(owner))
    {
      return Err(AttachmentCheckpointError::LeaseOwnership);
    }
    if let Some(loan) = &self.loan
      && (self.input_owner.is_none()
        || loan.lender == self.input_owner
        || loan.lender.as_deref().is_some_and(|id| !ids.contains(id))
        || loan.timeout.milliseconds() == 0
        || Duration::from_nanos(loan.deadline_ns.saturating_sub(stamp))
          > Duration::from_millis(u64::from(loan.timeout.milliseconds())))
    {
      return Err(AttachmentCheckpointError::LeaseOwnership);
    }
    Ok(())
  }

  /// Restore into a prepared, inactive terminal and return the IDs that
  /// expired during the cut, so the registry can omit any matching layout owner.
  pub(super) fn restore(
    self,
    terminal: &Terminal,
  ) -> Result<Vec<String>, AttachmentCheckpointError> {
    let now = Instant::now();
    let stamp = monotonic_ns()?;
    self.validate_at(stamp)?;
    let mut restored = HashMap::with_capacity(self.attachments.len());
    let mut expired = Vec::new();
    for saved in self.attachments {
      if saved.reconnect_deadline_ns <= stamp {
        expired.push(saved.attachment_id);
        continue;
      }
      let deadline = now + Duration::from_nanos(saved.reconnect_deadline_ns - stamp);
      restored.insert(
        saved.token,
        AttachmentRecord {
          attachment_id: saved.attachment_id,
          attached_sent: false,
          peer: saved.peer,
          generation: saved.generation,
          reconnect_deadline: Some(deadline),
          superseded: watch::Sender::new(saved.generation),
        },
      );
    }
    let mut records = lock(&terminal.attachments);
    let mut leases = lock(&terminal.leases);
    if !records.is_empty()
      || leases.owners.lease_owner(LeaseKind::Input).is_some()
      || leases.owners.lease_owner(LeaseKind::Layout).is_some()
    {
      return Err(AttachmentCheckpointError::Invalid(
        "restore requires an empty terminal",
      ));
    }
    *records = restored;
    let mut owner = self.input_owner.filter(|id| !expired.contains(id));
    let mut revision = self.input_revision.unwrap_or_default();
    if let Some(loan) = self.loan {
      let lender = loan.lender.filter(|id| !expired.contains(id));
      if owner.is_none() || loan.deadline_ns <= stamp {
        owner = lender;
        revision += 1;
      } else {
        leases.loan = Some(super::input::Loan {
          lender,
          timeout: loan.timeout,
          deadline: now + Duration::from_nanos(loan.deadline_ns - stamp),
        });
      }
    }
    if let Some(owner) = owner {
      leases.acquire(&owner);
    }
    leases.restore_revision(revision);
    Ok(expired)
  }
}

impl Terminal {
  /// Start timers after installed views can release their restored layout
  /// leases. Finish any expiry that came due during registry installation now.
  pub(super) fn rearm_attachment_deadlines(self: &Arc<Self>) {
    if lock(&self.leases).loan.is_some() {
      self.arm_input_deadline();
    }
    let pending: Vec<_> = lock(&self.attachments)
      .iter()
      .filter_map(|(token, record)| {
        let deadline = record.reconnect_deadline?;
        Some((token.clone(), record.generation, deadline))
      })
      .collect();
    for (token, generation, deadline) in pending {
      if deadline <= Instant::now() {
        self.expire_attachment(&token, generation);
      } else {
        self.arm_attachment_expiry(token, generation, deadline);
      }
    }
  }
}

fn valid_peer(peer: &AttachmentPeer) -> bool {
  match peer {
    AttachmentPeer::Process(identity) => identity.validate(),
    AttachmentPeer::Legacy { name, version } => [name, version].iter().all(|label| {
      !label.trim().is_empty() && label.len() <= 64 && !label.chars().any(char::is_control)
    }),
  }
}

#[cfg(windows)]
fn monotonic_ns() -> Result<u64, AttachmentCheckpointError> {
  ctmux_pty_host::uptime_ms()
    .checked_mul(1_000_000)
    .ok_or(AttachmentCheckpointError::Clock)
}

#[cfg(unix)]
fn monotonic_ns() -> Result<u64, AttachmentCheckpointError> {
  // Match Instant so sleep across exec counts the same as in one process.
  #[cfg(target_os = "macos")]
  let clock = ClockId::from_raw(nix::libc::CLOCK_UPTIME_RAW);
  #[cfg(not(target_os = "macos"))]
  let clock = ClockId::CLOCK_MONOTONIC;
  let stamp = clock_gettime(clock).map_err(|_| AttachmentCheckpointError::Clock)?;
  let seconds = u64::try_from(stamp.tv_sec()).map_err(|_| AttachmentCheckpointError::Clock)?;
  let nanos = u64::try_from(stamp.tv_nsec()).map_err(|_| AttachmentCheckpointError::Clock)?;
  seconds
    .checked_mul(1_000_000_000)
    .and_then(|seconds| seconds.checked_add(nanos))
    .ok_or(AttachmentCheckpointError::Clock)
}

fn absolute_deadline_ns(
  deadline: Instant,
  now: Instant,
  stamp: u64,
) -> Result<u64, AttachmentCheckpointError> {
  if let Some(remaining) = deadline.checked_duration_since(now) {
    let remaining =
      u64::try_from(remaining.as_nanos()).map_err(|_| AttachmentCheckpointError::Clock)?;
    return stamp
      .checked_add(remaining)
      .ok_or(AttachmentCheckpointError::Clock);
  }
  let overdue = now.duration_since(deadline).as_nanos();
  Ok(stamp.saturating_sub(u64::try_from(overdue).unwrap_or(u64::MAX)))
}
