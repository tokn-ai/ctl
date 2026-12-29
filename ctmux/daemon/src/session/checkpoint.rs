//! Private runtime state for one terminal at a committed output boundary.
//! The live AVT state is authoritative. Frozen delivery checkpoints are
//! retained separately so reconnects still see the same replay boundaries.

use super::{
  GeometryCheckpoint, PhysicalHistory, TERMINAL_HISTORY_CAPACITY_BYTES,
  TERMINAL_SCROLLBACK_MAX_CELLS, TerminalHistory, TerminalState, durable_history::DurableHistory,
  retained_history_suffix, terminal_scrollback_rows,
};
use ctmux_core::{
  ObserverStateError, OutputJournal, OutputJournalState, OutputJournalStateError,
  alternate_screen::{AlternateScreenState, AlternateScreenTracker},
  mouse::{TerminalInputModes, TerminalInputModesState},
};
use ctmux_proto::{
  ShellState, TerminalCheckpoint, TerminalHistoryRow, TerminalHistorySnapshot, TerminalSize,
  validate_history_row,
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, io, sync::Arc};
#[cfg(unix)]
use std::{io::Write, iter};
use thiserror::Error;

#[cfg(test)]
mod tests;

const VERSION: u32 = 1;
#[cfg(unix)]
const COMPACT_LENGTH_BYTES: usize = size_of::<u32>();

#[derive(Clone, Copy)]
pub(super) struct CheckpointLimits {
  pub(super) max_encoded_bytes: usize,
  pub(super) max_journal_bytes: usize,
  pub(super) vt: avt::StateLimits,
}

#[derive(Debug, Error)]
pub(super) enum CheckpointError {
  #[error("terminal checkpoint exceeds its {0}-byte limit")]
  EncodedLimit(usize),
  #[cfg(unix)]
  #[error("terminal checkpoint content encoding: {0}")]
  CompactEncoding(#[from] io::Error),
  #[error("unsupported terminal checkpoint version {0}")]
  Version(u32),
  #[error("invalid terminal checkpoint: {0}")]
  Invalid(&'static str),
  #[error("terminal checkpoint encoding: {0}")]
  Encoding(#[from] serde_json::Error),
  #[error(transparent)]
  Emulator(#[from] avt::StateError),
  #[error(transparent)]
  Observer(#[from] ObserverStateError),
  #[error(transparent)]
  Journal(#[from] OutputJournalStateError),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTerminal {
  version: u32,
  vt: avt::VtState,
  input_modes: TerminalInputModesState,
  history_control_parser: avt::parser::ParserState,
  #[serde(
    default,
    skip_serializing_if = "super::program_status::Observer::is_empty"
  )]
  program_status: super::program_status::Observer,
  history_clear_pending: bool,
  history_alternate_screen: bool,
  primary_reflow_pending: bool,
  primary_history_rows: Vec<TerminalHistoryRow>,
  history: TerminalHistory,
  #[serde(default, skip_serializing_if = "DurableHistory::is_empty")]
  durable_history: DurableHistory,
  pending_input: Vec<u8>,
  journal: OutputJournalState,
  delivery: SavedProjection,
  last_replacement: Option<SavedProjection>,
  shell_state: ShellState,
  native_cwd: Option<String>,
  reported_cwd: Option<String>,
  alternate_screen: AlternateScreenState,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedProjection {
  checkpoint: TerminalCheckpoint,
  keyboard_prefix_bytes: usize,
  history: TerminalHistorySnapshot,
  rows: Vec<TerminalHistoryRow>,
  geometry_revision: u64,
}

impl TerminalState {
  /// Export only after the caller has reached a committed terminal-state cut.
  /// The encoded bytes can contain unredacted output and shell state.
  pub(super) fn encode_runtime_checkpoint(
    &self,
    max_encoded_bytes: usize,
  ) -> Result<Vec<u8>, CheckpointError> {
    let mut output = BoundedBuffer::new(max_encoded_bytes);
    let encoded = serde_json::to_writer(&mut output, &SavedTerminal::capture(self));
    if output.exceeded {
      return Err(CheckpointError::EncodedLimit(max_encoded_bytes));
    }
    encoded?;
    Ok(output.bytes)
  }

  /// Decode a complete private checkpoint before making it visible to workers.
  pub(super) fn decode_runtime_checkpoint(
    bytes: &[u8],
    limits: CheckpointLimits,
  ) -> Result<Self, CheckpointError> {
    if bytes.len() > limits.max_encoded_bytes {
      return Err(CheckpointError::EncodedLimit(limits.max_encoded_bytes));
    }
    let saved: SavedTerminal = serde_json::from_slice(bytes)?;
    saved.restore(limits)
  }

  #[cfg(unix)]
  pub(super) fn encode_compact_runtime_checkpoint(
    &self,
    limits: CheckpointLimits,
  ) -> Result<Vec<u8>, CheckpointError> {
    let mut saved = SavedTerminal::capture(self);
    let mut output = BoundedBuffer::new(limits.max_encoded_bytes);
    let result = (|| -> Result<usize, CheckpointError> {
      // The length separates the raw content from the JSON metadata, which
      // supplies the geometry and field counts for decoding that content.
      output.write_all(&[0; COMPACT_LENGTH_BYTES])?;
      saved.write_compact_content(&mut output)?;
      let content_end = output.bytes.len();
      let length = compact_length(content_end - COMPACT_LENGTH_BYTES)?;
      output.bytes[..COMPACT_LENGTH_BYTES].copy_from_slice(&length);
      serde_json::to_writer(&mut output, &saved)?;
      Ok(content_end)
    })();
    if output.exceeded {
      return Err(CheckpointError::EncodedLimit(limits.max_encoded_bytes));
    }
    let content_end = result?;
    // Use the successor's content decoder and semantic limits before exec.
    // The metadata is still available in its typed form here.
    saved.read_compact_content(&output.bytes[COMPACT_LENGTH_BYTES..content_end], limits)?;
    saved.restore(limits)?;
    Ok(output.bytes)
  }

  #[cfg(unix)]
  pub(super) fn decode_compact_runtime_checkpoint(
    mut bytes: &[u8],
    limits: CheckpointLimits,
  ) -> Result<Self, CheckpointError> {
    if bytes.len() > limits.max_encoded_bytes {
      return Err(CheckpointError::EncodedLimit(limits.max_encoded_bytes));
    }
    let content = take_compact_bytes(&mut bytes)?;
    let mut saved: SavedTerminal = serde_json::from_slice(bytes)?;
    saved.read_compact_content(content, limits)?;
    saved.restore(limits)
  }
}

impl SavedTerminal {
  #[cfg(unix)]
  fn write_compact_content(&mut self, mut output: impl Write) -> Result<(), CheckpointError> {
    self.vt.write_compact_buffers(&mut output)?;
    self
      .compact_fields()
      .try_for_each(|field| field.write(&mut output))?;
    self.journal.write_compact_data(&mut output)?;
    Ok(())
  }

  #[cfg(unix)]
  fn read_compact_content(
    &mut self,
    mut content: &[u8],
    limits: CheckpointLimits,
  ) -> Result<(), CheckpointError> {
    self.vt.read_compact_buffers(&mut content, &limits.vt)?;
    self
      .compact_fields()
      .try_for_each(|field| field.read(&mut content))?;
    self
      .journal
      .read_compact_data(&mut content, limits.max_journal_bytes.max(1))?;
    if !content.is_empty() {
      return Err(CheckpointError::Invalid("trailing compact content"));
    }
    Ok(())
  }

  #[cfg(unix)]
  fn compact_fields(&mut self) -> impl Iterator<Item = CompactField<'_>> {
    self
      .history
      .lines
      .iter_mut()
      .map(CompactField::Text)
      .chain(
        self
          .primary_history_rows
          .iter_mut()
          .chain(self.durable_history.pending.iter_mut())
          .map(|row| CompactField::Text(&mut row.text)),
      )
      .chain(iter::once(CompactField::Bytes(&mut self.pending_input)))
      .chain(self.delivery.compact_fields())
      .chain(
        self
          .last_replacement
          .iter_mut()
          .flat_map(SavedProjection::compact_fields),
      )
  }

  fn capture(state: &TerminalState) -> Self {
    Self {
      version: VERSION,
      vt: state.terminal.export_state(),
      input_modes: state.input_modes.export_state(),
      history_control_parser: state.history_control_parser.export_state(),
      program_status: state.program_status.clone(),
      history_clear_pending: state.history_clear_pending,
      history_alternate_screen: state.history_alternate_screen,
      primary_reflow_pending: state.primary_reflow_pending,
      primary_history_rows: state.primary_history_rows.to_vec(),
      history: state.history.clone(),
      durable_history: state.durable_history.clone(),
      pending_input: state.pending_input.clone(),
      journal: state.journal.export_state(),
      delivery: SavedProjection::capture(state.delivery_checkpoint()),
      last_replacement: state
        .last_geometry_checkpoint
        .clone()
        .map(SavedProjection::capture),
      shell_state: state.shell_state.clone(),
      native_cwd: state.native_cwd.clone(),
      reported_cwd: state.reported_cwd.clone(),
      alternate_screen: state.alternate_screen.export_state(),
    }
  }

  fn restore(mut self, limits: CheckpointLimits) -> Result<TerminalState, CheckpointError> {
    if self.version != VERSION {
      return Err(CheckpointError::Version(self.version));
    }
    if !self.durable_history.validate() {
      return Err(CheckpointError::Invalid("invalid durable history frontier"));
    }
    let journal = OutputJournal::from_state(self.journal, limits.max_journal_bytes.max(1))?;
    let current_size = self.delivery.checkpoint.terminal_size.clone();
    let terminal = avt::Vt::from_state_with_limits(self.vt, limits.vt)?;
    if terminal.size()
      != (
        usize::from(current_size.columns),
        usize::from(current_size.rows),
      )
    {
      return Err(CheckpointError::Invalid(
        "current geometry differs from the emulator",
      ));
    }
    if !matches_pending_input(&self.pending_input, journal.next_sequence(), &journal) {
      return Err(CheckpointError::Invalid(
        "pending UTF-8 input does not match retained output",
      ));
    }
    let alternate = terminal.active_buffer_type() == avt::terminal::BufferType::Alternate;
    if self.history_alternate_screen != alternate {
      return Err(CheckpointError::Invalid(
        "history mode differs from the emulator",
      ));
    }
    if (self.history_clear_pending || self.primary_reflow_pending) && !self.history_alternate_screen
    {
      return Err(CheckpointError::Invalid(
        "deferred history operation outside alternate screen",
      ));
    }
    if self.delivery.checkpoint.sequence < journal.earliest_sequence()
      || self.delivery.checkpoint.sequence > journal.next_sequence()
    {
      return Err(CheckpointError::Invalid(
        "delivery checkpoint is outside retained output",
      ));
    }
    if self.shell_state.observed_sequence > journal.next_sequence()
      || self.shell_state.revision == u64::MAX
      || !self.shell_state.has_valid_metadata()
      || !self.program_status.valid()
    {
      return Err(CheckpointError::Invalid(
        "shell state does not match the terminal",
      ));
    }
    let primary_history_rows = restore_rows(self.primary_history_rows, &current_size, &[])?;
    self.history.validate_checkpoint(&primary_history_rows)?;
    let delivery = self
      .delivery
      .restore(&self.history, &journal, &[&primary_history_rows])?;
    let geometry_revision = delivery.geometry_revision;
    let last_geometry_checkpoint = restore_replacement(
      self.last_replacement,
      &delivery,
      &self.history,
      &journal,
      &primary_history_rows,
    )?;

    Ok(TerminalState {
      terminal,
      input_modes: TerminalInputModes::from_state(self.input_modes)?,
      history_control_parser: avt::parser::Parser::from_state(self.history_control_parser)?,
      program_status: self.program_status,
      history_clear_pending: self.history_clear_pending,
      history_alternate_screen: self.history_alternate_screen,
      primary_reflow_pending: self.primary_reflow_pending,
      primary_history_rows,
      history_statistics: None,
      history: self.history,
      durable_history: self.durable_history,
      checkpoint_history: delivery.history,
      checkpoint_history_rows: delivery.history_rows,
      pending_input: self.pending_input,
      journal,
      checkpoint: delivery.checkpoint,
      checkpoint_keyboard_prefix_bytes: delivery.checkpoint_keyboard_prefix_bytes,
      checkpoint_geometry_revision: geometry_revision,
      terminal_size: current_size,
      geometry_revision,
      last_geometry_change_sequence: last_geometry_checkpoint
        .as_ref()
        .map(|c| c.checkpoint.sequence),
      last_geometry_checkpoint,
      shell_state: self.shell_state,
      native_cwd: self.native_cwd,
      reported_cwd: self.reported_cwd,
      alternate_screen: AlternateScreenTracker::from_state(self.alternate_screen)?,
    })
  }
}

impl TerminalHistory {
  fn validate_checkpoint(&self, rows: &PhysicalHistory) -> Result<(), CheckpointError> {
    if !(1..=TERMINAL_HISTORY_CAPACITY_BYTES).contains(&self.capacity_bytes) {
      return Err(CheckpointError::Invalid(
        "history capacity is outside the terminal limit",
      ));
    }
    validate_history(
      self.generation,
      self.revision,
      self.retained_bytes as u64,
      &self.lines,
      self.truncated,
      rows,
      self.capacity_bytes,
    )
  }
}

fn restore_replacement(
  saved: Option<SavedProjection>,
  delivery: &GeometryCheckpoint,
  history: &TerminalHistory,
  journal: &OutputJournal,
  primary_rows: &Arc<PhysicalHistory>,
) -> Result<Option<GeometryCheckpoint>, CheckpointError> {
  let revision = delivery.geometry_revision;
  if (revision == 0) != saved.is_none() || revision == u64::MAX {
    return Err(CheckpointError::Invalid(
      "geometry revision does not match its replacement",
    ));
  }
  let Some(saved) = saved else { return Ok(None) };
  if saved.geometry_revision != revision
    || saved.checkpoint.sequence > delivery.checkpoint.sequence
    || saved.checkpoint.terminal_size != delivery.checkpoint.terminal_size
  {
    return Err(CheckpointError::Invalid(
      "invalid last replacement boundary",
    ));
  }
  // Its offset can predate the retained raw suffix. Delivery already falls
  // back to the more recent checkpoint in that case.
  saved
    .restore(history, journal, &[&delivery.history_rows, primary_rows])
    .map(Some)
}

impl SavedProjection {
  #[cfg(unix)]
  fn compact_fields(&mut self) -> impl Iterator<Item = CompactField<'_>> {
    [
      CompactField::Bytes(&mut self.checkpoint.payload),
      CompactField::Bytes(&mut self.checkpoint.input_prefix),
    ]
    .into_iter()
    .chain(self.history.lines.iter_mut().map(CompactField::Text))
    .chain(
      self
        .rows
        .iter_mut()
        .map(|row| CompactField::Text(&mut row.text)),
    )
  }

  fn capture(projection: GeometryCheckpoint) -> Self {
    Self {
      checkpoint: projection.checkpoint,
      keyboard_prefix_bytes: projection.checkpoint_keyboard_prefix_bytes,
      history: projection.history,
      rows: projection.history_rows.to_vec(),
      geometry_revision: projection.geometry_revision,
    }
  }

  fn restore(
    self,
    current_history: &TerminalHistory,
    journal: &OutputJournal,
    shared_rows: &[&Arc<PhysicalHistory>],
  ) -> Result<GeometryCheckpoint, CheckpointError> {
    if !self.checkpoint.is_supported()
      || !matches_pending_input(
        &self.checkpoint.input_prefix,
        self.checkpoint.sequence,
        journal,
      )
      || std::str::from_utf8(&self.checkpoint.payload).is_err()
      || !matches!(
        self.checkpoint.payload.get(..self.keyboard_prefix_bytes),
        Some(b"\x1b[>4;0m" | b"\x1b[>4;1m" | b"\x1b[>4;2m"),
      )
    {
      return Err(CheckpointError::Invalid(
        "invalid frozen terminal projection",
      ));
    }
    if !self.history.is_supported()
      || self.history.sequence != self.checkpoint.sequence
      || self.history.generation > current_history.generation
      || self.history.revision > current_history.revision
    {
      return Err(CheckpointError::Invalid(
        "history projection does not match its checkpoint",
      ));
    }
    let history_rows = restore_rows(self.rows, &self.checkpoint.terminal_size, shared_rows)?;
    validate_history(
      self.history.generation,
      self.history.revision,
      self.history.retained_bytes,
      &self.history.lines,
      self.history.truncated,
      &history_rows,
      current_history.capacity_bytes,
    )?;
    Ok(GeometryCheckpoint {
      checkpoint: self.checkpoint,
      checkpoint_keyboard_prefix_bytes: self.keyboard_prefix_bytes,
      history: self.history,
      history_rows,
      geometry_revision: self.geometry_revision,
    })
  }
}

fn matches_pending_input(bytes: &[u8], sequence: u64, journal: &OutputJournal) -> bool {
  if bytes.is_empty() {
    return true;
  }
  if bytes.len() > 3
    || !std::str::from_utf8(bytes)
      .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
  {
    return false;
  }
  let Some(start) = sequence.checked_sub(bytes.len() as u64) else {
    return false;
  };
  let retained_start = start.max(journal.earliest_sequence());
  let retained_len = usize::try_from(sequence.saturating_sub(retained_start))
    .expect("retained length is bounded by the UTF-8 prefix");
  retained_len == 0
    || journal
      .read_frame(retained_start, retained_len)
      .is_some_and(|chunk| chunk.data == bytes[bytes.len() - retained_len..])
}

fn validate_history<'a>(
  generation: u64,
  revision: u64,
  retained_bytes: u64,
  lines: impl IntoIterator<Item = &'a String>,
  truncated: bool,
  physical: &PhysicalHistory,
  capacity: usize,
) -> Result<(), CheckpointError> {
  if generation > revision || revision == u64::MAX {
    return Err(CheckpointError::Invalid("invalid history counters"));
  }
  let (expected, bytes) = retained_history_suffix(physical.lines(), capacity);
  if !lines.into_iter().eq(expected)
    || bytes as u64 != retained_bytes
    || expected.len() < physical.lines().len() && !truncated
  {
    return Err(CheckpointError::Invalid(
      "logical history does not match retained physical rows",
    ));
  }
  Ok(())
}

fn restore_rows(
  rows: Vec<TerminalHistoryRow>,
  size: &TerminalSize,
  shared_rows: &[&Arc<PhysicalHistory>],
) -> Result<Arc<PhysicalHistory>, CheckpointError> {
  if rows.len() > terminal_scrollback_rows(size) {
    return Err(CheckpointError::Invalid(
      "physical scrollback exceeds the terminal limit",
    ));
  }
  if let Some(cached) = shared_rows.iter().find(|cached| cached[..] == rows) {
    return Ok(Arc::clone(cached));
  }
  // A frozen primary buffer can contain rows from before an alternate
  // screen resize. Check aggregate occupancy without imposing today's width.
  let cells: usize = rows.iter().map(|row| row.text.chars().count()).sum();
  if cells > TERMINAL_SCROLLBACK_MAX_CELLS {
    return Err(CheckpointError::Invalid(
      "physical scrollback exceeds the terminal limit",
    ));
  }
  for row in &rows {
    // AVT can retain DEL as a printable cell. Preserve it in private state
    // and validate the same character offsets without relaxing the wire check.
    let mut checked_row = Cow::Borrowed(row);
    if row.text.contains('\x7f') {
      checked_row.to_mut().text = row.text.replace('\x7f', " ");
    }
    validate_history_row(&checked_row)
      .map_err(|_| CheckpointError::Invalid("invalid physical scrollback row"))?;
  }
  Ok(Arc::new(PhysicalHistory::new(rows)))
}

#[cfg(unix)]
enum CompactField<'a> {
  Text(&'a mut String),
  Bytes(&'a mut Vec<u8>),
}

#[cfg(unix)]
impl CompactField<'_> {
  fn write(self, mut output: impl Write) -> Result<(), CheckpointError> {
    let data = match &self {
      Self::Text(value) => value.as_bytes(),
      Self::Bytes(value) => value.as_slice(),
    };
    output.write_all(&compact_length(data.len())?)?;
    output.write_all(data)?;
    match self {
      Self::Text(value) => value.clear(),
      Self::Bytes(value) => value.clear(),
    }
    Ok(())
  }

  fn read(self, input: &mut &[u8]) -> Result<(), CheckpointError> {
    let data = take_compact_bytes(input)?;
    match self {
      Self::Text(value) if value.is_empty() => {
        let text = std::str::from_utf8(data)
          .map_err(|_| CheckpointError::Invalid("invalid UTF-8 in compact history"))?;
        value.push_str(text);
      }
      Self::Bytes(value) if value.is_empty() => value.extend_from_slice(data),
      _ => return Err(CheckpointError::Invalid("compact content in JSON metadata")),
    }
    Ok(())
  }
}

#[cfg(unix)]
fn compact_length(length: usize) -> Result<[u8; COMPACT_LENGTH_BYTES], CheckpointError> {
  u32::try_from(length)
    .map(u32::to_be_bytes)
    .map_err(|_| CheckpointError::Invalid("compact content length exceeds u32"))
}

#[cfg(unix)]
fn take_compact_bytes<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], CheckpointError> {
  let (length, data) = input
    .split_first_chunk::<COMPACT_LENGTH_BYTES>()
    .ok_or(CheckpointError::Invalid("missing compact content length"))?;
  let (content, remaining) = data
    .split_at_checked(u32::from_be_bytes(*length) as usize)
    .ok_or(CheckpointError::Invalid("truncated compact content"))?;
  *input = remaining;
  Ok(content)
}

struct BoundedBuffer {
  bytes: Vec<u8>,
  limit: usize,
  exceeded: bool,
}

impl BoundedBuffer {
  fn new(limit: usize) -> Self {
    Self {
      bytes: Vec::new(),
      limit,
      exceeded: false,
    }
  }
}

impl io::Write for BoundedBuffer {
  fn write(&mut self, data: &[u8]) -> io::Result<usize> {
    if data.len() > self.limit - self.bytes.len() {
      self.exceeded = true;
      return Err(io::Error::other("terminal checkpoint is too large"));
    }
    self.bytes.extend_from_slice(data);
    Ok(data.len())
  }

  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}
