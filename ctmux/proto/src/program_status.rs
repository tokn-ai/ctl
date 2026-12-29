//! Per-terminal program reports. All fields are untrusted display metadata.
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramState {
  Idle,
  Working,
  Blocked,
  Done,
  Error,
}

impl ProgramState {
  #[must_use]
  pub const fn is_active(self) -> bool {
    matches!(self, Self::Working | Self::Blocked)
  }

  #[must_use]
  pub const fn is_completion(self) -> bool {
    matches!(self, Self::Done | Self::Error)
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockReason {
  Permission,
  Question,
  Auth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatusRecord {
  /// None identifies the root. Other records have slash-separated paths.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub app: Option<String>,
  pub state: ProgramState,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub kind: Option<BlockReason>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub progress: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub message: Option<String>,
}

impl ProgramStatusRecord {
  pub const MAX_SEGMENT_BYTES: usize = 32;
  pub const MAX_TITLE_BYTES: usize = 192;
  pub const MAX_MESSAGE_BYTES: usize = 2048;

  #[must_use]
  pub fn valid_segment(value: &str) -> bool {
    (1..=Self::MAX_SEGMENT_BYTES).contains(&value.len())
      && value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
  }

  #[must_use]
  pub fn valid_id(id: &str) -> bool {
    id.len() <= 128
      && id
        .split('/')
        .enumerate()
        .all(|(i, part)| i < 8 && Self::valid_segment(part))
  }

  #[must_use]
  pub fn is_valid(&self) -> bool {
    let valid_text = |value: &str, max| value.len() <= max && !value.chars().any(char::is_control);
    self.id.as_deref().is_none_or(Self::valid_id)
      && self.app.as_deref().is_none_or(Self::valid_segment)
      && (self.kind.is_none() || self.state == ProgramState::Blocked)
      && self
        .progress
        .is_none_or(|n| n <= 100 && self.state.is_active())
      && self
        .title
        .as_deref()
        .is_none_or(|s| valid_text(s, Self::MAX_TITLE_BYTES))
      && self
        .message
        .as_deref()
        .is_none_or(|s| valid_text(s, Self::MAX_MESSAGE_BYTES))
  }

  /// Compact text for a terminal status line. Avoid printing free-form OSC text.
  #[must_use]
  pub fn label(&self) -> String {
    let label = match self.state {
      ProgramState::Idle => "idle",
      ProgramState::Working => "working",
      ProgramState::Blocked => match self.kind {
        Some(BlockReason::Permission) => "needs approval",
        Some(BlockReason::Question) => "question",
        Some(BlockReason::Auth) => "needs auth",
        None => "blocked",
      },
      ProgramState::Done => "done",
      ProgramState::Error => "error",
    };
    self
      .progress
      .map_or_else(|| label.into(), |n| format!("{label} {n}%"))
  }
}

/// The current set, ordered by last update, oldest first. A completion may
/// already have been replaced by idle when a coalesced snapshot is received.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatus {
  #[serde(deserialize_with = "deserialize_records")]
  pub records: Vec<ProgramStatusRecord>,
  /// Wrapping change token. Compare only within one live attachment.
  pub completion_count: u32,
}

fn deserialize_records<'de, D: Deserializer<'de>>(
  de: D,
) -> Result<Vec<ProgramStatusRecord>, D::Error> {
  let records = Vec::<ProgramStatusRecord>::deserialize(de)?;
  let mut ids = HashSet::new();
  if records.len() > ProgramStatus::MAX_RECORDS
    || records.iter().any(|r| !r.is_valid() || !ids.insert(&r.id))
  {
    return Err(D::Error::custom("invalid terminal program status records"));
  }
  Ok(records)
}

impl ProgramStatus {
  pub const MAX_RECORDS: usize = 64;

  /// Prefer actionable records, then ongoing work, results and idle records.
  /// For equal priorities the most recently updated record wins.
  #[must_use]
  pub fn primary(&self) -> Option<&ProgramStatusRecord> {
    self.records.iter().max_by_key(|record| match record.state {
      ProgramState::Blocked => 3,
      ProgramState::Working => 2,
      ProgramState::Error | ProgramState::Done => 1,
      ProgramState::Idle => 0,
    })
  }

  /// Resolve app names at display time so a parent update also affects children.
  #[must_use]
  pub fn app_for<'a>(&'a self, record: &'a ProgramStatusRecord) -> Option<&'a str> {
    if let Some(app) = &record.app {
      return Some(app);
    }
    let mut id = record.id.as_deref()?;
    loop {
      let parent = id.rsplit_once('/').map(|(path, _)| path);
      if let Some(app) = self
        .records
        .iter()
        .find(|r| r.id.as_deref() == parent)
        .and_then(|r| r.app.as_deref())
      {
        return Some(app);
      }
      id = parent?;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn validates_peer_reports_and_resolves_ancestors() {
    let status: ProgramStatus = serde_json::from_value(json!({
      "completion_count": 1,
      "records": [
        {"app": "codex", "state": "working"},
        {"id": "build", "app": "cargo", "state": "working"},
        {"id": "build/deps/fetch", "state": "blocked", "kind": "auth", "progress": 0},
        {"id": "other/task", "state": "done"}
      ]
    }))
    .unwrap();
    let primary = status.primary().unwrap();
    assert_eq!(status.app_for(primary), Some("cargo"));
    assert_eq!(primary.label(), "needs auth 0%");
    assert_eq!(status.app_for(&status.records[3]), Some("codex"));
    for bad in [
      json!({"state": "working", "id": "/child"}),
      json!({"state": "blocked", "id": "a/b/c/d/e/f/g/h/i"}),
      json!({"state": "working", "message": "\u{1b}"}),
      json!({"state": "working", "title": "z".repeat(193)}),
      json!({"state": "working", "app": "bad app"}),
      json!({"state": "working", "kind": "permission"}),
      json!({"state": "working", "progress": 101}),
      json!({"state": "done", "progress": 0}),
      json!({"state": "clear"}),
    ] {
      assert!(
        serde_json::from_value::<ProgramStatus>(json!({
          "records": [bad], "completion_count": 0
        }))
        .is_err()
      );
    }
    assert!(
      serde_json::from_value::<ProgramStatus>(json!({
        "records": [{"state": "working"}, {"state": "idle"}], "completion_count": 0
      }))
      .is_err()
    );
  }
}
