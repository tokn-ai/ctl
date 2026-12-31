use crate::LeaseStatus;
use serde::{Deserialize, Serialize};

/// Time during which the current writer can veto a proposed transfer.
pub const INPUT_VETO_MS: u32 = 5_000;

/// A borrower chooses exactly one positive timeout. Both clocks start at grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorrowTimeout {
  IdleMs(u32),
  DurationMs(u32),
}

impl BorrowTimeout {
  #[must_use]
  pub const fn milliseconds(self) -> u32 {
    match self {
      Self::IdleMs(ms) | Self::DurationMs(ms) => ms,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputRequest {
  Acquire,
  Borrow { timeout: BorrowTimeout },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputDecision {
  Allow,
  Decline,
  Cancel,
}

/// A refusal or an ended turn, visible to the affected attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputOutcome {
  Busy,
  Unavailable,
  Stale,
  Declined,
  OwnerActive,
  Cancelled,
  Reclaimed,
  TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInput {
  pub request_id: u64,
  pub request: InputRequest,
  /// Bounded display label from the client's handshake.
  pub requester: String,
  pub by_client: bool,
  pub remaining_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorrowedInput {
  pub timeout: BorrowTimeout,
  pub lent_by_client: bool,
  /// Remaining at the time this snapshot was produced.
  pub remaining_ms: u32,
}

/// Only the daemon knows the identities of the lender and the borrower.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputControl {
  pub revision: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub pending: Option<PendingInput>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub borrowed: Option<BorrowedInput>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub outcome: Option<InputOutcome>,
}

impl LeaseStatus {
  #[must_use]
  pub fn input_revision(&self) -> u64 {
    self
      .input_control
      .as_ref()
      .map_or(0, |state| state.revision)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ClientMessage;
  use serde_json::{from_value, json, to_value};

  #[test]
  fn explicit_input_requests_select_exactly_one_timeout_policy() {
    for (wire, request) in [
      (json!({"mode":"acquire"}), InputRequest::Acquire),
      (
        json!({"mode":"borrow","timeout":{"duration_ms":2500}}),
        InputRequest::Borrow {
          timeout: BorrowTimeout::DurationMs(2500),
        },
      ),
      (
        json!({"mode":"borrow","timeout":{"idle_ms":1000}}),
        InputRequest::Borrow {
          timeout: BorrowTimeout::IdleMs(1000),
        },
      ),
    ] {
      let frame = json!({"type":"request_input","request":wire,"expected_revision":3});
      let command = ClientMessage::RequestInput {
        request,
        expected_revision: 3,
      };
      assert_eq!(to_value(&command).unwrap(), frame);
      assert_eq!(from_value::<ClientMessage>(frame).unwrap(), command);
    }
    for invalid in [
      json!({"mode":"borrow"}),
      json!({"mode":"borrow","timeout":{"idle_ms":10,"duration_ms":20}}),
      json!({"mode":"borrow","timeout":{"duration_ms":-1}}),
      json!({"mode":"borrow","timeout":{"idle_ms":4_294_967_296_u64}}),
    ] {
      assert!(from_value::<InputRequest>(invalid).is_err());
    }
  }

  #[test]
  fn plain_lease_status_and_revision_zero_remain_compatible() {
    let wire = json!({"held":true,"owned_by_client":false});
    let lease: LeaseStatus = from_value(wire.clone()).unwrap();
    assert_eq!(lease.input_revision(), 0);
    assert_eq!(to_value(lease).unwrap(), wire);
    let command = ClientMessage::InputForLease {
      data: vec![65],
      revision: 4,
      terminal_reply: false,
    };
    let bytes = json!({"type":"input_for_lease","revision":4,"data":[65]});
    assert_eq!(to_value(&command).unwrap(), bytes);
    assert_eq!(from_value::<ClientMessage>(bytes).unwrap(), command);
    let decision = ClientMessage::RespondInput {
      request_id: 7,
      decision: InputDecision::Decline,
    };
    assert_eq!(
      to_value(decision).unwrap(),
      json!({"type":"respond_input","request_id":7,"decision":"decline"})
    );
  }
}
