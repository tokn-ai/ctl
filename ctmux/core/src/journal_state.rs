use super::{OutputChunk, OutputJournal};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use thiserror::Error;

const OUTPUT_JOURNAL_STATE_VERSION: u32 = 1;

/// Opaque checkpoint of a raw-output journal and its byte cursor.
///
/// Its version is independent of the ctmux wire protocol. Bound the encoded
/// input before deserializing, then validate it with [`OutputJournal::from_state`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputJournalState {
  version: u32,
  capacity_bytes: usize,
  next_sequence: u64,
  chunks: VecDeque<RetainedChunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedChunk {
  sequence_start: u64,
  data: Vec<u8>,
}

impl OutputJournalState {
  /// Version of this checkpoint representation.
  #[must_use]
  pub fn version(&self) -> u32 {
    self.version
  }
}

/// A checkpoint cannot be restored within the journal's invariants and limits.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OutputJournalStateError {
  #[error("unsupported output journal state version {version}")]
  UnsupportedVersion { version: u32 },
  #[error("output journal capacity {capacity_bytes} exceeds the import limit {max_capacity_bytes}")]
  LimitExceeded {
    capacity_bytes: usize,
    max_capacity_bytes: usize,
  },
  #[error("invalid output journal state: {0}")]
  InvalidState(&'static str),
}

impl OutputJournal {
  /// Copies the retained chunks and the source byte cursor for restoration.
  #[must_use]
  pub fn export_state(&self) -> OutputJournalState {
    OutputJournalState {
      version: OUTPUT_JOURNAL_STATE_VERSION,
      capacity_bytes: self.capacity_bytes,
      next_sequence: self.next_sequence,
      chunks: self
        .chunks
        .iter()
        .map(|chunk| RetainedChunk {
          sequence_start: chunk.sequence_start,
          data: chunk.data.clone(),
        })
        .collect(),
    }
  }

  /// Restores the retained suffix and its original capacity and byte cursor.
  ///
  /// # Errors
  /// Returns an error for an unsupported version, excessive capacity, an
  /// exhausted byte cursor, or chunks outside the full contiguous suffix.
  pub fn from_state(
    state: OutputJournalState,
    max_capacity_bytes: usize,
  ) -> Result<Self, OutputJournalStateError> {
    if state.version != OUTPUT_JOURNAL_STATE_VERSION {
      return Err(OutputJournalStateError::UnsupportedVersion {
        version: state.version,
      });
    }
    if state.capacity_bytes == 0 {
      return Err(OutputJournalStateError::InvalidState("zero capacity"));
    }
    if state.capacity_bytes > max_capacity_bytes {
      return Err(OutputJournalStateError::LimitExceeded {
        capacity_bytes: state.capacity_bytes,
        max_capacity_bytes,
      });
    }
    if state.next_sequence == u64::MAX {
      return Err(OutputJournalStateError::InvalidState(
        "exhausted output sequence",
      ));
    }

    // A journal keeps every byte until its capacity is reached, then evicts
    // precisely the oldest excess. Each retained chunk accounts for at least
    // one of those bytes.
    let retained_bytes = state
      .capacity_bytes
      .min(usize::try_from(state.next_sequence).unwrap_or(usize::MAX));
    if state.chunks.len() > retained_bytes {
      return Err(OutputJournalStateError::InvalidState(
        "too many retained chunks",
      ));
    }
    let mut sequence = state.next_sequence - retained_bytes as u64;
    for chunk in &state.chunks {
      if chunk.data.is_empty() || chunk.sequence_start != sequence {
        return Err(OutputJournalStateError::InvalidState(
          "noncontiguous retained chunks",
        ));
      }
      sequence = sequence
        .checked_add(chunk.data.len() as u64)
        .filter(|&end| end <= state.next_sequence)
        .ok_or(OutputJournalStateError::InvalidState(
          "retained data exceed the next sequence",
        ))?;
    }
    if sequence != state.next_sequence {
      return Err(OutputJournalStateError::InvalidState(
        "incomplete retained suffix",
      ));
    }

    Ok(Self {
      capacity_bytes: state.capacity_bytes,
      retained_bytes,
      next_sequence: state.next_sequence,
      chunks: state
        .chunks
        .into_iter()
        .map(|chunk| OutputChunk {
          sequence_start: chunk.sequence_start,
          data: chunk.data,
        })
        .collect(),
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn journal_state_preserves_replay_and_future_eviction() {
    let mut original = OutputJournal::new(5);
    original.append(b"abc");
    original.append(&[0, 255, b'z']);
    assert_eq!(original.earliest_sequence(), 1);

    let state = original.export_state();
    assert_eq!(state.version(), 1);
    let encoded = serde_json::to_vec(&state).unwrap();
    let mut restored =
      OutputJournal::from_state(serde_json::from_slice(&encoded).unwrap(), 8).unwrap();
    assert_eq!(restored.export_state(), state);
    assert_eq!(
      restored.snapshot_from(Some(0)),
      original.snapshot_from(Some(0))
    );
    assert_eq!(restored.read_frame(2, 3), original.read_frame(2, 3));

    for data in [
      b"".as_slice(),
      b"\x1b[3J",
      b"more than the journal can hold",
    ] {
      assert_eq!(restored.append(data), original.append(data));
      assert_eq!(restored.export_state(), original.export_state());
    }
  }

  #[test]
  fn journal_state_preserves_an_empty_journal_and_its_effective_capacity() {
    let original = OutputJournal::new(0);
    let mut restored = OutputJournal::from_state(original.export_state(), 1).unwrap();
    assert_eq!(restored.next_sequence(), 0);
    restored.append(b"ab");
    assert_eq!(restored.read_frame(1, 1).unwrap().data, b"b");
    assert_eq!(restored.earliest_sequence(), 1);
  }

  #[test]
  fn journal_state_rejects_unsupported_versions_and_capacity_violations() {
    let mut state = OutputJournal::new(5).export_state();
    assert_eq!(
      OutputJournal::from_state(state.clone(), 4).unwrap_err(),
      OutputJournalStateError::LimitExceeded {
        capacity_bytes: 5,
        max_capacity_bytes: 4,
      },
    );
    state.version = 2;
    assert_eq!(
      OutputJournal::from_state(state.clone(), 5).unwrap_err(),
      OutputJournalStateError::UnsupportedVersion { version: 2 },
    );
    state.version = 1;
    state.capacity_bytes = 0;
    assert!(matches!(
      OutputJournal::from_state(state, 5),
      Err(OutputJournalStateError::InvalidState(_))
    ));
  }

  #[test]
  fn journal_state_rejects_an_exhausted_cursor() {
    let almost_exhausted = OutputJournalState {
      version: OUTPUT_JOURNAL_STATE_VERSION,
      capacity_bytes: 1,
      next_sequence: u64::MAX - 1,
      chunks: VecDeque::from([RetainedChunk {
        sequence_start: u64::MAX - 2,
        data: vec![b'x'],
      }]),
    };
    let mut restored = OutputJournal::from_state(almost_exhausted, 1).unwrap();
    assert_eq!(restored.append(b"y").unwrap().sequence_end(), u64::MAX);
    assert_eq!(
      OutputJournal::from_state(restored.export_state(), 1).unwrap_err(),
      OutputJournalStateError::InvalidState("exhausted output sequence"),
    );
  }

  #[test]
  fn journal_state_rejects_empty_gapped_truncated_and_overflowing_chunks() {
    let mut original = OutputJournal::new(4);
    original.append(b"ab");
    original.append(b"cd");
    let state = original.export_state();

    let mut empty = state.clone();
    empty.chunks[0].data.clear();
    let mut gapped = state.clone();
    gapped.chunks[1].sequence_start += 1;
    let mut truncated = state;
    truncated.chunks.pop_back();
    let overflow = OutputJournalState {
      version: 1,
      capacity_bytes: 1,
      next_sequence: u64::MAX - 1,
      chunks: VecDeque::from([RetainedChunk {
        sequence_start: u64::MAX - 2,
        data: vec![0, 1, 2],
      }]),
    };

    for invalid in [empty, gapped, truncated, overflow] {
      assert!(matches!(
        OutputJournal::from_state(invalid, 4),
        Err(OutputJournalStateError::InvalidState(_))
      ));
    }
  }
}
