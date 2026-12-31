//! Assemble one immutable transfer of a replaceable remote history window.
//! The transfer position never advances the live renderer or its resume cursor.
use crate::{AttachmentEvent, ClientError};
use ctl_core::protocol::ProtocolVersion;
use ctmux_proto::{
  ClientMessage, HistoryCompression, HistoryDeltaManifest, MAX_ENCODED_HISTORY_BYTES,
  MAX_HISTORY_DELTA_COPIES, TerminalCheckpoint, TerminalHistoryManifest, TerminalHistoryRow,
  TerminalHistorySnapshot, history_page_bytes, normalize_history_rows,
  supports_incremental_history,
};
use sha2::{Digest, Sha256};
use std::{ops::Range, sync::Arc};

pub(crate) struct HistoryBaseline {
  pub(crate) content_hash: String,
  pub(crate) bytes: Arc<Vec<u8>>,
  decoded: Option<RetainedHistory>,
}

// Keep the exact bytes for deltas. Only a repeated snapshot merits a second,
// decoded representation, and only for the lifetime of that one baseline.
const MAX_RETAINED_DECODED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
struct RetainedHistory {
  total_lines: u64,
  rows: Arc<[TerminalHistoryRow]>,
}

impl RetainedHistory {
  fn bounded(rows: &Arc<[TerminalHistoryRow]>, total_lines: u64) -> Option<Self> {
    (crate::history::decoded_rows_bytes(rows) <= MAX_RETAINED_DECODED_BYTES).then(|| Self {
      rows: Arc::clone(rows),
      total_lines,
    })
  }
}

struct HistoryDelta {
  baseline: Arc<Vec<u8>>,
  baseline_hash: String,
  literal_bytes: u64,
  total_bytes: usize,
  copies: Vec<HistoryCopy>,
}

struct HistoryCopy {
  baseline: Range<usize>,
  target: Range<usize>,
}

impl HistoryDelta {
  fn new(
    manifest: &HistoryDeltaManifest,
    baseline: &HistoryBaseline,
    total_bytes: u64,
  ) -> Option<Self> {
    if manifest.baseline_hash != baseline.content_hash
      || manifest.literal_bytes >= total_bytes
      || manifest.copies.is_empty()
      || manifest.copies.len() > MAX_HISTORY_DELTA_COPIES
    {
      return None;
    }
    let total_bytes = usize::try_from(total_bytes).ok()?;
    let mut covered_bytes = 0;
    let mut target_end = 0;
    let mut copies = Vec::with_capacity(manifest.copies.len());
    for copy in &manifest.copies {
      let bytes = usize::try_from(copy.bytes).ok()?;
      let baseline = checked_range(copy.baseline_offset, bytes, baseline.bytes.len())?;
      let target = checked_range(copy.target_offset, bytes, total_bytes)?;
      if bytes == 0 || target.start < target_end {
        return None;
      }
      target_end = target.end;
      covered_bytes += bytes;
      copies.push(HistoryCopy { baseline, target });
    }
    if (total_bytes - covered_bytes) as u64 != manifest.literal_bytes {
      return None;
    }
    Some(Self {
      baseline: Arc::clone(&baseline.bytes),
      baseline_hash: baseline.content_hash.clone(),
      literal_bytes: manifest.literal_bytes,
      total_bytes,
      copies,
    })
  }

  fn restore(&self, literals: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(self.total_bytes);
    let mut literal_offset = 0;
    for copy in &self.copies {
      let gap = copy.target.start - result.len();
      let next_offset = literal_offset + gap;
      result.extend_from_slice(&literals[literal_offset..next_offset]);
      result.extend_from_slice(&self.baseline[copy.baseline.clone()]);
      literal_offset = next_offset;
    }
    result.extend_from_slice(&literals[literal_offset..]);
    result
  }
}

fn checked_range(start: u64, len: usize, bound: usize) -> Option<Range<usize>> {
  let start = usize::try_from(start).ok()?;
  let end = start.checked_add(len)?;
  (end <= bound).then_some(start..end)
}

pub(crate) struct HistoryTransfer {
  manifest: TerminalHistoryManifest,
  protocol_version: ProtocolVersion,
  delta: Option<HistoryDelta>,
  bytes: Vec<u8>,
}

pub(crate) struct DecodedHistory {
  bytes: Arc<Vec<u8>>,
  rows: Arc<[TerminalHistoryRow]>,
  retained: Option<RetainedHistory>,
}

fn invalid(message: &str) -> ClientError {
  ClientError::InvalidHistorySnapshot(message.into())
}

impl HistoryTransfer {
  pub(crate) fn new(
    manifest: TerminalHistoryManifest,
    checkpoint: &TerminalCheckpoint,
    history: &TerminalHistorySnapshot,
    protocol_version: ProtocolVersion,
  ) -> Result<Self, ClientError> {
    if manifest.snapshot_id.is_empty()
      || manifest.sequence != checkpoint.sequence
      || manifest.generation != history.generation
      || manifest.revision != history.revision
      || manifest.total_bytes > MAX_ENCODED_HISTORY_BYTES as u64
      || manifest.total_rows > manifest.scrollback_limit
      || manifest.deferred_rows
        > manifest
          .scrollback_limit
          .saturating_sub(manifest.total_rows)
      || (manifest.deferred_rows > 0
        && (!ctmux_proto::supports_history_window(protocol_version) || manifest.total_rows == 0))
      || manifest.scrollback_limit > ctmux_proto::MAX_HISTORY_ROWS
      || manifest.first_line.checked_add(history.lines.len() as u64) != Some(manifest.total_lines)
      || manifest.content_hash.len() != 64
      || !manifest
        .content_hash
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit())
    {
      return Err(invalid("history manifest does not match its checkpoint"));
    }
    Ok(Self {
      manifest,
      protocol_version,
      delta: None,
      bytes: Vec::new(),
    })
  }

  pub(crate) fn snapshot_id(&self) -> &str {
    &self.manifest.snapshot_id
  }

  pub(crate) fn sequence(&self) -> u64 {
    self.manifest.sequence
  }

  pub(crate) fn request(&self, compression: HistoryCompression) -> ClientMessage {
    let snapshot_id = self.manifest.snapshot_id.clone();
    let offset = self.bytes.len() as u64;
    let max_bytes = history_page_bytes(self.protocol_version) as u64;
    if compression == HistoryCompression::Zstd
      && ctmux_proto::supports_compact_history(self.protocol_version)
    {
      return ClientMessage::HistoryZstdRequest {
        snapshot_id,
        baseline_hash: self.delta.as_ref().map(|delta| delta.baseline_hash.clone()),
        offset,
        max_bytes,
      };
    }
    match &self.delta {
      Some(delta) => ClientMessage::HistoryDeltaRequest {
        snapshot_id,
        baseline_hash: delta.baseline_hash.clone(),
        offset,
        max_bytes,
      },
      None => ClientMessage::HistoryRequest {
        snapshot_id,
        offset,
        max_bytes,
      },
    }
  }

  pub(crate) fn prefer_delta(&mut self, baseline: &HistoryBaseline) -> bool {
    if supports_incremental_history(self.protocol_version)
      && let Some(manifest) = &self.manifest.delta
    {
      self.delta = HistoryDelta::new(manifest, baseline, self.manifest.total_bytes);
    }
    self.delta.is_some()
  }

  pub(crate) fn retry_full(&mut self) -> bool {
    if self.delta.take().is_none() {
      return false;
    }
    self.bytes.clear();
    true
  }

  fn transfer_bytes(&self) -> u64 {
    self
      .delta
      .as_ref()
      .map_or(self.manifest.total_bytes, |delta| delta.literal_bytes)
  }

  pub(crate) fn is_complete(&self) -> bool {
    self.bytes.len() as u64 == self.transfer_bytes()
  }

  pub(crate) fn accept_page(
    &mut self,
    offset: u64,
    data: &[u8],
    next_offset: Option<u64>,
  ) -> Result<(), ClientError> {
    let total_bytes = self.transfer_bytes();
    let end = offset.checked_add(data.len() as u64);
    if offset != self.bytes.len() as u64
      || data.len() > history_page_bytes(self.protocol_version)
      || end.is_none_or(|end| end > total_bytes)
      || (data.is_empty() && !self.is_complete())
      || next_offset != end.filter(|end| *end < total_bytes)
    {
      return Err(invalid(
        "history page is outside its requested snapshot range",
      ));
    }
    self.bytes.extend_from_slice(data);
    Ok(())
  }

  pub(crate) fn content_key(&self) -> (&str, u64) {
    (&self.manifest.content_hash, self.manifest.total_bytes)
  }

  pub(crate) fn use_cached_body(&mut self, bytes: Vec<u8>) {
    self.delta = None;
    self.bytes = bytes;
  }

  pub(crate) fn matches_baseline(&self, baseline: &HistoryBaseline) -> bool {
    supports_incremental_history(self.protocol_version)
      && self.manifest.content_hash == baseline.content_hash
      && self.manifest.total_bytes == baseline.bytes.len() as u64
  }

  pub(crate) fn decode_baseline(
    &self,
    baseline: &HistoryBaseline,
  ) -> Result<DecodedHistory, ClientError> {
    debug_assert!(self.matches_baseline(baseline));
    if let Some(decoded) = &baseline.decoded {
      // The hash covers the rows, not the counts in the new manifest.
      if decoded.rows.len() as u64 != self.manifest.total_rows
        || decoded.total_lines != self.manifest.total_lines
      {
        return Err(invalid("history snapshot counts do not match the baseline"));
      }
      return Ok(DecodedHistory {
        bytes: Arc::clone(&baseline.bytes),
        rows: Arc::clone(&decoded.rows),
        retained: Some(decoded.clone()),
      });
    }
    let rows = self.decode_rows(&baseline.bytes)?;
    Ok(DecodedHistory {
      bytes: Arc::clone(&baseline.bytes),
      retained: RetainedHistory::bounded(&rows, self.manifest.total_lines),
      rows,
    })
  }

  pub(crate) fn decode(&mut self) -> Result<DecodedHistory, ClientError> {
    if !self.is_complete() {
      return Err(invalid("history snapshot is incomplete"));
    }
    let reconstructed = self.delta.as_ref().map(|delta| delta.restore(&self.bytes));
    let encoded = reconstructed.as_deref().unwrap_or(&self.bytes);
    if hex::encode(Sha256::digest(encoded)) != self.manifest.content_hash {
      return Err(invalid("history snapshot checksum does not match"));
    }
    let rows = self.decode_rows(encoded)?;
    Ok(DecodedHistory {
      bytes: Arc::new(reconstructed.unwrap_or_else(|| std::mem::take(&mut self.bytes))),
      rows,
      retained: None,
    })
  }

  fn decode_rows(&self, encoded: &[u8]) -> Result<Arc<[TerminalHistoryRow]>, ClientError> {
    let mut rows = Vec::new();
    for record in encoded.split_inclusive(|byte| *byte == b'\n') {
      if rows.len() as u64 >= self.manifest.total_rows {
        return Err(invalid("history snapshot exceeds its declared row count"));
      }
      if record.last() != Some(&b'\n') {
        return Err(invalid("history snapshot contains an incomplete record"));
      }
      let row: TerminalHistoryRow = serde_json::from_slice(&record[..record.len() - 1])
        .map_err(|error| ClientError::InvalidHistorySnapshot(error.to_string()))?;
      ctmux_proto::validate_history_row(&row)
        .map_err(|error| ClientError::InvalidHistorySnapshot(error.to_string()))?;
      rows.push(row);
    }
    if rows.len() as u64 != self.manifest.total_rows {
      return Err(invalid("history snapshot row count does not match"));
    }
    // JSONL is always at least as long as its normalized text. In the
    // common case the byte cap cannot drop any completed logical lines.
    let count = if encoded.len() <= ctmux_proto::MAX_NORMALIZED_HISTORY_BYTES {
      rows.iter().filter(|row| !row.wrapped).count()
    } else {
      normalize_history_rows(&rows).len()
    };
    if count as u64 != self.manifest.total_lines {
      return Err(invalid("history snapshot line count does not match"));
    }
    Ok(rows.into())
  }

  pub(crate) fn into_ready(self, decoded: DecodedHistory) -> (AttachmentEvent, HistoryBaseline) {
    (
      AttachmentEvent::HistoryReady {
        snapshot_id: self.manifest.snapshot_id,
        rows: decoded.rows,
      },
      HistoryBaseline {
        content_hash: self.manifest.content_hash,
        bytes: decoded.bytes,
        decoded: decoded.retained,
      },
    )
  }

  #[cfg(test)]
  fn finish(mut self) -> Result<(AttachmentEvent, HistoryBaseline), ClientError> {
    let decoded = self.decode()?;
    Ok(self.into_ready(decoded))
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use super::*;
  use ctmux_proto::PROTOCOL_VERSION;

  pub(crate) fn fixture(
    sequence: u64,
    snapshot_id: &str,
    rows: &[TerminalHistoryRow],
  ) -> (
    TerminalHistoryManifest,
    TerminalCheckpoint,
    TerminalHistorySnapshot,
    Vec<u8>,
  ) {
    let bytes: Vec<_> = rows
      .iter()
      .flat_map(|row| {
        let mut record = serde_json::to_vec(row).unwrap();
        record.push(b'\n');
        record
      })
      .collect();
    let lines = normalize_history_rows(rows);
    let history = TerminalHistorySnapshot {
      format: ctmux_proto::TERMINAL_HISTORY_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_HISTORY_FORMAT_VERSION,
      sequence,
      generation: 0,
      revision: 1,
      retained_bytes: lines.iter().map(|line| line.len() as u64 + 1).sum(),
      lines,
      truncated: false,
    };
    let checkpoint = TerminalCheckpoint {
      format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
      format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
      sequence,
      terminal_size: ctmux_proto::TerminalSize::default(),
      payload: Vec::new(),
      input_prefix: Vec::new(),
    };
    let manifest = TerminalHistoryManifest {
      deferred_rows: 0,
      snapshot_id: snapshot_id.into(),
      sequence,
      generation: history.generation,
      revision: history.revision,
      total_rows: rows.len() as u64,
      total_bytes: bytes.len() as u64,
      total_lines: history.lines.len() as u64,
      first_line: 0,
      truncated: false,
      content_hash: hex::encode(Sha256::digest(&bytes)),
      scrollback_limit: 10_000,
      delta: None,
    };
    (manifest, checkpoint, history, bytes)
  }

  #[test]
  fn deferred_rows_must_fit_the_negotiated_physical_window() {
    let row = TerminalHistoryRow {
      text: "row".into(),
      wrapped: false,
      styles: vec![],
    };
    let (mut manifest, checkpoint, history, _) = fixture(10, "snap", &[row]);
    manifest.deferred_rows = 9_999;
    assert!(
      HistoryTransfer::new(manifest.clone(), &checkpoint, &history, PROTOCOL_VERSION).is_ok()
    );
    assert!(
      HistoryTransfer::new(
        manifest.clone(),
        &checkpoint,
        &history,
        ctmux_proto::CONTRACT_V1_5_35
      )
      .is_err()
    );
    for count in [10_000, u64::MAX] {
      manifest.deferred_rows = count;
      assert!(
        HistoryTransfer::new(manifest.clone(), &checkpoint, &history, PROTOCOL_VERSION).is_err()
      );
    }
  }

  #[test]
  fn byte_pages_can_split_utf8_and_preserve_repeated_lines() {
    let rows = vec![
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "界".into(),
        wrapped: false,
      },
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "same".into(),
        wrapped: false,
      },
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "same".into(),
        wrapped: false,
      },
      TerminalHistoryRow {
        styles: Vec::new(),
        text: "partial".into(),
        wrapped: true,
      },
    ];
    let (manifest, checkpoint, mut history, bytes) = fixture(9, "snap", &rows);
    history.lines = vec!["same".into()];
    let manifest = TerminalHistoryManifest {
      first_line: 2,
      ..manifest
    };
    let mut transfer =
      HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    for (index, byte) in bytes.iter().enumerate() {
      transfer
        .accept_page(
          index as u64,
          &[*byte],
          (index + 1 < bytes.len()).then_some(index as u64 + 1),
        )
        .unwrap();
    }
    let AttachmentEvent::HistoryReady { rows: actual, .. } = transfer.finish().unwrap().0 else {
      panic!("expected history")
    };
    assert_eq!(actual.as_ref(), rows);
    assert_eq!(normalize_history_rows(&actual), ["界", "same", "same"]);
  }

  #[test]
  fn repeated_snapshots_reuse_validated_rows_with_the_new_checkpoint() {
    let rows = [
      TerminalHistoryRow {
        text: "界".into(),
        wrapped: true,
        styles: vec![ctmux_proto::TerminalHistoryStyleSpan {
          start: 0,
          length: 1,
          style: ctmux_proto::TerminalStyle {
            bold: true,
            ..ctmux_proto::TerminalStyle::default()
          },
        }],
      },
      TerminalHistoryRow {
        text: "end".into(),
        wrapped: false,
        styles: Vec::new(),
      },
    ];
    let (manifest, checkpoint, history, bytes) = fixture(5, "first", &rows);
    let mut initial =
      HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    initial.accept_page(0, &bytes, None).unwrap();
    let (_, baseline) = initial.finish().unwrap();
    assert!(baseline.decoded.is_none());

    let (manifest, checkpoint, history, _) = fixture(9, "repeat", &rows);
    let repeated = HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    let decoded = repeated.decode_baseline(&baseline).unwrap();
    let (_, baseline) = repeated.into_ready(decoded);
    let retained = baseline.decoded.as_ref().unwrap();

    let (mut manifest, checkpoint, history, _) = fixture(13, "later", &rows);
    manifest.truncated = true;
    let later = HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    let decoded = later.decode_baseline(&baseline).unwrap();
    assert!(Arc::ptr_eq(&decoded.rows, &retained.rows));
    for (extra_rows, extra_lines) in [(1, 0), (0, 1)] {
      let (mut manifest, checkpoint, history, _) = fixture(14, "bad", &rows);
      manifest.total_rows += extra_rows;
      manifest.total_lines += extra_lines;
      manifest.first_line += extra_lines;
      let invalid =
        HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
      assert!(invalid.decode_baseline(&baseline).is_err());
    }
    let (event, _) = later.into_ready(decoded);
    assert!(matches!(event, AttachmentEvent::HistoryReady {
      snapshot_id, rows: actual
    } if snapshot_id == "later" && normalize_history_rows(&actual) == ["界end"] && actual.as_ref() == rows));
  }

  #[test]
  fn decoded_retention_bounds_include_styles_and_row_text() {
    let row = TerminalHistoryRow {
      text: "x".repeat(80),
      wrapped: false,
      styles: vec![ctmux_proto::TerminalHistoryStyleSpan {
        start: 0,
        length: 1,
        style: ctmux_proto::TerminalStyle {
          bold: true,
          ..ctmux_proto::TerminalStyle::default()
        },
      }],
    };
    let mut rows: Arc<[_]> = vec![row; 6_000].into();
    let lines = normalize_history_rows(&rows);
    assert!(RetainedHistory::bounded(&rows, lines.len() as u64).is_some());
    for row in Arc::get_mut(&mut rows).unwrap() {
      for start in 1..20 {
        row.styles.push(ctmux_proto::TerminalHistoryStyleSpan {
          start,
          ..row.styles[0]
        });
      }
    }
    assert!(RetainedHistory::bounded(&rows, lines.len() as u64).is_none());
    let wide = [TerminalHistoryRow {
      text: "x".repeat(MAX_RETAINED_DECODED_BYTES),
      wrapped: false,
      styles: vec![],
    }];
    assert!(RetainedHistory::bounded(&wide.into(), 1).is_none());
  }

  #[test]
  fn missing_pages_and_bad_hashes_are_rejected() {
    let rows = [TerminalHistoryRow {
      styles: Vec::new(),
      text: "retained".into(),
      wrapped: false,
    }];
    let (manifest, checkpoint, history, bytes) = fixture(9, "snap", &rows);
    let mut transfer =
      HistoryTransfer::new(manifest.clone(), &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    assert!(transfer.accept_page(1, &bytes, None).is_err());
    assert!(transfer.accept_page(0, &[], None).is_err());
    assert!(
      transfer
        .accept_page(0, &bytes, Some(bytes.len() as u64))
        .is_err()
    );
    let bad = TerminalHistoryManifest {
      content_hash: "0".repeat(64),
      ..manifest
    };
    let mut transfer = HistoryTransfer::new(bad, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    transfer.accept_page(0, &bytes, None).unwrap();
    assert!(transfer.finish().is_err());
  }

  #[test]
  fn mismatching_or_invalid_delta_descriptors_keep_the_full_transfer() {
    let rows = [
      TerminalHistoryRow {
        text: "retained".into(),
        wrapped: false,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "appended".into(),
        wrapped: false,
        styles: Vec::new(),
      },
    ];
    let (old, _, _, old_bytes) = fixture(5, "old", &rows[..1]);
    let baseline = HistoryBaseline {
      content_hash: old.content_hash,
      bytes: Arc::new(old_bytes),
      decoded: None,
    };
    let (manifest, checkpoint, history, bytes) = fixture(9, "new", &rows);
    let copy = ctmux_proto::HistoryDeltaCopy {
      baseline_offset: 0,
      target_offset: 0,
      bytes: baseline.bytes.len() as u64,
    };
    let valid = HistoryDeltaManifest {
      baseline_hash: baseline.content_hash.clone(),
      literal_bytes: (bytes.len() - baseline.bytes.len()) as u64,
      copies: vec![copy],
    };
    let cases = [
      (
        PROTOCOL_VERSION,
        HistoryDeltaManifest {
          baseline_hash: "0".repeat(64),
          ..valid.clone()
        },
      ),
      (
        PROTOCOL_VERSION,
        HistoryDeltaManifest {
          copies: vec![copy, copy],
          ..valid.clone()
        },
      ),
      (
        PROTOCOL_VERSION,
        HistoryDeltaManifest {
          copies: vec![ctmux_proto::HistoryDeltaCopy {
            baseline_offset: u64::MAX,
            ..copy
          }],
          ..valid.clone()
        },
      ),
      (ctmux_proto::CONTRACT_V1_4_25, valid),
    ];
    for (version, delta) in cases {
      let mut transfer = HistoryTransfer::new(
        TerminalHistoryManifest {
          delta: Some(delta),
          ..manifest.clone()
        },
        &checkpoint,
        &history,
        version,
      )
      .unwrap();
      assert!(!transfer.prefer_delta(&baseline));
      assert!(matches!(
        transfer.request(HistoryCompression::None),
        ClientMessage::HistoryRequest { offset: 0, .. }
      ));
      transfer.accept_page(0, &bytes, None).unwrap();
      assert!(matches!(
        transfer.finish().unwrap().0,
        AttachmentEvent::HistoryReady { rows: actual, .. } if actual.as_ref() == rows
      ));
    }
  }

  #[test]
  fn empty_snapshot_completes_without_a_page_request() {
    let (manifest, checkpoint, history, _) = fixture(9, "snap", &[]);
    let transfer = HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    assert!(transfer.is_complete());
    assert!(
      matches!(transfer.finish().unwrap().0, AttachmentEvent::HistoryReady { rows, .. } if rows.is_empty())
    );
  }

  #[test]
  fn checksummed_control_characters_are_rejected() {
    for text in ["\x1b[3J", "\u{009b}3J"] {
      let rows = [TerminalHistoryRow {
        styles: Vec::new(),
        text: text.into(),
        wrapped: false,
      }];
      let (manifest, checkpoint, history, bytes) = fixture(9, "snap", &rows);
      let mut transfer =
        HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
      transfer.accept_page(0, &bytes, None).unwrap();
      assert!(transfer.finish().is_err());
    }
  }

  #[test]
  fn checksummed_style_ranges_are_validated_before_publication() {
    use ctmux_proto::{TerminalHistoryStyleSpan, TerminalStyle};
    let rows = [TerminalHistoryRow {
      text: "界".into(),
      wrapped: false,
      styles: vec![TerminalHistoryStyleSpan {
        start: 0,
        length: 2,
        style: TerminalStyle {
          bold: true,
          ..TerminalStyle::default()
        },
      }],
    }];
    let (manifest, checkpoint, history, bytes) = fixture(9, "snap", &rows);
    let mut transfer =
      HistoryTransfer::new(manifest, &checkpoint, &history, PROTOCOL_VERSION).unwrap();
    transfer.accept_page(0, &bytes, None).unwrap();
    assert!(transfer.finish().is_err());
  }
}
