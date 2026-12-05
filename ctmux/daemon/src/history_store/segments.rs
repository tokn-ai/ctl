use super::*;

use std::io::{BufRead as _, BufReader, BufWriter, Read as _, Seek as _, SeekFrom};

#[derive(Clone, Copy)]
pub(super) enum Segment {
  Rows(u64),
  Tail(u64),
}

#[derive(Clone, Copy)]
pub(super) struct StableSegments {
  pub active: u64,
  pub active_end: u64,
  pub prior_end: u64,
}

struct StablePublish {
  segments: StableSegments,
  bytes_written: u64,
  last_event: Option<u64>,
  dropped_history: bool,
}

#[derive(Serialize)]
struct TailRows<T> {
  version: u32,
  revision: u64,
  first_row: u64,
  truncated: bool,
  retained_prefix_omitted: bool,
  rows: T,
}

impl HistoryStore {
  /// Publish JSONL bytes before advancing the committed lengths or dropping
  /// corresponding live events. A retry removes any uncommitted file suffix.
  pub(crate) fn compact(&self) -> io::Result<()> {
    let mut connection = self.connection()?;
    let mut transaction = connection
      .transaction_with_behavior(TransactionBehavior::Immediate)
      .map_err(io::Error::other)?;
    let panes = changed_panes(&transaction)?;
    let mut first_error = None;
    let mut published = false;
    for id in &panes {
      let savepoint = transaction.savepoint().map_err(io::Error::other)?;
      match self.compact_pane(&savepoint, id) {
        Ok(()) => {
          savepoint.commit().map_err(io::Error::other)?;
          published = true;
        }
        Err(error) => {
          savepoint.finish().map_err(io::Error::other)?;
          first_error.get_or_insert(error);
        }
      }
    }
    if published {
      private_fs::sync_directory(&self.directory)?;
    }
    transaction.commit().map_err(io::Error::other)?;
    let prune = self
      .prune(&mut connection)
      .and_then(|()| reclaim_pages(&connection));
    first_error.map_or(prune, Err)
  }

  fn compact_pane(&self, connection: &Connection, id: &str) -> io::Result<()> {
    let mut pane = load_pane(connection, id)?.ok_or_else(|| invalid("missing history pane"))?;
    let stable = self.append_stable(connection, &pane)?;
    if stable.dropped_history && !pane.truncated {
      pane.truncated = true;
      pane.revision += 1;
    }
    let (tail_segment, tail_end) = self.append_tail(connection, &pane)?;
    let pending_bytes = pane
      .pending_bytes
      .checked_sub(stable.bytes_written)
      .ok_or_else(|| invalid("history event size does not match its rows"))?;
    connection
      .prepare_cached(
        "UPDATE panes SET stable_segment = ?1, stable_end = ?2, prior_stable_end = ?3,
       tail_segment = ?4, tail_end = ?5, revision = ?6, published_revision = ?6,
       truncated = ?7, pending_bytes = ?8 WHERE pane_id = ?9",
      )
      .map_err(io::Error::other)?
      .execute(rusqlite::params![
        write_counter(stable.segments.active)?,
        write_counter(stable.segments.active_end)?,
        write_counter(stable.segments.prior_end)?,
        write_counter(tail_segment)?,
        write_counter(tail_end)?,
        write_counter(pane.revision)?,
        pane.truncated,
        write_counter(pending_bytes)?,
        id,
      ])
      .map_err(io::Error::other)?;
    if let Some(last) = stable.last_event {
      delete_events(connection, &pane.key.to_string(), last)?;
    }
    Ok(())
  }

  /// Stream one committed archive view, including finalized rows waiting to be
  /// compacted and the current replaceable suffix. A caller reading multiple
  /// panes can hold its workspace save lock across visits.
  pub(crate) fn visit_pane(
    &self,
    session_id: &str,
    pane_id: &str,
    mut visit: impl FnMut(&TerminalHistoryRow) -> io::Result<()>,
  ) -> io::Result<Option<bool>> {
    let mut connection = self.connection()?;
    let transaction = connection
      .transaction_with_behavior(TransactionBehavior::Immediate)
      .map_err(io::Error::other)?;
    let Some(pane) = load_pane(&transaction, pane_id)? else {
      return Ok(None);
    };
    if pane.session_id != session_id {
      return Ok(None);
    }
    let mut pending = None::<TerminalHistoryRow>;
    let mut visit_rows = |mut rows: Rows, contiguous: bool| -> io::Result<()> {
      if let Some(mut previous) = pending.take() {
        // A wrapped fragment cannot continue across discarded row positions.
        previous.wrapped &= contiguous;
        visit(&previous)?;
      }
      pending = rows.pop();
      for row in &rows {
        visit(row)?;
      }
      Ok(())
    };
    let mut next_row = 0;
    let mut visit_frame = |frame: StableRows<Rows>| -> io::Result<()> {
      let end = frame_end(&frame)?;
      if frame.first_row < next_row
        || end > pane.next_row
        || (!pane.truncated && frame.first_row != next_row)
      {
        return Err(invalid("history rows are out of order or incomplete"));
      }
      visit_rows(frame.rows, frame.first_row == next_row)?;
      next_row = end;
      Ok(())
    };

    for (index, end) in [
      (pane.stable.active - 1, pane.stable.prior_end),
      (pane.stable.active, pane.stable.active_end),
    ] {
      if end == 0 {
        continue;
      }
      let file = open_segment(&self.path(pane.key, Segment::Rows(index)), false)?;
      if file.metadata()?.len() < end {
        return Err(invalid("history file is shorter than its committed length"));
      }
      let mut input = BufReader::new(file.take(end));
      let mut line = Vec::new();
      loop {
        line.clear();
        let count = (&mut input)
          .take(MAX_FRAME_BYTES as u64 + 1)
          .read_until(b'\n', &mut line)?;
        if count == 0 {
          break;
        }
        if line.pop() != Some(b'\n') {
          return Err(invalid(
            "history JSONL has an incomplete or oversized record",
          ));
        }
        visit_frame(decode_stable(&line)?)?;
      }
    }
    visit_events(&transaction, pane.key, |frame, _| {
      visit_frame(frame)?;
      Ok(true)
    })?;
    if !pane.truncated && next_row != pane.next_row {
      return Err(invalid("history rows do not reach the saved window"));
    }
    visit_rows(
      decode_rows(&pane.retained)?,
      next_row == pane.next_row && !pane.retained_prefix_omitted,
    )?;
    if let Some(row) = pending {
      visit(&row)?;
    }
    transaction.commit().map_err(io::Error::other)?;
    Ok(Some(pane.truncated || pane.retained_prefix_omitted))
  }

  fn append_stable(&self, connection: &Connection, pane: &Pane) -> io::Result<StablePublish> {
    let mut output = None;
    let mut published = StablePublish {
      segments: pane.stable,
      bytes_written: 0,
      last_event: None,
      dropped_history: false,
    };
    let mut last_row_end = 0;
    visit_events(connection, pane.key, |frame, bytes| {
      let end = frame_end(&frame)?;
      if frame.first_row < last_row_end || end > pane.next_row {
        return Err(invalid(
          "history events are out of order or outside the saved window",
        ));
      }
      last_row_end = end;
      let stable = &mut published.segments;
      if stable.active_end + bytes.len() as u64 + 1 > self.max_segment_bytes {
        if stable.active != pane.stable.active {
          return Ok(false);
        }
        if let Some(file) = output.take() {
          sync_output(file)?;
        } else {
          let file = open_segment(&self.path(pane.key, Segment::Rows(stable.active)), false)?;
          if file.metadata()?.len() < stable.active_end {
            return Err(invalid("history file is shorter than its committed length"));
          }
        }
        if stable.prior_end != 0 {
          retire(connection, pane.key, Segment::Rows(stable.active - 1))?;
          published.dropped_history = true;
        }
        stable.active += 1;
        stable.prior_end = stable.active_end;
        stable.active_end = 0;
      }
      if output.is_none() {
        output = Some(BufWriter::new(open_append(
          &self.path(pane.key, Segment::Rows(stable.active)),
          stable.active_end,
        )?));
      }
      let writer = output
        .as_mut()
        .ok_or_else(|| invalid("missing history output"))?;
      stable.active_end = write_frame(writer, bytes, stable.active_end)?;
      published.bytes_written += bytes.len() as u64;
      published.last_event = Some(frame.first_row);
      Ok(true)
    })?;
    if let Some(file) = output {
      sync_output(file)?;
    }
    Ok(published)
  }

  fn append_tail(&self, connection: &Connection, pane: &Pane) -> io::Result<(u64, u64)> {
    if pane.published_revision == pane.revision {
      return Ok((pane.tail_segment, pane.tail_end));
    }
    let rows = decode_rows(&pane.retained)?;
    let revision = encode(
      &TailRows {
        version: STORE_VERSION,
        revision: pane.revision,
        first_row: pane.next_row,
        truncated: pane.truncated,
        retained_prefix_omitted: pane.retained_prefix_omitted,
        rows,
      },
      MAX_FRAME_BYTES,
    )?;
    let (segment, offset) = if pane.tail_end + revision.len() as u64 + 1 > self.max_segment_bytes {
      retire(connection, pane.key, Segment::Tail(pane.tail_segment))?;
      (
        pane
          .tail_segment
          .checked_add(1)
          .ok_or_else(|| invalid("invalid history segment"))?,
        0,
      )
    } else {
      (pane.tail_segment, pane.tail_end)
    };
    let mut file = open_append(&self.path(pane.key, Segment::Tail(segment)), offset)?;
    let end = write_frame(&mut file, &revision, offset)?;
    file.sync_all()?;
    Ok((segment, end))
  }

  fn prune(&self, connection: &mut Connection) -> io::Result<()> {
    let transaction = connection
      .transaction_with_behavior(TransactionBehavior::Immediate)
      .map_err(io::Error::other)?;
    let had_retired = {
      let mut statement = transaction
        .prepare_cached("SELECT log_key, segment, tail FROM retired")
        .map_err(io::Error::other)?;
      let mut rows = statement.query([]).map_err(io::Error::other)?;
      let mut had_retired = false;
      while let Some(row) = rows.next().map_err(io::Error::other)? {
        let key: String = row.get(0).map_err(io::Error::other)?;
        let key = Uuid::parse_str(&key).map_err(|_| invalid("invalid retired history log key"))?;
        let segment = read_counter(row, 1)?;
        let tail: bool = row.get(2).map_err(io::Error::other)?;
        let segment = if tail {
          Segment::Tail(segment)
        } else {
          Segment::Rows(segment)
        };
        had_retired = true;
        match fs::remove_file(self.path(key, segment)) {
          Ok(()) => {}
          Err(error) if error.kind() == io::ErrorKind::NotFound => {}
          Err(error) => return Err(error),
        }
      }
      had_retired
    };
    if had_retired {
      private_fs::sync_directory(&self.directory)?;
    }
    transaction
      .execute("DELETE FROM retired", [])
      .map_err(io::Error::other)?;
    transaction.commit().map_err(io::Error::other)
  }

  fn path(&self, key: Uuid, segment: Segment) -> PathBuf {
    self.directory.join(match segment {
      Segment::Rows(segment) => format!("{key}.{segment}.rows.jsonl"),
      Segment::Tail(segment) => format!("{key}.{segment}.tail.jsonl"),
    })
  }
}

pub(super) fn retire(connection: &Connection, key: Uuid, segment: Segment) -> io::Result<()> {
  let (index, tail) = match segment {
    Segment::Rows(index) => (index, false),
    Segment::Tail(index) => (index, true),
  };
  connection
    .prepare_cached("INSERT OR IGNORE INTO retired (log_key, segment, tail) VALUES (?1, ?2, ?3)")
    .map_err(io::Error::other)?
    .execute(rusqlite::params![
      key.to_string(),
      write_counter(index)?,
      tail
    ])
    .map_err(io::Error::other)?;
  Ok(())
}

pub(super) fn delete_events(connection: &Connection, key: &str, last: u64) -> io::Result<()> {
  connection
    .prepare_cached("DELETE FROM events WHERE log_key = ?1 AND first_row <= ?2")
    .map_err(io::Error::other)?
    .execute(rusqlite::params![key, write_counter(last)?])
    .map_err(io::Error::other)?;
  Ok(())
}

fn changed_panes(transaction: &Transaction<'_>) -> io::Result<Vec<String>> {
  let mut statement = transaction.prepare_cached(
    "SELECT pane_id FROM panes
     WHERE revision != published_revision OR EXISTS (SELECT 1 FROM events WHERE log_key = panes.log_key)
     ORDER BY pane_id",
  ).map_err(io::Error::other)?;
  let rows = statement
    .query_map([], |row| row.get(0))
    .map_err(io::Error::other)?;
  rows
    .collect::<rusqlite::Result<_>>()
    .map_err(io::Error::other)
}

fn visit_events(
  connection: &Connection,
  key: Uuid,
  mut visit: impl FnMut(StableRows<Rows>, &[u8]) -> io::Result<bool>,
) -> io::Result<()> {
  let mut statement = connection
    .prepare_cached("SELECT first_row, payload FROM events WHERE log_key = ?1 ORDER BY first_row")
    .map_err(io::Error::other)?;
  let mut rows = statement
    .query([key.to_string()])
    .map_err(io::Error::other)?;
  while let Some(row) = rows.next().map_err(io::Error::other)? {
    let first_row = read_counter(row, 0)?;
    let payload = row
      .get_ref(1)
      .map_err(io::Error::other)?
      .as_blob()
      .map_err(io::Error::other)?;
    let frame = decode_stable(payload)?;
    if frame.first_row != first_row {
      return Err(invalid("history event index does not match its rows"));
    }
    if !visit(frame, payload)? {
      break;
    }
  }
  Ok(())
}

fn sync_output(mut output: BufWriter<File>) -> io::Result<()> {
  output.flush()?;
  output.get_ref().sync_all()
}

fn reclaim_pages(connection: &Connection) -> io::Result<()> {
  let mut statement = connection
    .prepare_cached("PRAGMA incremental_vacuum(1024)")
    .map_err(io::Error::other)?;
  let mut rows = statement.query([]).map_err(io::Error::other)?;
  while rows.next().map_err(io::Error::other)?.is_some() {}
  Ok(())
}

fn decode_stable(bytes: &[u8]) -> io::Result<StableRows<Rows>> {
  if bytes.len() > MAX_FRAME_BYTES {
    return Err(invalid("history record exceeds its size limit"));
  }
  if bytes.contains(&b'\n') || bytes.contains(&b'\r') {
    return Err(invalid("history record spans multiple lines"));
  }
  let frame: StableRows<Rows> = serde_json::from_slice(bytes)?;
  if frame.version != STORE_VERSION || frame.rows.is_empty() {
    return Err(invalid("invalid history record"));
  }
  check_rows(&frame.rows)?;
  Ok(frame)
}

fn frame_end(frame: &StableRows<Rows>) -> io::Result<u64> {
  frame
    .first_row
    .checked_add(frame.rows.len() as u64)
    .ok_or_else(|| invalid("history row range exceeds its limit"))
}

fn open_append(path: &Path, offset: u64) -> io::Result<File> {
  let mut file = open_segment(path, true)?;
  let length = file.metadata()?.len();
  if length < offset {
    return Err(invalid("history file is shorter than its committed length"));
  }
  if length > offset {
    file.set_len(offset)?;
  }
  file.seek(SeekFrom::Start(offset))?;
  Ok(file)
}

fn write_frame(writer: &mut impl io::Write, bytes: &[u8], offset: u64) -> io::Result<u64> {
  let end = offset
    .checked_add(bytes.len() as u64 + 1)
    .ok_or_else(|| invalid("history file offset exceeds its limit"))?;
  writer.write_all(bytes)?;
  writer.write_all(b"\n")?;
  Ok(end)
}
