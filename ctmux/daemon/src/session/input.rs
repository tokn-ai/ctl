//! One negotiation per terminal. The lease and its timers share the same lock
//! as PTY writes, so input at the veto boundary has a single ordering.
use super::{SessionControlError, Terminal, lock};
use ctmux_core::AttachmentLeaseRegistry;
use ctmux_proto::{
  BorrowTimeout, BorrowedInput, INPUT_VETO_MS, InputControl, InputDecision, InputOutcome,
  InputRequest, LeaseKind, LeaseStatus, PendingInput,
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};

#[derive(Clone, Copy)]
pub(crate) enum InputAction {
  Request {
    request: InputRequest,
    expected_revision: u64,
  },
  Respond {
    request_id: u64,
    decision: InputDecision,
  },
}

struct Pending {
  id: u64,
  requester: String,
  label: String,
  request: InputRequest,
  deadline: Instant,
}

pub(super) struct Loan {
  pub lender: Option<String>,
  pub timeout: BorrowTimeout,
  pub deadline: Instant,
}

#[derive(Default)]
pub(super) struct InputLeases {
  pub owners: AttachmentLeaseRegistry,
  pending: Option<Pending>,
  pub loan: Option<Loan>,
  pub(super) revision: u64,
  serial: u64,
  timer_running: bool,
  outcomes: HashMap<String, InputOutcome>,
}

fn duration(ms: u32) -> Duration {
  Duration::from_millis(u64::from(ms))
}

fn remaining(deadline: Instant, now: Instant) -> u32 {
  u32::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(u32::MAX)
}

impl InputLeases {
  pub(super) fn owner(&self) -> Option<&str> {
    self.owners.lease_owner(LeaseKind::Input)
  }

  fn changed(&mut self) {
    self.serial = self.serial.checked_add(1).expect("input serial exhausted");
  }

  fn owner_changed(&mut self, handoff: bool) {
    self.changed();
    // Keep ordinary passive sessions on the original byte framing. Once a
    // handoff has occurred, even a passive reacquisition starts a new turn.
    if handoff || self.revision != 0 {
      self.revision = self.serial;
    }
  }

  #[cfg(unix)]
  pub(super) fn restore_revision(&mut self, revision: u64) {
    self.revision = revision;
    self.serial = self.serial.max(revision);
  }

  pub(super) fn status(&self, id: &str, now: Instant) -> LeaseStatus {
    let mut status = self.owners.status(id, LeaseKind::Input);
    let outcome = self.outcomes.get(id).copied();
    if self.revision == 0 && self.pending.is_none() && self.loan.is_none() && outcome.is_none() {
      return status;
    }
    status.input_control = Some(Box::new(InputControl {
      revision: self.revision,
      pending: self.pending.as_ref().map(|p| PendingInput {
        request_id: p.id,
        request: p.request,
        requester: p.label.clone(),
        by_client: p.requester == id,
        remaining_ms: remaining(p.deadline, now),
      }),
      borrowed: self.loan.as_ref().map(|loan| BorrowedInput {
        timeout: loan.timeout,
        lent_by_client: loan.lender.as_deref() == Some(id),
        remaining_ms: remaining(loan.deadline, now),
      }),
      outcome,
    }));
    status
  }

  fn deadline(&self) -> Option<Instant> {
    self
      .pending
      .as_ref()
      .map(|p| p.deadline)
      .or_else(|| self.loan.as_ref().map(|loan| loan.deadline))
  }

  fn advance(&mut self, now: Instant) {
    if self.pending.as_ref().is_some_and(|p| now >= p.deadline) {
      let pending = self.pending.take().expect("due request");
      self.grant(&pending.requester, pending.request, now);
    } else if self.loan.as_ref().is_some_and(|loan| now >= loan.deadline) {
      self.return_input(Some(InputOutcome::TimedOut));
    }
  }

  // Passive attach and retry can only take an unheld lease.
  pub(super) fn acquire(&mut self, id: &str) {
    if self.owner().is_none() {
      let _ = self.owners.acquire(id, LeaseKind::Input);
      self.outcomes.remove(id);
      self.owner_changed(false);
    }
  }

  fn grant(&mut self, id: &str, request: InputRequest, now: Instant) {
    let previous = self.owner().map(str::to_owned);
    if let Some(owner) = &previous {
      let _ = self.owners.release(owner, LeaseKind::Input);
    }
    let _ = self.owners.acquire(id, LeaseKind::Input);
    self.outcomes.remove(id);
    self.loan = match request {
      InputRequest::Acquire => None,
      InputRequest::Borrow { timeout } => Some(Loan {
        lender: previous,
        timeout,
        deadline: now + duration(timeout.milliseconds()),
      }),
    };
    self.owner_changed(true);
  }

  fn return_input(&mut self, reason: Option<InputOutcome>) {
    let loan = self.loan.take().expect("active loan");
    let borrower = self.owner().expect("borrower owns input").to_owned();
    let _ = self.owners.release(&borrower, LeaseKind::Input);
    if let Some(reason) = reason {
      self.outcomes.insert(borrower, reason);
    }
    if let Some(lender) = loan.lender {
      self.outcomes.remove(&lender);
      let _ = self.owners.acquire(&lender, LeaseKind::Input);
    }
    self.owner_changed(true);
  }

  fn refuse(&mut self, reason: InputOutcome) {
    let pending = self.pending.take().expect("pending input request");
    self.outcomes.insert(pending.requester, reason);
    self.changed();
  }

  pub(super) fn cancel_pending(&mut self, id: &str) {
    if self
      .pending
      .as_ref()
      .is_some_and(|p| p.requester == id || self.owner() == Some(id))
    {
      self.refuse(InputOutcome::Cancelled);
    }
  }

  pub(super) fn release(&mut self, id: &str) {
    self.cancel_pending(id);
    self.outcomes.remove(id);
    if self.owner() == Some(id) {
      if self.loan.is_some() {
        self.return_input(None);
      } else {
        let _ = self.owners.release(id, LeaseKind::Input);
        // A free pane has no writer. Keep the last revision until the next
        // grant so a request racing this release can still claim it.
        self.changed();
      }
    }
  }

  pub(super) fn detach(&mut self, id: &str) {
    self.release(id);
    if let Some(loan) = &mut self.loan
      && loan.lender.as_deref() == Some(id)
    {
      // Never restore a detached attachment. The borrower's deadline stays put.
      loan.lender = None;
      self.changed();
    }
  }

  fn request(
    &mut self,
    id: &str,
    label: String,
    request: InputRequest,
    expected_revision: u64,
    owner_available: bool,
    now: Instant,
  ) -> Result<(), InputOutcome> {
    if expected_revision != self.revision {
      return Err(InputOutcome::Stale);
    }
    if self.owner() == Some(id) {
      return if matches!(request, InputRequest::Acquire) && self.loan.is_none() {
        Ok(())
      } else {
        Err(InputOutcome::Busy)
      };
    }
    if let Some(loan) = &self.loan {
      if loan.lender.as_deref() == Some(id) && request == InputRequest::Acquire {
        self.return_input(Some(InputOutcome::Reclaimed));
        return Ok(());
      }
      return Err(InputOutcome::Busy);
    }
    if let Some(pending) = &self.pending {
      return if pending.requester == id && pending.request == request {
        Ok(())
      } else {
        Err(InputOutcome::Busy)
      };
    }
    if self.owner().is_none() {
      self.grant(id, request, now);
    } else if owner_available {
      self.outcomes.remove(id);
      self.changed();
      self.pending = Some(Pending {
        id: self.serial,
        requester: id.into(),
        label,
        request,
        deadline: now + duration(INPUT_VETO_MS),
      });
    } else {
      return Err(InputOutcome::Unavailable);
    }
    Ok(())
  }

  fn respond(
    &mut self,
    id: &str,
    request_id: u64,
    decision: InputDecision,
    now: Instant,
  ) -> Result<(), InputOutcome> {
    let Some(pending) = &self.pending else {
      return Err(InputOutcome::Stale);
    };
    if pending.id != request_id {
      return Err(InputOutcome::Stale);
    }
    match decision {
      InputDecision::Cancel if pending.requester == id => self.refuse(InputOutcome::Cancelled),
      InputDecision::Decline if self.owner() == Some(id) => self.refuse(InputOutcome::Declined),
      InputDecision::Allow if self.owner() == Some(id) => {
        let pending = self.pending.take().expect("checked request");
        self.grant(&pending.requester, pending.request, now);
      }
      _ => return Err(InputOutcome::Unavailable),
    }
    Ok(())
  }

  fn accept_input(&mut self, id: &str, revision: Option<u64>, active: bool, now: Instant) -> bool {
    if self.owner() != Some(id) || revision.is_some_and(|revision| revision != self.revision) {
      return false;
    }
    if active {
      if self.pending.is_some() {
        self.refuse(InputOutcome::OwnerActive);
      }
      if let Some(loan) = &mut self.loan
        && let BorrowTimeout::IdleMs(ms) = loan.timeout
      {
        loan.deadline = now + duration(ms);
      }
    }
    true
  }
}

impl Terminal {
  pub(crate) fn mark_attached(&self, token: &str, generation: u64) {
    if let Some(record) = lock(&self.attachments).get_mut(token)
      && record.generation == generation
    {
      record.attached_sent = true;
    }
  }

  pub(crate) fn subscribe_input_leases(&self) -> watch::Receiver<()> {
    self.input_lease_updates.subscribe()
  }

  /// Linearize due timeouts before accepting even a queued input frame.
  /// Never publish shell metadata under the lease or PTY writer lock.
  pub(super) fn change_input<T>(&self, change: impl FnOnce(&mut InputLeases, Instant) -> T) -> T {
    let mut leases = lock(&self.leases);
    let now = Instant::now();
    let before = leases.serial;
    let revision = leases.revision;
    leases.advance(now);
    let result = change(&mut leases, now);
    let changed = before != leases.serial;
    let refresh =
      revision != leases.revision || (changed && revision != 0 && leases.owner().is_none());
    drop(leases);
    if changed {
      self.input_lease_updates.send_replace(());
    }
    if refresh {
      self.refresh_shell_state_for_visibility();
    }
    result
  }

  /// Only the receiving transport consumes a refusal. Reading ownership for
  /// command visibility or collecting diagnostics must never swallow it.
  pub(crate) fn take_input_update(&self, id: &str) -> LeaseStatus {
    self.change_input(|leases, now| {
      let status = leases.status(id, now);
      leases.outcomes.remove(id);
      status
    })
  }

  pub(super) fn acquire_input_if_free(&self, id: &str) -> LeaseStatus {
    self.change_input(|leases, now| {
      leases.acquire(id);
      leases.status(id, now)
    })
  }

  pub(super) fn release_input(&self, id: &str) -> LeaseStatus {
    self.change_input(|leases, now| {
      leases.release(id);
      leases.status(id, now)
    })
  }

  pub(crate) fn input_action(
    self: &Arc<Self>,
    token: &str,
    generation: u64,
    action: InputAction,
  ) -> Option<LeaseStatus> {
    let (status, start_timer) = self.change_input(|leases, now| {
      let records = lock(&self.attachments);
      let Some(record) = records.get(token).filter(|record| {
        record.generation == generation
          && record.reconnect_deadline.is_none()
          && record.attached_sent
      }) else {
        return (None, false);
      };
      let id = &record.attachment_id;
      let already_timed = leases.deadline().is_some();
      let result = match action {
        InputAction::Request {
          request,
          expected_revision,
        } => {
          // An older writer can still veto with ordinary input. Wait for an
          // active transport so every writer gets the full window to type.
          let available = records.values().any(|other| {
            other.attached_sent
              && other.reconnect_deadline.is_none()
              && Some(other.attachment_id.as_str()) == leases.owner()
          });
          leases.request(
            id,
            record.peer.input_label(),
            request,
            expected_revision,
            available,
            now,
          )
        }
        InputAction::Respond {
          request_id,
          decision,
        } => leases.respond(id, request_id, decision, now),
      };
      let mut status = leases.status(id, now);
      if let Err(reason) = result {
        status
          .input_control
          .get_or_insert_with(Default::default)
          .outcome = Some(reason);
      }
      (Some(status), !already_timed && leases.deadline().is_some())
    });
    if start_timer {
      self.arm_input_deadline();
    }
    status
  }

  pub(super) fn arm_input_deadline(self: &Arc<Self>) {
    {
      let mut leases = lock(&self.leases);
      if leases.timer_running || leases.deadline().is_none() {
        return;
      }
      leases.timer_running = true;
    }
    let mut updates = self.subscribe_input_leases();
    let terminal = Arc::downgrade(self);
    tokio::spawn(async move {
      loop {
        updates.borrow_and_update();
        let Some(deadline) = terminal.upgrade().and_then(|terminal| {
          terminal.change_input(|leases, _| {
            let deadline = leases.deadline();
            leases.timer_running = deadline.is_some();
            deadline
          })
        }) else {
          return;
        };
        // Idle input only moves a deadline later. Recheck it on wake without
        // allocating a new timer task for every keystroke.
        tokio::select! {
          () = tokio::time::sleep_until(deadline) => {}
          changed = updates.changed() => if changed.is_err() { return; },
        }
      }
    });
  }

  pub(crate) fn write_input_for_lease(
    &self,
    id: &str,
    revision: Option<u64>,
    data: &[u8],
    terminal_reply: bool,
  ) -> Result<(), SessionControlError> {
    self.change_input(|leases, now| {
      if !leases.accept_input(id, revision, !terminal_reply && !data.is_empty(), now) {
        return Err(if leases.owner() == Some(id) {
          SessionControlError::StaleInput
        } else {
          SessionControlError::InputLeaseRequired
        });
      }
      let mut writer = lock(&self.writer);
      writer.write_all(data)?;
      writer.flush()?;
      Ok(())
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const OWNER: &str = "owner";
  const AGENT: &str = "agent";

  fn pending(request: InputRequest, now: Instant) -> InputLeases {
    let mut leases = InputLeases::default();
    leases.acquire(OWNER);
    leases
      .request(AGENT, "agent".into(), request, 0, true, now)
      .unwrap();
    leases
  }

  #[test]
  fn one_countdown_is_reserved_until_veto_or_transfer() {
    let now = Instant::now();
    let mut leases = pending(InputRequest::Acquire, now);
    let deadline = now + duration(INPUT_VETO_MS);
    let original = leases.pending.as_ref().unwrap().id;
    let later = deadline - duration(1);
    leases.advance(later);
    leases
      .request(AGENT, "agent".into(), InputRequest::Acquire, 0, true, later)
      .unwrap();
    assert_eq!(leases.deadline(), Some(deadline));
    assert_eq!(leases.owner(), Some(OWNER));
    assert_eq!(
      leases.request(
        "other",
        "other".into(),
        InputRequest::Acquire,
        0,
        true,
        later
      ),
      Err(InputOutcome::Busy)
    );
    assert_eq!(
      leases.respond("other", original, InputDecision::Allow, later),
      Err(InputOutcome::Unavailable)
    );
    assert_eq!(
      leases.respond(AGENT, original, InputDecision::Decline, later),
      Err(InputOutcome::Unavailable)
    );
    assert_eq!(
      leases.respond(OWNER, original, InputDecision::Cancel, later),
      Err(InputOutcome::Unavailable)
    );
    assert!(leases.accept_input(OWNER, Some(0), false, later)); // terminal reply
    assert_eq!(leases.deadline(), Some(deadline));
    assert!(!leases.accept_input(AGENT, Some(0), true, later));
    leases.advance(deadline);
    assert_eq!(leases.owner(), Some(AGENT));
    assert!(leases.loan.is_none());
    let granted = leases.revision;
    assert!(!leases.accept_input(OWNER, Some(0), true, deadline));
    assert_eq!(
      leases.respond(OWNER, original, InputDecision::Decline, deadline),
      Err(InputOutcome::Stale)
    );
    leases.release(AGENT);
    assert!(leases.owner().is_none());
    leases.acquire(AGENT);
    assert!(!leases.accept_input(AGENT, Some(granted), true, deadline));
    assert!(leases.accept_input(AGENT, Some(leases.revision), true, deadline));
  }

  #[test]
  fn an_acquire_crossing_a_detach_can_claim_the_free_pane_and_rejects_old_input() {
    let now = Instant::now();
    let mut leases = pending(InputRequest::Acquire, now);
    leases.advance(now + duration(INPUT_VETO_MS));
    let observed = leases.revision;
    assert_eq!(leases.owner(), Some(AGENT));
    leases.detach(AGENT);
    assert!(!leases.accept_input(AGENT, Some(observed), true, now));
    leases
      .request(
        OWNER,
        "owner".into(),
        InputRequest::Acquire,
        observed,
        false,
        now,
      )
      .unwrap();
    assert_eq!(leases.owner(), Some(OWNER));
    assert!(leases.pending.is_none());
    assert_ne!(leases.revision, observed);
    assert!(!leases.accept_input(OWNER, Some(observed), true, now));
  }

  #[test]
  fn actual_input_vetoes_and_decisions_cannot_target_the_next_request() {
    let now = Instant::now();
    let mut leases = pending(
      InputRequest::Borrow {
        timeout: BorrowTimeout::IdleMs(150),
      },
      now,
    );
    let first = leases.pending.as_ref().unwrap().id;
    assert!(leases.accept_input(OWNER, Some(0), true, now));
    assert_eq!(leases.outcomes.get(AGENT), Some(&InputOutcome::OwnerActive));
    assert_eq!(leases.deadline(), None);
    leases
      .request(AGENT, "agent".into(), InputRequest::Acquire, 0, true, now)
      .unwrap();
    let second = leases.pending.as_ref().unwrap().id;
    assert_ne!(first, second);
    assert_eq!(
      leases.respond(OWNER, first, InputDecision::Allow, now),
      Err(InputOutcome::Stale)
    );
    leases
      .respond(OWNER, second, InputDecision::Decline, now)
      .unwrap();
    assert_eq!(leases.outcomes.get(AGENT), Some(&InputOutcome::Declined));
    leases
      .request(AGENT, "agent".into(), InputRequest::Acquire, 0, true, now)
      .unwrap();
    let third = leases.pending.as_ref().unwrap().id;
    leases
      .respond(AGENT, third, InputDecision::Cancel, now)
      .unwrap();
    leases.advance(now + duration(INPUT_VETO_MS));
    assert_eq!(leases.owner(), Some(OWNER));
    assert_eq!(leases.outcomes.get(AGENT), Some(&InputOutcome::Cancelled));
  }

  #[test]
  fn only_user_input_extends_an_idle_loan_and_fixed_time_starts_at_grant() {
    for (timeout, lifetime) in [
      (BorrowTimeout::IdleMs(100), 170),
      (BorrowTimeout::DurationMs(100), 100),
    ] {
      let now = Instant::now();
      let mut leases = pending(InputRequest::Borrow { timeout }, now);
      let granted = now + duration(INPUT_VETO_MS);
      leases.advance(granted);
      let revision = leases.revision;
      assert_eq!(leases.owner(), Some(AGENT));
      assert_eq!(leases.deadline(), Some(granted + duration(100)));
      assert!(!leases.accept_input(OWNER, Some(revision), true, granted));
      assert!(leases.accept_input(AGENT, Some(revision), true, granted + duration(70)));
      assert!(leases.accept_input(AGENT, Some(revision), false, granted + duration(80)));
      let deadline = granted + duration(lifetime);
      assert_eq!(leases.deadline(), Some(deadline));
      leases.advance(deadline - duration(1));
      assert_eq!(leases.owner(), Some(AGENT));
      leases.advance(deadline);
      assert_eq!(leases.owner(), Some(OWNER));
      assert_eq!(leases.outcomes.get(AGENT), Some(&InputOutcome::TimedOut));
      assert!(!leases.accept_input(OWNER, Some(0), true, deadline));
      assert!(leases.accept_input(OWNER, Some(leases.revision), true, deadline));
    }
  }

  #[test]
  fn only_the_lender_can_reclaim_and_detached_lenders_never_return() {
    let now = Instant::now();
    let request = InputRequest::Borrow {
      timeout: BorrowTimeout::DurationMs(100),
    };
    let mut leases = pending(request, now);
    let first = leases.pending.as_ref().unwrap().id;
    leases
      .respond(OWNER, first, InputDecision::Allow, now)
      .unwrap();
    let revision = leases.revision;
    for who in [AGENT, "other"] {
      assert_eq!(
        leases.request(who, who.into(), InputRequest::Acquire, revision, true, now),
        Err(InputOutcome::Busy)
      );
    }
    assert_eq!(
      leases.request(OWNER, OWNER.into(), request, revision, true, now),
      Err(InputOutcome::Busy)
    );
    assert_eq!(
      leases.request(OWNER, OWNER.into(), InputRequest::Acquire, 0, true, now),
      Err(InputOutcome::Stale)
    );
    leases
      .request(
        OWNER,
        OWNER.into(),
        InputRequest::Acquire,
        revision,
        true,
        now,
      )
      .unwrap();
    assert_eq!(leases.owner(), Some(OWNER));
    assert_eq!(leases.outcomes.get(AGENT), Some(&InputOutcome::Reclaimed));
    assert!(leases.loan.is_none());
    leases
      .request(AGENT, AGENT.into(), request, leases.revision, true, now)
      .unwrap();
    leases.advance(now + duration(INPUT_VETO_MS));
    leases.release(OWNER);
    assert_eq!(leases.loan.as_ref().unwrap().lender.as_deref(), Some(OWNER));
    leases.detach(OWNER);
    assert_eq!(leases.owner(), Some(AGENT));
    leases.release(AGENT);
    assert!(leases.owner().is_none());
    leases
      .request(AGENT, AGENT.into(), request, leases.revision, false, now)
      .unwrap();
    assert!(leases.pending.is_none());
    assert_eq!(leases.owner(), Some(AGENT));
    leases.advance(now + duration(100));
    assert!(leases.owner().is_none());
  }
}
