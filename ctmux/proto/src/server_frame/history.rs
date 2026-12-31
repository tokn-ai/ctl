//! Encode pages in transit only. Hashes, offsets and delta copies refer to
//! the original JSONL, including its padding, escaping and style spans.
use super::HISTORY_PAGE_TAG;
use crate::CodecError;
use std::borrow::Cow;

pub(super) const COMPACT_TAG: u8 = 5;
pub(super) const ZSTD_TAG: u8 = 6;
const PREFIX: &[u8] = br#"{"text":""#;
const UNWRAPPED: &[u8] = br#"","wrapped":false"#;
const WRAPPED: &[u8] = br#"","wrapped":true"#;
const STYLES: &[u8] = br#","styles":"#;
const END: &[u8] = b"}\n";
const WRAP_BIT: u16 = 1 << 15;
const LITERAL: u16 = u16::MAX;

pub(super) fn encode(data: &[u8], allow_zstd: bool) -> (u8, Cow<'_, [u8]>) {
  let compact = pack(data);
  let best = compact.as_ref().map_or(data.len(), Vec::len);
  // Small deltas rarely justify setting up a compressor. Compress the
  // original bytes so the receiver only needs one decoding pass.
  if allow_zstd
    && data.len() >= 1024
    && let Ok(frame) = zstd::bulk::compress(data, 1)
    && frame.len() < best
  {
    return (ZSTD_TAG, Cow::Owned(frame));
  }
  match compact {
    Some(packed) => (COMPACT_TAG, Cow::Owned(packed)),
    None => (HISTORY_PAGE_TAG, Cow::Borrowed(data)),
  }
}

// A page can start or end within a UTF-8 character. Keep unrecognized
// segments verbatim through the next newline or the end of this page.
fn pack(data: &[u8]) -> Option<Vec<u8>> {
  if data.len() < PREFIX.len() + WRAPPED.len() + END.len() || data.contains(&0) {
    return None;
  }
  let mut packed = Vec::with_capacity(data.len());
  for line in data.split_inclusive(|&b| b == b'\n') {
    if pack_row(line, &mut packed).is_none() {
      packed.extend(LITERAL.to_be_bytes());
      packed.extend_from_slice(line);
    }
    if packed.len() >= data.len() {
      return None;
    }
  }
  Some(packed)
}

fn pack_row(line: &[u8], packed: &mut Vec<u8>) -> Option<()> {
  let body = line.strip_prefix(PREFIX)?.strip_suffix(END)?;
  let (fields, styles) = if body.ends_with(b"]") {
    let index = body.windows(STYLES.len()).position(|s| s == STYLES)?;
    (&body[..index], Some(&body[index + STYLES.len()..]))
  } else {
    (body, None)
  };
  let (text, flag) = if let Some(text) = fields.strip_suffix(UNWRAPPED) {
    (text, 0)
  } else {
    (fields.strip_suffix(WRAPPED)?, WRAP_BIT)
  };
  let padding = text.iter().rev().take_while(|&&b| b == b' ').count();
  let count = u16::try_from(padding).ok()?;
  if count >= WRAP_BIT || count | flag == LITERAL {
    return None;
  }
  packed.extend((count | flag).to_be_bytes());
  packed.extend_from_slice(&text[..text.len() - padding]);
  if let Some(styles) = styles {
    // Literal NUL and LF cannot occur in JSON strings.
    packed.push(0);
    packed.extend_from_slice(styles);
  }
  packed.push(b'\n');
  Some(())
}

pub(super) fn decode(tag: u8, data: &[u8], limit: usize) -> Result<Vec<u8>, CodecError> {
  let invalid = CodecError::InvalidBinaryFrame("invalid encoded history page");
  if data.is_empty() || data.len() >= limit {
    return Err(invalid);
  }
  let decoded = match tag {
    COMPACT_TAG => unpack(data, limit),
    ZSTD_TAG => decompress(data, limit),
    _ => None,
  };
  decoded
    .filter(|bytes| bytes.len() > data.len())
    .ok_or(invalid)
}

fn unpack(mut data: &[u8], limit: usize) -> Option<Vec<u8>> {
  let mut result = Vec::with_capacity(limit);
  while !data.is_empty() {
    let (header, tail) = data.split_first_chunk::<2>()?;
    let header = u16::from_be_bytes(*header);
    let end = tail
      .iter()
      .position(|&b| b == b'\n')
      .map_or(tail.len(), |n| n + 1);
    let (segment, rest) = tail.split_at(end);
    data = rest;
    if header == LITERAL {
      if segment.is_empty() || result.len() + segment.len() > limit {
        return None;
      }
      result.extend_from_slice(segment);
      continue;
    }
    let line = segment.strip_suffix(b"\n")?;
    let (text, styles) = match line.iter().position(|&b| b == 0) {
      Some(i) => (&line[..i], Some(&line[i + 1..])),
      None => (line, None),
    };
    let padding = usize::from(header & !WRAP_BIT);
    let wrap = if header & WRAP_BIT == 0 {
      UNWRAPPED
    } else {
      WRAPPED
    };
    let length = PREFIX.len()
      + text.len()
      + padding
      + wrap.len()
      + styles.map_or(0, |s| STYLES.len() + s.len())
      + END.len();
    if result.len() + length > limit {
      return None;
    }
    result.extend_from_slice(PREFIX);
    result.extend_from_slice(text);
    result.resize(result.len() + padding, b' ');
    result.extend_from_slice(wrap);
    if let Some(styles) = styles {
      result.extend_from_slice(STYLES);
      result.extend_from_slice(styles);
    }
    result.extend_from_slice(END);
  }
  Some(result)
}

fn decompress(data: &[u8], limit: usize) -> Option<Vec<u8>> {
  // Require one sized frame and reject oversized output before allocating.
  let size = zstd::zstd_safe::get_frame_content_size(data).ok()??;
  if size > limit as u64 || zstd::zstd_safe::find_frame_compressed_size(data).ok()? != data.len() {
    return None;
  }
  let decoded = zstd::bulk::decompress(data, limit).ok()?;
  (decoded.len() as u64 == size).then_some(decoded)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    CONTRACT_V1_5_29, CONTRACT_V1_5_30, FrameReader, HistoryCompression, ServerMessage,
    TerminalHistoryRow, history_page_bytes, read_server_frame,
    write_sized_server_frame_with_compression,
  };
  use std::io::Write;

  const PAGE: usize = history_page_bytes(CONTRACT_V1_5_30);

  #[test]
  fn compact_rows_preserve_literal_text_styles_wrap_and_padding() {
    let data = concat!(
      "{\"text\":\"\\\"界\\\\\\t          \",\"wrapped\":true}\n",
      "{\"text\":\"ok  \",\"wrapped\":false,\"styles\":[{\"start\":2,\"length\":2,\"style\":{\"inverse\":true}}]}\n",
      "{\"text\":\"\",\"wrapped\":false}\n"
    );
    let packed = pack(data.as_bytes()).unwrap();
    assert_eq!(&packed[..2], &[0x80, 10]);
    assert_eq!(
      &packed[2..],
      concat!(
        "\\\"界\\\\\\t\n",
        "\0\u{2}ok\0[{\"start\":2,\"length\":2,\"style\":{\"inverse\":true}}]\n",
        "\0\0\n"
      )
      .as_bytes()
    );
    assert_eq!(decode(COMPACT_TAG, &packed, PAGE).unwrap(), data.as_bytes());

    // Include page breaks inside multibyte glyphs, escaped text, styles and headers.
    let repeated = data.repeat(3);
    for i in 0..=repeated.len() {
      for part in [&repeated.as_bytes()[..i], &repeated.as_bytes()[i..]] {
        let (tag, body) = encode(part, false);
        if tag == HISTORY_PAGE_TAG {
          assert_eq!(body.as_ref(), part);
        } else {
          assert_eq!(tag, COMPACT_TAG);
          assert!(body.len() < part.len());
          assert_eq!(decode(tag, &body, PAGE).unwrap(), part);
        }
      }
    }
  }

  #[test]
  fn no_expansion_or_truncation_for_literal_and_wide_rows() {
    for data in [
      &[][..],
      b"partial",
      b"\"\ntrailing fragment",
      &[0, 255, 7, 13],
    ] {
      assert_eq!(encode(data, true), (HISTORY_PAGE_TAG, Cow::Borrowed(data)));
    }
    for width in [0, 255, 256, 32766, 32767, 32768, 60000] {
      let row = format!("{{\"text\":\"{:width$}\",\"wrapped\":true}}\n", "");
      let (tag, bytes) = encode(row.as_bytes(), false);
      if width >= 32767 {
        assert_eq!(tag, HISTORY_PAGE_TAG);
        assert_eq!(bytes.as_ref(), row.as_bytes());
      } else {
        assert_eq!(tag, COMPACT_TAG);
        assert_eq!(decode(tag, &bytes, PAGE).unwrap(), row.as_bytes());
      }
    }
  }

  #[test]
  fn zstd_requests_can_use_raw_or_compact_pages() {
    let small = [b'x'; 1023];
    assert_eq!(encode(&small, true).0, HISTORY_PAGE_TAG);
    let padded = format!("{{\"text\":\"{:2048}\",\"wrapped\":false}}\n", "");
    let (tag, body) = encode(padded.as_bytes(), true);
    assert_eq!(tag, COMPACT_TAG);
    assert_eq!(body.len(), 3);
    assert_eq!(decode(tag, &body, PAGE).unwrap(), padded.as_bytes());

    // A page of literal, varied bytes must not grow to fit a Zstandard header.
    let mut state = 1_u32;
    let mut literal = Vec::new();
    for _ in 0..1024 {
      state ^= state << 13;
      state ^= state >> 17;
      state ^= state << 5;
      literal.extend(state.to_be_bytes());
    }
    assert_eq!(
      encode(&literal, true),
      (HISTORY_PAGE_TAG, Cow::Borrowed(literal.as_slice()))
    );
  }

  #[test]
  fn reject_malformed_or_oversized_pages() {
    for bytes in [
      &[][..],
      &[1],
      &[255, 255],
      &[0, 0, b'x'],
      &[127, 255, b'\n', 127, 255, b'\n'],
    ] {
      assert!(decode(COMPACT_TAG, bytes, PAGE).is_err());
    }
    let exact = zstd::bulk::compress(&vec![b'x'; PAGE], 1).unwrap();
    assert_eq!(decode(ZSTD_TAG, &exact, PAGE).unwrap().len(), PAGE);
    let large = zstd::bulk::compress(&vec![b'x'; PAGE + 1], 1).unwrap();
    for bytes in [
      large,
      vec![1, 2, 3],
      exact[..exact.len() - 1].to_vec(),
      exact.repeat(2),
      [exact.as_slice(), b"trailing"].concat(),
    ] {
      assert!(decode(ZSTD_TAG, &bytes, PAGE).is_err());
    }
  }

  #[tokio::test]
  async fn history_wire_sizes_and_offsets_for_the_thousand_line_comparison() {
    // 23 live lines and a blank cursor row leave 977 physical history rows.
    let mut data = Vec::new();
    for index in 1..=977 {
      let row = TerminalHistoryRow {
        text: format!("row{index:05} {}{}", "x".repeat(51), " ".repeat(20)),
        wrapped: false,
        styles: Vec::new(),
      };
      serde_json::to_writer(&mut data, &row).unwrap();
      writeln!(&mut data).unwrap();
    }
    assert_eq!(data.len(), 105_516);
    for (version, compression, tag) in [
      (CONTRACT_V1_5_29, HistoryCompression::Zstd, HISTORY_PAGE_TAG),
      (CONTRACT_V1_5_30, HistoryCompression::None, COMPACT_TAG),
      (CONTRACT_V1_5_30, HistoryCompression::Zstd, ZSTD_TAG),
    ] {
      let mut total = 0;
      for (index, chunk) in data.chunks(PAGE).enumerate() {
        let offset = index * PAGE;
        let end = offset + chunk.len();
        let page = ServerMessage::HistoryPage {
          snapshot_id: "12345678-1234-1234-1234-123456789abc".into(),
          offset: offset as u64,
          data: chunk.to_vec(),
          next_offset: (end < data.len()).then_some(end as u64),
        };
        let mut wire = Vec::new();
        let n = write_sized_server_frame_with_compression(&mut wire, &page, version, compression)
          .await
          .unwrap();
        assert_eq!(wire.len(), n);
        assert_eq!(wire[4], tag);
        total += n;
        if tag == ZSTD_TAG {
          assert!(matches!(
            read_server_frame(&mut wire.as_slice(), version).await,
            Err(CodecError::InvalidBinaryFrame(
              "Zstandard history was not requested"
            ))
          ));
        }
        assert_eq!(
          FrameReader::new(wire.as_slice())
            .read_server_frame_with_compression(version, compression)
            .await
            .unwrap(),
          Some(page)
        );
        if tag != HISTORY_PAGE_TAG {
          assert!(
            FrameReader::new(wire.as_slice())
              .read_server_frame_with_compression(CONTRACT_V1_5_29, compression)
              .await
              .is_err()
          );
          wire[5..13].copy_from_slice(&u64::MAX.to_be_bytes());
          assert!(
            FrameReader::new(wire.as_slice())
              .read_server_frame_with_compression(version, compression)
              .await
              .is_err()
          );
        }
      }
      eprintln!("history page tag {tag}: {total} bytes");
      match tag {
        HISTORY_PAGE_TAG => assert_eq!(total, 105_618),
        COMPACT_TAG => assert_eq!(total, 61_702),
        ZSTD_TAG => assert!(total < 4_096),
        _ => unreachable!(),
      }
    }
  }
}
