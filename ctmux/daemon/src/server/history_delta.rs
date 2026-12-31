use ctmux_proto::{
  CONTRACT_V1_4_26, HistoryDeltaCopy, HistoryDeltaManifest, MAX_HISTORY_DELTA_COPIES,
  history_page_bytes,
};
use std::collections::HashMap;

/// Describe unchanged JSONL rows as copies and return the literal bytes in
/// target order. The complete target is still pinned for a full transfer.
pub(super) fn build(
  baseline_hash: &str,
  baseline: &[u8],
  target: &[u8],
) -> Option<(HistoryDeltaManifest, Vec<u8>)> {
  if baseline.is_empty() {
    return None;
  }

  // Appending to an untrimmed window does not need a row index or a second
  // pass over the retained scrollback.
  let appended = if std::ptr::eq(baseline, target) {
    Some(&target[target.len()..])
  } else {
    target.strip_prefix(baseline)
  };
  if let Some(appended) = appended {
    let copies = vec![HistoryDeltaCopy {
      baseline_offset: 0,
      target_offset: 0,
      bytes: baseline.len() as u64,
    }];
    let delta = manifest(baseline_hash, appended.len(), copies);
    return (appended.is_empty() || saves_bytes(&delta, target.len()))
      .then(|| (delta, appended.to_vec()));
  }

  // Growing the requested depth at an idle prompt only prepends rows.
  // Compare bytes once, even when the entire history is repeated prompts.
  if let Some(older) = target.strip_suffix(baseline) {
    let copies = vec![HistoryDeltaCopy {
      baseline_offset: 0,
      target_offset: older.len() as u64,
      bytes: baseline.len() as u64,
    }];
    let delta = manifest(baseline_hash, older.len(), copies);
    return saves_bytes(&delta, target.len()).then(|| (delta, older.to_vec()));
  }

  let mut rows = HashMap::new();
  let mut offset = 0;
  for row in baseline.split_inclusive(|byte| *byte == b'\n') {
    rows.entry(row).or_insert(offset);
    offset += row.len();
  }

  let mut copies: Vec<HistoryDeltaCopy> = Vec::new();
  let mut literals = Vec::new();
  let mut target_offset = 0;
  let mut next_baseline_offset = Some(0);
  for row in target.split_inclusive(|byte| *byte == b'\n') {
    let source = next_baseline_offset
      .filter(|&start| baseline.get(start..start + row.len()) == Some(row))
      .or_else(|| rows.get(row).copied());
    if let Some(source) = source {
      if let Some(last) = copies.last_mut()
        && last.baseline_offset + last.bytes == source as u64
        && last.target_offset + last.bytes == target_offset as u64
      {
        last.bytes += row.len() as u64;
      } else {
        if copies.len() == MAX_HISTORY_DELTA_COPIES {
          return None;
        }
        copies.push(HistoryDeltaCopy {
          baseline_offset: source as u64,
          target_offset: target_offset as u64,
          bytes: row.len() as u64,
        });
      }
      next_baseline_offset = Some(source + row.len());
    } else {
      literals.extend_from_slice(row);
      next_baseline_offset = None;
    }
    target_offset += row.len();
  }
  let delta = manifest(baseline_hash, literals.len(), copies);
  saves_bytes(&delta, target.len()).then_some((delta, literals))
}

fn manifest(
  baseline_hash: &str,
  literal_bytes: usize,
  copies: Vec<HistoryDeltaCopy>,
) -> HistoryDeltaManifest {
  HistoryDeltaManifest {
    baseline_hash: baseline_hash.to_owned(),
    literal_bytes: literal_bytes as u64,
    copies,
  }
}

fn saves_bytes(delta: &HistoryDeltaManifest, full_bytes: usize) -> bool {
  // Count the optional field and the additional baseline identity in each
  // request. The replies use the same framing in either mode.
  serde_json::to_vec(delta).is_ok_and(|encoded| {
    let metadata_bytes = (encoded.len() + b",\"delta\":".len()) as u64;
    let page_bytes = history_page_bytes(CONTRACT_V1_4_26) as u64;
    let pages = delta.literal_bytes.div_ceil(page_bytes);
    let request_overhead =
      (b"_delta,\"baseline_hash\":\"\"".len() + delta.baseline_hash.len()) as u64;
    delta.literal_bytes + metadata_bytes + pages * request_overhead < full_bytes as u64
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  const BASELINE_HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

  fn encode(label: &str) -> Vec<u8> {
    format!(
      "{{\"text\":\"{label} {}\",\"wrapped\":false}}\n",
      "x".repeat(512)
    )
    .into_bytes()
  }

  #[test]
  fn append_and_identical_history_use_one_copy() {
    let base = [encode("first"), encode("second")].concat();
    let append = encode("third");
    let target = [base.as_slice(), append.as_slice()].concat();
    let (delta, literal) = build(BASELINE_HASH, &base, &target).unwrap();
    assert_eq!(literal, append);
    assert_eq!(delta.literal_bytes, literal.len() as u64);
    assert_eq!(delta.baseline_hash, BASELINE_HASH);
    let (unchanged, empty) = build(BASELINE_HASH, &base, &base).unwrap();
    assert_eq!(empty, Vec::<u8>::new());
    assert_eq!(unchanged.literal_bytes, 0);
    for copies in [delta.copies, unchanged.copies] {
      assert_eq!(copies.len(), 1);
      assert_eq!(copies[0].baseline_offset, 0);
      assert_eq!(copies[0].target_offset, 0);
      assert_eq!(copies[0].bytes, base.len() as u64);
    }
  }

  #[test]
  fn trim_and_scattered_replacements_keep_exact_matching_rows() {
    let trimmed = encode("trimmed");
    let keep_first = encode("keep first");
    let keep_second = encode("keep second");
    let keep_third = encode("keep third");
    let old = encode("replace");
    let new = encode("new");
    let appended = encode("appended");
    let base = [
      trimmed.as_slice(),
      &keep_first,
      &keep_second,
      &old,
      &keep_third,
      &old,
    ]
    .concat();
    let target = [
      keep_first.as_slice(),
      &keep_second,
      &new,
      &keep_third,
      &appended,
    ]
    .concat();
    let (delta, literal) = build(BASELINE_HASH, &base, &target).unwrap();
    assert_eq!(literal, [new.as_slice(), &appended].concat());
    assert_eq!(delta.copies.len(), 2);
    assert_eq!(delta.copies[0].baseline_offset, trimmed.len() as u64);
    assert_eq!(delta.copies[0].target_offset, 0);
    assert_eq!(
      delta.copies[0].bytes,
      (keep_first.len() + keep_second.len()) as u64
    );
    assert_eq!(
      delta.copies[1].target_offset,
      (keep_first.len() + keep_second.len() + new.len()) as u64
    );
    assert_eq!(delta.copies[1].bytes, keep_third.len() as u64);
  }

  #[test]
  fn falls_back_when_a_patch_cannot_save_bytes() {
    assert!(build(BASELINE_HASH, &encode("one"), &encode("two")).is_none());
    assert!(build(BASELINE_HASH, &[], &encode("one")).is_none());
    assert!(build(BASELINE_HASH, &encode("one"), &[]).is_none());
    assert!(build(BASELINE_HASH, b"1\n2\n", b"2\n").is_none());
  }
}
