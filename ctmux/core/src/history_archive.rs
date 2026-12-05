//! Final, read-only terminal transcripts shared by daemon, CLI and desktop.

use ctl_core::private_fs;
use ctmux_proto::{TerminalHistoryRow, TerminalSize, ViewLayout, validate_history_row};
use serde::{Deserialize, Serialize};
use std::{
  fs,
  io::{self, BufRead, BufReader, Read, Write},
  path::Path,
};

const VERSION: u16 = 1;
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
  pub info: ArchiveInfo,
  pub panes: Vec<ArchivePane>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveInfo {
  pub session_id: String,
  pub name: String,
  pub archived_at_ms: u64,
  pub layout: Option<ViewLayout>,
  pub host_key: Option<String>,
  pub reason: Option<String>,
  pub expires_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivePane {
  pub terminal_id: String,
  pub name: String,
  pub size: Option<TerminalSize>,
  pub cwd: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reason: Option<String>,
  #[serde(skip)]
  pub rows: Vec<TerminalHistoryRow>,
  pub history_gap: bool,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WriteRecord<'a> {
  Header {
    version: u16,
    info: &'a ArchiveInfo,
    panes: &'a [ArchivePane],
  },
  Line {
    pane: usize,
    row: &'a TerminalHistoryRow,
  },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ReadRecord {
  Header {
    version: u16,
    info: ArchiveInfo,
    panes: Vec<ArchivePane>,
  },
  Line {
    pane: usize,
    row: TerminalHistoryRow,
  },
}

// Deserialize the identifying fields while skipping the row value entirely.
#[derive(Deserialize)]
struct RecordIndex {
  #[serde(rename = "type")]
  kind: RecordKind,
  pane: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RecordKind {
  Header,
  Line,
}

/// Joins physical continuation rows into final logical lines, adjusting style offsets.
///
/// # Panics
/// Panics if the input forms a logical line with more than `u32::MAX` characters.
pub fn finalize_rows(
  rows: impl IntoIterator<Item = TerminalHistoryRow>,
) -> Vec<TerminalHistoryRow> {
  let mut finalized = Vec::new();
  let mut pending = None::<TerminalHistoryRow>;
  let mut characters = 0;
  for mut row in rows {
    if !row.wrapped {
      trim_unstyled_tail(&mut row);
    }
    let row_characters =
      u32::try_from(row.text.chars().count()).expect("terminal row fits style offsets");
    let wrapped = row.wrapped;
    row.wrapped = false;
    if let Some(line) = &mut pending {
      line.text.push_str(&row.text);
      for mut span in row.styles {
        span.start += characters;
        if let Some(last) = line.styles.last_mut()
          && last.start + last.length == span.start
          && last.style == span.style
        {
          last.length += span.length;
        } else {
          line.styles.push(span);
        }
      }
    } else {
      pending = Some(row);
    }
    characters = characters
      .checked_add(row_characters)
      .expect("terminal line fits style offsets");
    if !wrapped && let Some(line) = pending.take() {
      finalized.push(line);
      characters = 0;
    }
  }
  finalized.extend(pending);
  finalized
}

fn trim_unstyled_tail(row: &mut TerminalHistoryRow) {
  let trimmed = row.text.trim_end_matches(' ');
  let Some(span) = row.styles.last() else {
    row.text.truncate(trimmed.len());
    return;
  };
  let styled_end = (span.start + span.length) as usize;
  let styled_padding = styled_end.saturating_sub(trimmed.chars().count());
  let styled_byte_end = (trimmed.len() + styled_padding).min(row.text.len());
  row.text.truncate(styled_byte_end);
}

fn invalid(message: &'static str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

fn validate_line(row: &TerminalHistoryRow) -> io::Result<()> {
  if row.wrapped {
    return Err(invalid("archive contains a physical continuation"));
  }
  validate_history_row(row)
}

/// Writes a zstd-compressed, versioned JSONL transcript.
/// # Errors
/// Rejects invalid or oversized records and propagates writer errors.
pub fn write_archive<W: Write>(writer: W, archive: &Archive) -> io::Result<W> {
  let mut encoder = zstd::stream::Encoder::new(writer, 3)?;
  encoder.include_checksum(true)?;
  let mut record = Vec::new();
  let mut remaining = MAX_ARCHIVE_BYTES;
  let mut append = |value: WriteRecord<'_>| {
    record.clear();
    serde_json::to_writer(&mut record, &value)?;
    record.push(b'\n');
    remaining = remaining
      .checked_sub(record.len())
      .filter(|_| record.len() <= MAX_RECORD_BYTES)
      .ok_or_else(|| invalid("archive exceeds its size limit"))?;
    encoder.write_all(&record)
  };
  append(WriteRecord::Header {
    version: VERSION,
    info: &archive.info,
    panes: &archive.panes,
  })?;
  for (pane, transcript) in archive.panes.iter().enumerate() {
    for row in &transcript.rows {
      validate_line(row)?;
      append(WriteRecord::Line { pane, row })?;
    }
  }
  encoder.finish()
}

/// Reads and validates a final compressed transcript.
/// # Errors
/// Rejects unsupported, incomplete, invalid, or oversized archives.
pub fn read_archive<R: Read>(reader: R) -> io::Result<Archive> {
  let mut records = compressed_records(reader)?;
  let (info, mut panes) = records.header()?;
  let mut previous_pane = 0;
  while let Some(record) = records.next()? {
    let (pane, row) = decode_line(record)?;
    check_pane(pane, previous_pane, panes.len())?;
    panes[pane].rows.push(row);
    previous_pane = pane;
  }
  Ok(Archive { info, panes })
}

pub struct ArchivePanePage {
  pub rows: Vec<TerminalHistoryRow>,
  pub next_offset: Option<u64>,
  pub history_gap: bool,
}

/// Reads one page from a persisted pane. Unselected rows are skipped without
/// constructing them, and decoding stops after discovering the next page.
///
/// # Errors
/// Rejects an invalid header, visited record, zero page size, or unknown offset.
pub fn read_pane_page<R: Read>(
  reader: R,
  terminal_id: &str,
  offset: u64,
  page_rows: usize,
  page_bytes: usize,
) -> io::Result<Option<ArchivePanePage>> {
  if page_rows == 0 || page_bytes == 0 {
    return Err(invalid("archive page size must be positive"));
  }
  let mut records = compressed_records(reader)?;
  let (_, panes) = records.header()?;
  let Some(selected) = panes
    .iter()
    .position(|pane| pane.terminal_id == terminal_id)
  else {
    return Ok(None);
  };
  let mut output = ArchivePanePage {
    rows: Vec::new(),
    next_offset: None,
    history_gap: panes[selected].history_gap,
  };
  let mut previous_pane = 0;
  let mut position = 0;
  let mut page_size = 0_usize;
  while let Some(record) = records.next()? {
    let RecordIndex {
      kind: RecordKind::Line,
      pane: Some(pane),
    } = serde_json::from_slice(record)?
    else {
      return Err(invalid("archive has an unexpected record"));
    };
    check_pane(pane, previous_pane, panes.len())?;
    previous_pane = pane;
    if pane < selected {
      continue;
    }
    if pane > selected {
      break;
    }
    if position >= offset {
      if output.rows.len() == page_rows
        || (!output.rows.is_empty() && page_size.saturating_add(record.len()) > page_bytes)
      {
        output.next_offset = Some(position);
        break;
      }
      let (_, row) = decode_line(record)?;
      output.rows.push(row);
      page_size = page_size.saturating_add(record.len());
    }
    position += 1;
  }
  if position < offset {
    return Err(invalid("invalid archive offset"));
  }
  Ok(Some(output))
}

struct CompressedRecords<R> {
  reader: R,
  record: Vec<u8>,
  remaining: usize,
}

fn compressed_records<R: Read>(reader: R) -> io::Result<CompressedRecords<impl BufRead>> {
  let mut decoder = zstd::stream::Decoder::new(reader)?;
  decoder.window_log_max(23)?;
  Ok(CompressedRecords {
    reader: BufReader::new(decoder),
    record: Vec::new(),
    remaining: MAX_ARCHIVE_BYTES,
  })
}

impl<R: BufRead> CompressedRecords<R> {
  fn next(&mut self) -> io::Result<Option<&[u8]>> {
    self.record.clear();
    let size = (&mut self.reader)
      .take((MAX_RECORD_BYTES + 1) as u64)
      .read_until(b'\n', &mut self.record)?;
    if size == 0 {
      return Ok(None);
    }
    self.remaining = self
      .remaining
      .checked_sub(size)
      .filter(|_| size <= MAX_RECORD_BYTES)
      .ok_or_else(|| invalid("archive exceeds its size limit"))?;
    if self.record.last() != Some(&b'\n') {
      return Err(invalid("archive has an incomplete record"));
    }
    Ok(Some(&self.record))
  }

  fn header(&mut self) -> io::Result<(ArchiveInfo, Vec<ArchivePane>)> {
    let missing = || invalid("archive has a missing or unsupported header");
    let record = self.next()?.ok_or_else(missing)?;
    match serde_json::from_slice::<ReadRecord>(record)? {
      ReadRecord::Header {
        version: VERSION,
        info,
        panes,
      } => Ok((info, panes)),
      _ => Err(missing()),
    }
  }
}

fn decode_line(record: &[u8]) -> io::Result<(usize, TerminalHistoryRow)> {
  let ReadRecord::Line { pane, row } = serde_json::from_slice::<ReadRecord>(record)? else {
    return Err(invalid("archive has an unexpected header"));
  };
  validate_line(&row)?;
  Ok((pane, row))
}

fn check_pane(pane: usize, previous: usize, count: usize) -> io::Result<()> {
  if pane < previous {
    return Err(invalid("archive lines are out of pane order"));
  }
  if pane >= count {
    return Err(invalid("archive line refers to an unknown pane"));
  }
  Ok(())
}

/// Atomically publishes a private compressed archive in an existing directory.
/// # Errors
/// Returns serialization, validation, or filesystem errors.
pub fn save_archive(path: &Path, archive: &Archive) -> io::Result<()> {
  let parent = path
    .parent()
    .filter(|parent| !parent.as_os_str().is_empty())
    .ok_or_else(|| invalid("archive path is missing its directory"))?;
  let temporary = parent.join(format!(".archive-{}", uuid::Uuid::new_v4()));
  let file = private_fs::options()
    .write(true)
    .create_new(true)
    .open(&temporary)?;
  let result = (|| {
    let mut file = write_archive(file, archive)?;
    file.flush()?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    private_fs::sync_directory(parent)
  })();
  if result.is_err() {
    let _ = fs::remove_file(temporary);
  }
  result
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{TerminalHistoryStyleSpan, TerminalStyle};

  #[test]
  fn compressed_archive_contains_final_styled_lines() -> io::Result<()> {
    let rows = finalize_rows([
      TerminalHistoryRow {
        text: "界a".into(),
        wrapped: true,
        styles: Vec::new(),
      },
      TerminalHistoryRow {
        text: "b".into(),
        wrapped: false,
        styles: vec![TerminalHistoryStyleSpan {
          start: 0,
          length: 1,
          style: TerminalStyle {
            bold: true,
            ..TerminalStyle::default()
          },
        }],
      },
    ]);
    assert_eq!(rows[0].text, "界ab");
    assert_eq!(rows[0].styles[0].start, 2);
    let archive = Archive {
      info: ArchiveInfo {
        session_id: "session".into(),
        name: "shell".into(),
        archived_at_ms: 0,
        layout: None,
        host_key: None,
        reason: None,
        expires_at_ms: None,
      },
      panes: vec![ArchivePane {
        terminal_id: "pane".into(),
        name: "shell".into(),
        size: None,
        cwd: None,
        reason: None,
        rows,
        history_gap: false,
      }],
    };
    let compressed = write_archive(Vec::new(), &archive)?;
    assert_eq!(read_archive(compressed.as_slice())?, archive);
    let decoded = zstd::stream::decode_all(compressed.as_slice())?;
    assert_eq!(decoded.split_inclusive(|&byte| byte == b'\n').count(), 2);
    assert!(
      !decoded
        .windows(b"replace".len())
        .any(|slice| slice == b"replace")
    );
    Ok(())
  }

  #[test]
  fn compressed_pane_pages_skip_other_transcripts_and_stop_at_the_next_page() -> io::Result<()> {
    let archive = Archive {
      info: ArchiveInfo {
        session_id: "session".into(),
        name: "shell".into(),
        archived_at_ms: 0,
        layout: None,
        host_key: None,
        reason: None,
        expires_at_ms: None,
      },
      panes: ["earlier", "selected", "later"]
        .into_iter()
        .map(|id| ArchivePane {
          terminal_id: id.into(),
          name: id.into(),
          size: None,
          cwd: None,
          reason: None,
          rows: Vec::new(),
          history_gap: id == "selected",
        })
        .collect(),
    };
    let mut jsonl = serde_json::to_vec(&WriteRecord::Header {
      version: VERSION,
      info: &archive.info,
      panes: &archive.panes,
    })?;
    // The other panes deliberately contain an invalid row value. A paged reader
    // skips their contents, while a full archive read still rejects the record.
    jsonl.extend_from_slice(
      concat!(
        "\n",
        r#"{"type":"line","pane":0,"row":null}"#,
        "\n",
        r#"{"type":"line","pane":1,"row":{"text":"first","wrapped":false}}"#,
        "\n",
        r#"{"type":"line","pane":1,"row":{"text":"second","wrapped":false}}"#,
        "\n",
        r#"{"type":"line","pane":2,"row":null}"#,
        "\n",
      )
      .as_bytes(),
    );
    let compressed = zstd::stream::encode_all(jsonl.as_slice(), 3)?;
    assert!(read_archive(compressed.as_slice()).is_err());
    let first = read_pane_page(compressed.as_slice(), "selected", 0, 1, 128)?.unwrap();
    assert!(first.history_gap);
    assert_eq!(first.rows[0].text, "first");
    assert_eq!(first.next_offset, Some(1));
    let second = read_pane_page(compressed.as_slice(), "selected", 1, 1, 128)?.unwrap();
    assert_eq!(second.rows[0].text, "second");
    assert_eq!(second.next_offset, None);
    assert!(read_pane_page(compressed.as_slice(), "selected", 3, 1, 128).is_err());
    Ok(())
  }
}
