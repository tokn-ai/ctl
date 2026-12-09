use super::{OutputChunk, OutputJournal};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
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

  /// Write the raw chunk data as a big-endian `u32` length and bytes per chunk.
  /// The checkpoint retains the ordered chunk positions and can be serialized
  /// without embedding the raw data. The outer format supplies the framing.
  ///
  /// # Errors
  /// Returns an error for an invalid checkpoint, an oversized chunk, or a
  /// write failure. The checkpoint is modified only after all writes succeed.
  pub fn write_compact_data(&mut self, mut output: impl Write) -> io::Result<()> {
    let retained_bytes = self.retained_bytes(usize::MAX).map_err(invalid_data)?;
    self.validate_chunks(retained_bytes).map_err(invalid_data)?;
    for chunk in &self.chunks {
      let len = u32::try_from(chunk.data.len())
        .map_err(|_| invalid_data("output journal chunk exceeds its format limit"))?;
      output.write_all(&len.to_be_bytes())?;
      output.write_all(&chunk.data)?;
    }
    self.clear_chunk_data();
    Ok(())
  }

  /// Restore raw chunk data into a checkpoint with empty chunk data fields.
  /// Reads exactly one length and payload per retained chunk.
  ///
  /// # Errors
  /// Returns an error for an invalid checkpoint, mismatched lengths, or a read
  /// failure. The checkpoint keeps its original metadata on failure.
  pub fn read_compact_data(
    &mut self,
    input: &mut &[u8],
    max_capacity_bytes: usize,
  ) -> io::Result<()> {
    let retained_bytes = self
      .retained_bytes(max_capacity_bytes)
      .map_err(invalid_data)?;
    if self.chunks.iter().any(|chunk| !chunk.data.is_empty()) {
      return Err(invalid_data("compact journal metadata contains chunk data"));
    }
    let result = self.read_chunks(input, retained_bytes);
    if result.is_err() {
      self.clear_chunk_data();
    }
    result
  }

  fn read_chunks(&mut self, input: &mut &[u8], retained_bytes: usize) -> io::Result<()> {
    let mut sequence = self.next_sequence - retained_bytes as u64;
    for index in 0..self.chunks.len() {
      let end = self
        .chunks
        .get(index + 1)
        .map_or(self.next_sequence, |chunk| chunk.sequence_start);
      let chunk = &mut self.chunks[index];
      if chunk.sequence_start != sequence || end <= sequence || end > self.next_sequence {
        return Err(invalid_data("invalid compact journal chunk positions"));
      }
      let mut len = [0; 4];
      input.read_exact(&mut len)?;
      let len = u32::from_be_bytes(len);
      if u64::from(len) != end - sequence {
        return Err(invalid_data(
          "compact journal chunk length does not match its positions",
        ));
      }
      let len = usize::try_from(len).map_err(invalid_data)?;
      let (data, remaining) = input.split_at_checked(len).ok_or_else(|| {
        io::Error::new(
          io::ErrorKind::UnexpectedEof,
          "incomplete compact journal chunk",
        )
      })?;
      chunk.data = data.to_vec();
      *input = remaining;
      sequence = end;
    }
    if sequence != self.next_sequence {
      return Err(invalid_data("incomplete compact journal suffix"));
    }
    Ok(())
  }

  fn clear_chunk_data(&mut self) {
    for chunk in &mut self.chunks {
      chunk.data = Vec::new();
    }
  }

  fn retained_bytes(&self, max_capacity_bytes: usize) -> Result<usize, OutputJournalStateError> {
    if self.version != OUTPUT_JOURNAL_STATE_VERSION {
      return Err(OutputJournalStateError::UnsupportedVersion {
        version: self.version,
      });
    }
    if self.capacity_bytes == 0 {
      return Err(OutputJournalStateError::InvalidState("zero capacity"));
    }
    if self.capacity_bytes > max_capacity_bytes {
      return Err(OutputJournalStateError::LimitExceeded {
        capacity_bytes: self.capacity_bytes,
        max_capacity_bytes,
      });
    }
    if self.next_sequence == u64::MAX {
      return Err(OutputJournalStateError::InvalidState(
        "exhausted output sequence",
      ));
    }

    // A journal keeps every byte until its capacity is reached, then evicts
    // precisely the oldest excess. Each retained chunk accounts for at least
    // one of those bytes.
    let retained_bytes = self
      .capacity_bytes
      .min(usize::try_from(self.next_sequence).unwrap_or(usize::MAX));
    if self.chunks.len() > retained_bytes {
      return Err(OutputJournalStateError::InvalidState(
        "too many retained chunks",
      ));
    }
    Ok(retained_bytes)
  }

  fn validate_chunks(&self, retained_bytes: usize) -> Result<(), OutputJournalStateError> {
    let mut sequence = self.next_sequence - retained_bytes as u64;
    for chunk in &self.chunks {
      if chunk.data.is_empty() || chunk.sequence_start != sequence {
        return Err(OutputJournalStateError::InvalidState(
          "noncontiguous retained chunks",
        ));
      }
      sequence = sequence
        .checked_add(chunk.data.len() as u64)
        .filter(|&end| end <= self.next_sequence)
        .ok_or(OutputJournalStateError::InvalidState(
          "retained data exceed the next sequence",
        ))?;
    }
    if sequence != self.next_sequence {
      return Err(OutputJournalStateError::InvalidState(
        "incomplete retained suffix",
      ));
    }
    Ok(())
  }
}

fn invalid_data(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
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
    let retained_bytes = state.retained_bytes(max_capacity_bytes)?;
    state.validate_chunks(retained_bytes)?;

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
  fn compact_data_round_trips_arbitrary_bytes_and_leaves_trailing_input() {
    let mut journal = OutputJournal::new(5);
    journal.append(b"abc");
    journal.append(&[0, 255, b'z']);
    let original = journal.export_state();
    let mut metadata = original.clone();
    let mut encoded = Vec::new();
    metadata.write_compact_data(&mut encoded).unwrap();
    assert_eq!(encoded, b"\0\0\0\x02bc\0\0\0\x03\0\xffz");
    assert!(metadata.chunks.iter().all(|chunk| chunk.data.is_empty()));
    encoded.extend_from_slice(b"following section");

    let separate_metadata = serde_json::to_vec(&metadata).unwrap();
    let mut restored: OutputJournalState = serde_json::from_slice(&separate_metadata).unwrap();
    let mut data = encoded.as_slice();
    restored.read_compact_data(&mut data, 5).unwrap();
    assert_eq!(data, b"following section");
    assert_eq!(restored, original);
    assert_eq!(
      OutputJournal::from_state(restored, 5)
        .unwrap()
        .export_state(),
      original
    );
  }

  #[test]
  fn compact_write_failure_preserves_original_data() {
    let mut journal = OutputJournal::new(4);
    journal.append(b"ab");
    journal.append(b"cd");
    let original = journal.export_state();
    let mut state = original.clone();
    let mut limited = [0; 6];
    let error = state
      .write_compact_data(limited.as_mut_slice())
      .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    assert_eq!(state, original);
  }

  #[test]
  fn compact_read_rejects_inconsistent_frames_and_preserves_metadata() {
    let mut journal = OutputJournal::new(4);
    journal.append(b"ab");
    journal.append(b"cd");
    let mut metadata = journal.export_state();
    metadata.write_compact_data(io::sink()).unwrap();

    let mut state = metadata.clone();
    let mut oversized = b"\0\0\0\x02ab\xff\xff\xff\xffremaining".as_slice();
    assert_eq!(
      state
        .read_compact_data(&mut oversized, 4)
        .unwrap_err()
        .kind(),
      io::ErrorKind::InvalidData
    );
    assert_eq!(oversized, b"remaining");
    assert_eq!(state, metadata);
    assert_eq!(
      state
        .read_compact_data(&mut b"\0\0\0\x02ab\0\0\0\x02c".as_slice(), 4)
        .unwrap_err()
        .kind(),
      io::ErrorKind::UnexpectedEof
    );
    assert_eq!(state, metadata);

    let mut input = b"untouched".as_slice();
    assert!(state.read_compact_data(&mut input, 3).is_err());
    assert_eq!(input, b"untouched");
    assert_eq!(state, metadata);

    state.chunks[1].sequence_start = state.chunks[0].sequence_start;
    assert!(state.read_compact_data(&mut input, 4).is_err());
    assert_eq!(input, b"untouched");
  }

  #[test]
  fn compact_read_requires_actual_bytes_before_copying_a_declared_chunk() {
    const LARGE_CHUNK: u32 = 128 * 1024 * 1024;
    let capacity_bytes = usize::try_from(LARGE_CHUNK).unwrap();
    let mut state = OutputJournalState {
      version: OUTPUT_JOURNAL_STATE_VERSION,
      capacity_bytes,
      next_sequence: u64::from(LARGE_CHUNK),
      chunks: VecDeque::from([RetainedChunk {
        sequence_start: 0,
        data: Vec::new(),
      }]),
    };
    let header = LARGE_CHUNK.to_be_bytes();
    let frame = [header.as_slice(), b"x"].concat();
    let mut input = frame.as_slice();
    let error = state
      .read_compact_data(&mut input, capacity_bytes)
      .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    assert_eq!(input, b"x");
    assert_eq!(state.chunks[0].data.as_slice(), b"");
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
