use super::{
  ARCHIVE_CHUNK_BYTES, CodecError, ProtocolVersion, ServerMessage, history_page_bytes,
  screen_delta, supports_compact_history, supports_session_archive, uses_binary_server_frames,
  write_frame_parts, write_sized_frame,
};
use std::borrow::Cow;
use tokio::io::AsyncWrite;

mod history;

/// Extra compression a viewer is willing to receive for this history page.
/// Compact rows need only the negotiated contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryCompression {
  #[default]
  None,
  Zstd,
}

const OUTPUT_TAG: u8 = 1;
const HISTORY_PAGE_TAG: u8 = 2;
const ARCHIVE_CHUNK_TAG: u8 = 3;
const SCREEN_DELTA_TAG: u8 = 4;
const SCREEN_DELTA_HEADER_BYTES: usize = 1 + 8 + 8;
const OUTPUT_HEADER_BYTES: usize = 1 + 8;
const HISTORY_PAGE_HEADER_BYTES: usize = 1 + 8 + 1 + 1;
const MAX_SNAPSHOT_ID_BYTES: usize = u8::MAX as usize;

/// Writes a length-prefixed server message using the selected contract.
/// Output, history pages, and archive chunks use binary bodies when negotiated.
/// # Errors
/// Returns an error when the message cannot be encoded for the selected
/// contract or the transport cannot be written or flushed.
pub async fn write_server_frame<W>(
  writer: &mut W,
  message: &ServerMessage,
  version: ProtocolVersion,
) -> Result<(), CodecError>
where
  W: AsyncWrite + Unpin,
{
  write_sized_server_frame(writer, message, version)
    .await
    .map(|_| ())
}

/// Writes a server frame with the selected contract and returns its encoded byte length,
/// including the length prefix.
///
/// # Errors
/// Returns an error when encoding, writing, or flushing fails.
pub async fn write_sized_server_frame<W>(
  writer: &mut W,
  message: &ServerMessage,
  version: ProtocolVersion,
) -> Result<usize, CodecError>
where
  W: AsyncWrite + Unpin,
{
  write_sized_server_frame_with_compression(writer, message, version, HistoryCompression::None)
    .await
}

/// Write a server frame, permitting Zstandard only for a requested history page.
/// The result includes the length prefix and counts bytes after encoding.
///
/// # Errors
/// Returns an error if the selected contract, frame or write is invalid.
pub async fn write_sized_server_frame_with_compression<W: AsyncWrite + Unpin>(
  writer: &mut W,
  message: &ServerMessage,
  version: ProtocolVersion,
  compression: HistoryCompression,
) -> Result<usize, CodecError> {
  if let ServerMessage::ScreenDelta {
    sequence_start,
    sequence_end,
    data,
  } = message
  {
    if !screen_delta::valid_for_version(*sequence_start, *sequence_end, data, version) {
      return Err(CodecError::InvalidBinaryFrame(
        "invalid or unnegotiated screen delta",
      ));
    }
    let mut prefix = [0; 4 + SCREEN_DELTA_HEADER_BYTES];
    prefix[4] = SCREEN_DELTA_TAG;
    prefix[5..13].copy_from_slice(&sequence_start.to_be_bytes());
    prefix[13..].copy_from_slice(&sequence_end.to_be_bytes());
    return write_frame_parts(writer, &mut prefix, data).await;
  }
  if let ServerMessage::ArchiveChunk { data } = message {
    if !supports_session_archive(version) {
      return Err(CodecError::InvalidBinaryFrame(
        "session archive was not negotiated",
      ));
    }
    validate_archive_chunk(data.len())?;
    let mut prefix = [0, 0, 0, 0, ARCHIVE_CHUNK_TAG];
    return write_frame_parts(writer, &mut prefix, data).await;
  }
  if !uses_binary_server_frames(version) {
    return write_sized_frame(writer, message).await;
  }

  match message {
    ServerMessage::Output {
      sequence_start,
      sequence_end,
      data,
    } => {
      if output_end(*sequence_start, data.len())? != *sequence_end {
        return Err(CodecError::InvalidBinaryFrame(
          "output sequence does not match its byte length",
        ));
      }
      let mut prefix = [0; 4 + OUTPUT_HEADER_BYTES];
      prefix[4] = OUTPUT_TAG;
      prefix[5..].copy_from_slice(&sequence_start.to_be_bytes());
      write_frame_parts(writer, &mut prefix, data).await
    }
    ServerMessage::HistoryPage {
      snapshot_id,
      offset,
      data,
      next_offset,
    } => {
      let id_len = u8::try_from(snapshot_id.len())
        .ok()
        .filter(|length| *length != 0)
        .ok_or(CodecError::InvalidBinaryFrame(
          "snapshot identifier length must be between 1 and 255 bytes",
        ))?;
      let more = next_offset.is_some();
      if history_next_offset(version, *offset, data.len(), more)? != *next_offset {
        return Err(CodecError::InvalidBinaryFrame(
          "history continuation offset does not match its byte length",
        ));
      }
      let (tag, body) = if supports_compact_history(version) {
        history::encode(data, compression == HistoryCompression::Zstd)
      } else {
        (HISTORY_PAGE_TAG, Cow::Borrowed(data.as_slice()))
      };
      let mut prefix = [0; 4 + HISTORY_PAGE_HEADER_BYTES + MAX_SNAPSHOT_ID_BYTES];
      prefix[4] = tag;
      prefix[5..13].copy_from_slice(&offset.to_be_bytes());
      prefix[13] = u8::from(more);
      prefix[14] = id_len;
      let prefix_len = 4 + HISTORY_PAGE_HEADER_BYTES + usize::from(id_len);
      prefix[15..prefix_len].copy_from_slice(snapshot_id.as_bytes());
      write_frame_parts(writer, &mut prefix[..prefix_len], &body).await
    }
    _ => write_sized_frame(writer, message).await,
  }
}

pub(super) fn decode(
  payload: Vec<u8>,
  version: ProtocolVersion,
  compression: HistoryCompression,
) -> Result<ServerMessage, CodecError> {
  match payload.first().copied() {
    Some(OUTPUT_TAG) => decode_output(payload),
    Some(SCREEN_DELTA_TAG) => decode_delta(payload, version),
    Some(history::COMPACT_TAG | history::ZSTD_TAG) if !supports_compact_history(version) => Err(
      CodecError::InvalidBinaryFrame("encoded history was not negotiated"),
    ),
    Some(history::ZSTD_TAG) if compression != HistoryCompression::Zstd => Err(
      CodecError::InvalidBinaryFrame("Zstandard history was not requested"),
    ),
    Some(HISTORY_PAGE_TAG | history::COMPACT_TAG | history::ZSTD_TAG) => {
      decode_history_page(payload, version)
    }
    Some(ARCHIVE_CHUNK_TAG) if supports_session_archive(version) => {
      let mut data = payload;
      validate_archive_chunk(data.len() - 1)?;
      data.remove(0);
      Ok(ServerMessage::ArchiveChunk { data })
    }
    _ => match serde_json::from_slice(&payload)? {
      ServerMessage::ScreenDelta { .. } => Err(CodecError::InvalidBinaryFrame(
        "screen deltas require binary framing",
      )),
      message => Ok(message),
    },
  }
}

fn decode_delta(
  mut payload: Vec<u8>,
  version: ProtocolVersion,
) -> Result<ServerMessage, CodecError> {
  let Some((start, rest)) = payload[1..].split_first_chunk::<8>() else {
    return Err(CodecError::InvalidBinaryFrame("truncated screen delta"));
  };
  let Some((end, data)) = rest.split_first_chunk::<8>() else {
    return Err(CodecError::InvalidBinaryFrame("truncated screen delta"));
  };
  let (sequence_start, sequence_end) = (u64::from_be_bytes(*start), u64::from_be_bytes(*end));
  if !screen_delta::valid_for_version(sequence_start, sequence_end, data, version) {
    return Err(CodecError::InvalidBinaryFrame("invalid screen delta"));
  }
  drop(payload.drain(..SCREEN_DELTA_HEADER_BYTES));
  Ok(ServerMessage::ScreenDelta {
    sequence_start,
    sequence_end,
    data: payload,
  })
}

fn validate_archive_chunk(bytes: usize) -> Result<(), CodecError> {
  if bytes == 0 || bytes > ARCHIVE_CHUNK_BYTES {
    return Err(CodecError::InvalidBinaryFrame(
      "invalid archive chunk length",
    ));
  }
  Ok(())
}

fn decode_output(mut payload: Vec<u8>) -> Result<ServerMessage, CodecError> {
  let Some((start, data)) = payload[1..].split_first_chunk::<8>() else {
    return Err(CodecError::InvalidBinaryFrame("truncated output header"));
  };
  let sequence_start = u64::from_be_bytes(*start);
  let sequence_end = output_end(sequence_start, data.len())?;
  drop(payload.drain(..OUTPUT_HEADER_BYTES));
  Ok(ServerMessage::Output {
    sequence_start,
    sequence_end,
    data: payload,
  })
}

fn decode_history_page(
  mut payload: Vec<u8>,
  version: ProtocolVersion,
) -> Result<ServerMessage, CodecError> {
  let Some((offset, rest)) = payload[1..].split_first_chunk::<8>() else {
    return Err(CodecError::InvalidBinaryFrame("truncated history header"));
  };
  let [more, id_len, rest @ ..] = rest else {
    return Err(CodecError::InvalidBinaryFrame("truncated history header"));
  };
  let more = match more {
    0 => false,
    1 => true,
    _ => {
      return Err(CodecError::InvalidBinaryFrame(
        "invalid history continuation flag",
      ));
    }
  };
  let id_len = usize::from(*id_len);
  let Some((snapshot_id, data)) = rest.split_at_checked(id_len).filter(|_| id_len != 0) else {
    return Err(CodecError::InvalidBinaryFrame(
      "missing or truncated snapshot identifier",
    ));
  };
  let snapshot_id = std::str::from_utf8(snapshot_id)
    .map_err(|_| CodecError::InvalidBinaryFrame("snapshot identifier is not UTF-8"))?
    .to_owned();
  let offset = u64::from_be_bytes(*offset);
  let payload = if payload[0] == HISTORY_PAGE_TAG {
    drop(payload.drain(..HISTORY_PAGE_HEADER_BYTES + id_len));
    payload
  } else {
    history::decode(payload[0], data, history_page_bytes(version))?
  };
  let next_offset = history_next_offset(version, offset, payload.len(), more)?;
  Ok(ServerMessage::HistoryPage {
    snapshot_id,
    offset,
    data: payload,
    next_offset,
  })
}

fn output_end(sequence_start: u64, data_len: usize) -> Result<u64, CodecError> {
  sequence_start
    .checked_add(data_len as u64)
    .ok_or(CodecError::InvalidBinaryFrame("output sequence overflow"))
}

fn history_next_offset(
  version: ProtocolVersion,
  offset: u64,
  data_len: usize,
  more: bool,
) -> Result<Option<u64>, CodecError> {
  if data_len > history_page_bytes(version) {
    return Err(CodecError::InvalidBinaryFrame(
      "history page exceeds its byte limit",
    ));
  }
  if more && data_len == 0 {
    return Err(CodecError::InvalidBinaryFrame(
      "empty history page cannot continue",
    ));
  }
  let end = offset
    .checked_add(data_len as u64)
    .ok_or(CodecError::InvalidBinaryFrame("history offset overflow"))?;
  Ok(more.then_some(end))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    CONTRACT_V1_3_23, CONTRACT_V1_4_24, CONTRACT_V1_4_25, FrameReader, MAX_FRAME_SIZE,
    read_server_frame, read_sized_frame, write_frame,
  };
  use tokio::io::{AsyncWriteExt, duplex};

  #[tokio::test]
  async fn styled_screen_deltas_require_the_avt_contract_in_both_directions() {
    use crate::{CONTRACT_V1_4_26, CONTRACT_V1_4_27, CONTRACT_V1_4_28};
    let delta = ServerMessage::ScreenDelta {
      sequence_start: 12,
      sequence_end: 123,
      data: "\x1b[20;1H\x1b[36m⠼\x1b[0m\x1b[22;3H".as_bytes().to_vec(),
    };
    let mut binary = Vec::new();
    write_server_frame(&mut binary, &delta, CONTRACT_V1_4_28)
      .await
      .unwrap();
    assert_eq!(
      read_server_frame(&mut binary.as_slice(), CONTRACT_V1_4_28)
        .await
        .unwrap(),
      Some(delta.clone())
    );
    for version in [CONTRACT_V1_4_26, CONTRACT_V1_4_27] {
      let mut rejected = Vec::new();
      assert!(
        write_server_frame(&mut rejected, &delta, version)
          .await
          .is_err()
      );
      assert_eq!(rejected, [] as [u8; 0]);
      assert!(
        read_server_frame(&mut binary.as_slice(), version)
          .await
          .is_err()
      );
    }
    let mut json = Vec::new();
    write_frame(&mut json, &delta).await.unwrap();
    assert!(
      read_server_frame(&mut json.as_slice(), CONTRACT_V1_4_28)
        .await
        .is_err()
    );
  }

  #[tokio::test]
  async fn screen_delta_requires_the_negotiated_binary_layout() {
    use crate::{CONTRACT_V1_0_13, CONTRACT_V1_4_26, CONTRACT_V1_4_27};
    let delta = ServerMessage::ScreenDelta {
      sequence_start: 12,
      sequence_end: 64,
      data: b"\r\x1b[2Kprogress".to_vec(),
    };
    let mut binary = Vec::new();
    let size = write_sized_server_frame(&mut binary, &delta, CONTRACT_V1_4_27)
      .await
      .unwrap();
    assert_eq!(size, binary.len());
    assert_eq!(&binary[..5], &[0, 0, 0, 30, 4]);
    assert_eq!(&binary[5..13], &12_u64.to_be_bytes());
    assert_eq!(&binary[13..21], &64_u64.to_be_bytes());
    assert_eq!(&binary[21..], b"\r\x1b[2Kprogress");
    assert_eq!(
      read_server_frame(&mut binary.as_slice(), CONTRACT_V1_4_27)
        .await
        .unwrap(),
      Some(delta.clone())
    );
    let mut json = Vec::new();
    write_frame(&mut json, &delta).await.unwrap();
    for version in [CONTRACT_V1_0_13, CONTRACT_V1_4_26, CONTRACT_V1_4_27] {
      assert!(
        read_server_frame(&mut json.as_slice(), version)
          .await
          .is_err()
      );
      if version != CONTRACT_V1_4_27 {
        let mut rejected = Vec::new();
        assert!(
          write_server_frame(&mut rejected, &delta, version)
            .await
            .is_err()
        );
        assert_eq!(rejected, Vec::<u8>::new());
        assert!(
          read_server_frame(&mut binary.as_slice(), version)
            .await
            .is_err()
        );
      }
    }
    for truncated in 5..=21 {
      assert!(
        decode(
          binary[4..truncated].to_vec(),
          CONTRACT_V1_4_27,
          HistoryCompression::None
        )
        .is_err()
      );
    }
    binary[21] = b'\n';
    assert!(
      read_server_frame(&mut binary.as_slice(), CONTRACT_V1_4_27)
        .await
        .is_err()
    );
  }

  #[tokio::test]
  async fn binary_output_layout_and_legacy_json_are_selected_by_contract() {
    let output = ServerMessage::Output {
      sequence_start: 0x0102_0304_0506_0708,
      sequence_end: 0x0102_0304_0506_070c,
      data: vec![0, 27, 128, 255],
    };
    let mut binary = Vec::new();
    let binary_size = write_sized_server_frame(&mut binary, &output, CONTRACT_V1_4_24)
      .await
      .unwrap();
    assert_eq!(binary_size, binary.len());
    assert_eq!(
      binary,
      [0, 0, 0, 13, 1, 1, 2, 3, 4, 5, 6, 7, 8, 0, 27, 128, 255]
    );
    assert_eq!(
      read_server_frame(&mut binary.as_slice(), CONTRACT_V1_4_24)
        .await
        .unwrap(),
      Some(output.clone())
    );
    assert!(matches!(
      read_server_frame(&mut binary.as_slice(), CONTRACT_V1_3_23).await,
      Err(CodecError::Json(_))
    ));

    let mut json = Vec::new();
    write_frame(&mut json, &output).await.unwrap();
    let mut legacy = Vec::new();
    let legacy_size = write_sized_server_frame(&mut legacy, &output, CONTRACT_V1_3_23)
      .await
      .unwrap();
    assert_eq!(legacy_size, legacy.len());
    assert_eq!(legacy, json);
    assert_eq!(
      read_sized_frame(&mut legacy.as_slice()).await.unwrap(),
      Some((output.clone(), legacy_size))
    );
    for version in [CONTRACT_V1_3_23, CONTRACT_V1_4_24] {
      assert_eq!(
        read_server_frame(&mut legacy.as_slice(), version)
          .await
          .unwrap(),
        Some(output.clone())
      );
    }
  }

  #[tokio::test]
  async fn binary_history_layout_supports_full_size_and_final_pages() {
    assert_eq!(history_page_bytes(CONTRACT_V1_3_23), 16_384);
    assert_eq!(history_page_bytes(CONTRACT_V1_4_24), 65_536);
    let page = ServerMessage::HistoryPage {
      snapshot_id: "é".into(),
      offset: 10,
      data: [0, 255].repeat(32_768),
      next_offset: Some(65_546),
    };
    let final_page = ServerMessage::HistoryPage {
      snapshot_id: "é".into(),
      offset: 65_546,
      data: Vec::new(),
      next_offset: None,
    };
    let mut bytes = Vec::new();
    let page_size = write_sized_server_frame(&mut bytes, &page, CONTRACT_V1_4_24)
      .await
      .unwrap();
    assert_eq!(page_size, bytes.len());
    assert_eq!(bytes.len(), 4 + 11 + 2 + 65_536);
    assert_eq!(
      bytes[..19],
      [
        0, 1, 0, 13, 2, 0, 0, 0, 0, 0, 0, 0, 10, 1, 2, 195, 169, 0, 255
      ]
    );
    write_server_frame(&mut bytes, &final_page, CONTRACT_V1_4_24)
      .await
      .unwrap();
    let mut reader = FrameReader::new(bytes.as_slice());
    assert_eq!(
      reader.read_server_frame(CONTRACT_V1_4_24).await.unwrap(),
      Some(page)
    );
    assert_eq!(
      reader.read_server_frame(CONTRACT_V1_4_24).await.unwrap(),
      Some(final_page)
    );
    assert_eq!(
      reader.read_server_frame(CONTRACT_V1_4_24).await.unwrap(),
      None
    );
  }

  #[tokio::test]
  async fn sized_archive_frame_counts_the_binary_tag_and_length_prefix() {
    let chunk = ServerMessage::ArchiveChunk {
      data: vec![0, 128, 255],
    };
    let mut encoded = Vec::new();
    let byte_count = write_sized_server_frame(&mut encoded, &chunk, CONTRACT_V1_4_25)
      .await
      .unwrap();
    assert_eq!(byte_count, encoded.len());
    assert_eq!(encoded, [0, 0, 0, 4, ARCHIVE_CHUNK_TAG, 0, 128, 255]);
  }

  #[test]
  fn malformed_binary_payloads_are_rejected() {
    let invalid_frames: &[&[u8]] = &[
      &[1, 0],
      &[1, 255, 255, 255, 255, 255, 255, 255, 255, 0],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 2, 1, b's'],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, b's'],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 255],
      &[2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, b's'],
      &[2, 255, 255, 255, 255, 255, 255, 255, 255, 0, 1, b's', 0],
    ];
    for payload in invalid_frames {
      assert!(matches!(
        decode(payload.to_vec(), CONTRACT_V1_4_24, HistoryCompression::None),
        Err(CodecError::InvalidBinaryFrame(_))
      ));
    }
    let mut oversized = vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, b's'];
    oversized.extend(vec![0; 65_537]);
    assert!(matches!(
      decode(oversized, CONTRACT_V1_4_24, HistoryCompression::None),
      Err(CodecError::InvalidBinaryFrame(_))
    ));
  }

  #[tokio::test]
  async fn binary_writer_rejects_inconsistent_ranges_before_writing() {
    let mut bytes = Vec::new();
    for message in [
      ServerMessage::Output {
        sequence_start: 5,
        sequence_end: 7,
        data: vec![1],
      },
      ServerMessage::HistoryPage {
        snapshot_id: "snap".into(),
        offset: 20,
        data: vec![0],
        next_offset: Some(22),
      },
      ServerMessage::HistoryPage {
        snapshot_id: "s".repeat(256),
        offset: 0,
        data: Vec::new(),
        next_offset: None,
      },
    ] {
      assert!(matches!(
        write_server_frame(&mut bytes, &message, CONTRACT_V1_4_24).await,
        Err(CodecError::InvalidBinaryFrame(_))
      ));
      assert_eq!(bytes, [] as [u8; 0]);
    }
  }

  #[tokio::test]
  async fn binary_reader_resumes_cancelled_header_and_body_then_reads_json() {
    let (mut writer, stream) = duplex(128);
    let mut reader = FrameReader::new(stream);
    let binary = [0, 0, 0, 10, 1, 0, 0, 0, 0, 0, 0, 0, 10, 255];
    for fragment in [&binary[..2], &binary[2..8]] {
      writer.write_all(fragment).await.unwrap();
      tokio::select! {
        biased;
        result = reader.read_server_frame(CONTRACT_V1_4_24) => {
          panic!("incomplete frame returned {result:?}");
        }
        () = std::future::ready(()) => {}
      }
    }
    writer.write_all(&binary[8..]).await.unwrap();
    let heartbeat = ServerMessage::HeartbeatAck {
      nonce: 35,
      session_history: None,
    };
    write_server_frame(&mut writer, &heartbeat, CONTRACT_V1_4_24)
      .await
      .unwrap();
    assert_eq!(
      reader.read_server_frame(CONTRACT_V1_4_24).await.unwrap(),
      Some(ServerMessage::Output {
        sequence_start: 10,
        sequence_end: 11,
        data: vec![255],
      })
    );
    assert_eq!(
      reader.read_server_frame(CONTRACT_V1_4_24).await.unwrap(),
      Some(heartbeat)
    );
  }

  #[tokio::test]
  async fn binary_reader_rejects_truncated_payload_and_oversized_length() {
    let truncated = [0, 0, 0, 11, 1, 0, 0, 0, 0, 0, 0, 0, 0, 255];
    assert!(matches!(
      read_server_frame(&mut truncated.as_slice(), CONTRACT_V1_4_24).await,
      Err(CodecError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof
    ));
    let oversized_length = u32::try_from(MAX_FRAME_SIZE + 1).unwrap().to_be_bytes();
    assert!(matches!(
      read_server_frame(&mut oversized_length.as_slice(), CONTRACT_V1_4_24).await,
      Err(CodecError::FrameTooLarge { .. })
    ));
  }
}
