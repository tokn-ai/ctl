//! OSC 7501 is observed once, alongside the daemon's live AVT parser. Replaying
//! journal bytes to an attachment never changes records or produces a reply.
use avt::parser::State;
use base64::{
  Engine as _,
  engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use ctmux_proto::{
  BlockReason, ProgramState, ProgramStatus, ProgramStatusRecord as Record, StatusRemoval,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_SEQUENCE_BYTES: usize = 4096;
pub(super) const REPLY: &[u8] =
  b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

type Snapshot = Option<Arc<ProgramStatus>>;

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Observer {
  // Only an OSC in progress needs to cross an exec handoff. AVT already
  // checkpoints whether it is in OSC or has consumed the ESC of ST.
  pending: Option<String>,
  #[serde(skip)]
  pub(super) changed: bool,
  #[serde(skip)]
  pub(super) query: bool,
  // Installed under the terminal lock when the first watcher subscribes.
  #[serde(skip)]
  pub(super) hub: std::sync::Weak<super::events::Hub>,
  // Drained at each publication boundary. Replayed bytes and handoffs
  // must never emit these a second time.
  #[serde(skip)]
  pub(super) changes: Vec<Change>,
}

impl Observer {
  #[cfg(any(unix, test))]
  pub(super) fn is_empty(&self) -> bool {
    self.pending.is_none()
  }

  #[cfg(any(unix, test))]
  pub(super) fn valid(&self) -> bool {
    self
      .pending
      .as_ref()
      .is_none_or(|s| s.len() <= MAX_SEQUENCE_BYTES - 3)
  }

  pub(super) fn observe(&mut self, before: State, ch: char, status: &mut Snapshot) {
    match (before, ch) {
      (State::Escape, ']') | (_, '\u{9d}') => self.pending = Some(String::new()),
      (State::OscString, '\x1b') => {} // Wait for the second byte of ST.
      (State::Escape, '\\') | (State::OscString, '\x07' | '\u{9c}') => {
        let Some(body) = self.pending.take() else {
          return;
        };
        let framing = if ch == '\x07' { 3 } else { 4 };
        if body.len() + framing <= MAX_SEQUENCE_BYTES {
          self.finish(&body, status);
        }
      }
      (State::OscString, ch) if !ch.is_control() || ch == '\t' => {
        if let Some(body) = &mut self.pending {
          if body.len() + ch.len_utf8() > MAX_SEQUENCE_BYTES - 3 {
            self.pending = None;
            return;
          }
          body.push(ch);
          // Drop unrelated OSCs as soon as their prefix differs.
          if body.len() <= 5
            && !"7501;".starts_with(body.as_str())
            && !"133;A".starts_with(body.as_str())
          {
            self.pending = None;
          }
        }
      }
      // CAN, SUB, or ESC followed by any other function cancels this report.
      _ => self.pending = None,
    }
  }

  fn finish(&mut self, body: &str, status: &mut Snapshot) {
    if body == "133;A" || body.starts_with("133;A;") {
      self.changed |= self.expire_active(status);
    } else if let Some(body) = body.strip_prefix("7501;") {
      if body == "?" {
        self.query = true;
      } else if !body.starts_with("?:")
        && let Some(report) = parse(body)
      {
        self.changed |= self.apply(status, report);
      }
    }
  }

  pub(super) fn reset(&mut self, status: &mut Snapshot) {
    self.changed |= self.remove_where(status, |_| true, StatusRemoval::Reset);
  }
}

#[derive(Clone)]
pub(super) enum Change {
  Replace(Record, u32),
  Remove(Vec<Option<String>>, StatusRemoval),
}

enum Report {
  Replace(Record),
  Clear(Option<String>),
}

fn text(value: &str, max: usize) -> Option<String> {
  if value.len() > max.div_ceil(3) * 4 {
    return None;
  }
  let engine = if value.ends_with('=') {
    STANDARD
  } else {
    STANDARD_NO_PAD
  };
  let decoded = String::from_utf8(engine.decode(value).ok()?).ok()?;
  (decoded.len() <= max && !decoded.chars().any(char::is_control)).then_some(decoded)
}

fn parse(body: &str) -> Option<Report> {
  let mut state = None;
  let mut id = None;
  let mut app = None;
  let mut kind = None;
  let mut progress = None;
  let mut title = None;
  let mut message = None;
  for pair in body.split(':') {
    let Some((key, value)) = pair.split_once('=') else {
      continue;
    };
    let (key, value) = (key.trim_ascii(), value.trim_ascii());
    // Check limits even for pairs that would otherwise be skipped.
    // A malformed id must never address the root, especially on clear.
    if key.len() > 16
      || (key == "id" && !Record::valid_id(value))
      || (key == "app" && value.len() > Record::MAX_SEGMENT_BYTES)
    {
      return None;
    }
    if !matches!(key, "title" | "msg")
      && !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
    {
      continue;
    }
    match key {
      // Invalid encoded text discards the entire report, including a clear.
      "title" => title = Some(text(value, Record::MAX_TITLE_BYTES)?),
      "msg" => message = Some(text(value, Record::MAX_MESSAGE_BYTES)?),
      "state" => state = Some(value),
      "id" => id = Some(value.to_owned()),
      "app" => app = Record::valid_segment(value).then(|| value.to_owned()),
      "kind" => {
        kind = match value {
          "permission" => Some(BlockReason::Permission),
          "question" => Some(BlockReason::Question),
          "auth" => Some(BlockReason::Auth),
          _ => None,
        }
      }
      "progress" => progress = value.parse::<u8>().ok().filter(|n| *n <= 100),
      _ => {}
    }
  }
  let state = match state? {
    "clear" => return Some(Report::Clear(id)),
    "idle" => ProgramState::Idle,
    "working" => ProgramState::Working,
    "blocked" => ProgramState::Blocked,
    "done" => ProgramState::Done,
    "error" => ProgramState::Error,
    _ => return None,
  };
  Some(Report::Replace(Record {
    id,
    app,
    state,
    title,
    message,
    kind: kind.filter(|_| state == ProgramState::Blocked),
    progress: progress.filter(|_| state.is_active()),
  }))
}

impl Observer {
  fn remove_where(
    &mut self,
    status: &mut Snapshot,
    remove: impl Fn(&Record) -> bool,
    reason: StatusRemoval,
  ) -> bool {
    let Some(status) = status else { return false };
    if !status.records.iter().any(&remove) {
      return false;
    }
    let collect = self.hub.strong_count() != 0;
    let mut ids = Vec::new();
    Arc::make_mut(status).records.retain(|record| {
      if remove(record) {
        if collect {
          ids.push(record.id.clone());
        }
        false
      } else {
        true
      }
    });
    if collect {
      self.changes.push(Change::Remove(ids, reason));
    }
    true
  }

  /// Results survive a new prompt or process exit. Idle also expires so a
  /// previous program cannot claim the next command's activity.
  pub(super) fn expire_active(&mut self, status: &mut Snapshot) -> bool {
    self.remove_where(status, |r| !r.state.is_completion(), StatusRemoval::Expired)
  }

  fn apply(&mut self, status: &mut Snapshot, report: Report) -> bool {
    let record = match report {
      Report::Clear(None) => return self.remove_where(status, |_| true, StatusRemoval::Clear),
      Report::Clear(Some(id)) => {
        return self.remove_where(
          status,
          |r| {
            r.id.as_deref().is_some_and(|path| {
              path == id || path.strip_prefix(&id).is_some_and(|s| s.starts_with('/'))
            })
          },
          StatusRemoval::Clear,
        );
      }
      Report::Replace(record) => record,
    };
    let status = status.get_or_insert_default();
    if status.records.last() == Some(&record) {
      return false;
    }
    let status = Arc::make_mut(status);
    let previous = status
      .records
      .iter()
      .position(|r| r.id == record.id)
      .map(|i| status.records.remove(i));
    if record.state.is_completion() && previous.is_none_or(|old| old.state != record.state) {
      status.completion_count = status.completion_count.wrapping_add(1);
    }
    let collect = self.hub.strong_count() != 0;
    if status.records.len() == ProgramStatus::MAX_RECORDS {
      let old = status.records.remove(0);
      if collect {
        self
          .changes
          .push(Change::Remove(vec![old.id], StatusRemoval::Evicted));
      }
    }
    if collect {
      self
        .changes
        .push(Change::Replace(record.clone(), status.completion_count));
    }
    status.records.push(record);
    true
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::session::TerminalState;

  fn terminal() -> TerminalState {
    TerminalState::new(ctmux_proto::TerminalSize::default(), 4096, 4096)
  }

  fn status(t: &TerminalState) -> &ProgramStatus {
    t.shell_state.program_status.as_deref().unwrap()
  }

  #[test]
  fn recognizes_fragmented_reports_without_printing_or_revising_duplicates() {
    let data = b"\x1b]7501;state=working:app=codex:progress=42:title=SGk=:msg=5L2g5aW9\x1b\\";
    for split in 1..data.len() {
      let mut t = terminal();
      let (_, state) = t.append_output(&data[..split], u64::MAX);
      // The first byte independently establishes the inline TUI hint.
      let before = state.unwrap();
      assert!(before.program_status.is_none());
      let (_, state) = t.append_output(&data[split..], u64::MAX);
      let state = state.unwrap();
      assert_eq!(state.observed_sequence, data.len() as u64);
      assert_eq!(state.revision, before.revision + 1);
      assert_eq!(
        status(&t).primary().unwrap(),
        &Record {
          id: None,
          app: Some("codex".into()),
          state: ProgramState::Working,
          kind: None,
          progress: Some(42),
          title: Some("Hi".into()),
          message: Some("你好".into()),
        }
      );
      assert!(t.append_output(data, u64::MAX).1.is_none());
      assert!(t.terminal.lines().all(|line| line.text().trim().is_empty()));
    }
  }

  #[test]
  fn replacement_tree_clear_and_lifetimes_preserve_results() {
    let mut t = terminal();
    t.append_output(b"\x1b]7501;state=working:app=codex\x07\x1b]7501;state=blocked:kind=permission:id=startup/trust\x07\x1b]7501;state=error:id=startup2\x07", 1);
    let primary = status(&t).primary().unwrap();
    assert_eq!(primary.kind, Some(BlockReason::Permission));
    assert_eq!(status(&t).app_for(primary), Some("codex"));
    assert_eq!(status(&t).completion_count, 1);
    t.append_output(b"\x1b[?1049h\x1b[!p\x1b[?1049l", 1);
    assert_eq!(status(&t).records.len(), 3);
    t.append_output(b"\x1b]7501;state=clear:id=startup\x07", 1);
    assert_eq!(status(&t).records.len(), 2);
    assert_eq!(status(&t).primary().unwrap().state, ProgramState::Working);
    t.append_output(b"\x1b]7501;state=blocked:kind=auth:progress=0\x07", 1);
    assert!(status(&t).primary().unwrap().app.is_none());
    t.append_output(b"\x1b]133;A;foo\x07", 1);
    assert_eq!(status(&t).records.len(), 1);
    assert_eq!(status(&t).primary().unwrap().state, ProgramState::Error);
    t.append_output(b"\x1b]7501;state=done\x07\x1b]7501;state=idle\x07", 1);
    assert_eq!(status(&t).completion_count, 2);
    t.append_output(b"\x1b]7501;state=clear\x07", 1);
    assert_eq!(status(&t).records, [] as [Record; 0]);
    t.append_output(b"\x1b]7501;state=error:id=test\x07\x1bc", 1);
    assert_eq!(status(&t).records, [] as [Record; 0]);
  }

  #[test]
  fn bounds_reports_and_discards_invalid_input_atomically() {
    let mut t = terminal();
    t.append_output(b"\x1b]7501;state=working\x07", 1);
    for bad in [
      "state=clear:id=a//b".into(),
      "state=clear:id=bad id".into(),
      "state=clear:id=".into(),
      "state=clear:msg=wIA=".into(),
      "state=clear:msg=Gwo=".into(),
      "state=clear:title=AA".into(),
      "state=clear:title=xxx=x".into(),
      "state=clear:msg=!!".into(),
      "state=clear:title=🧪".into(),
      format!("state=clear:app={}", "?".repeat(33)),
      "state=clear:msg=YQ:msg=Cg".into(),
      "state=done:msg=Cg:msg=YQ".into(),
      "state=unknown".into(),
      "id=task".into(),
      format!("state=done:{}", "x".repeat(4096)),
      format!("state=clear:app={}", "a".repeat(33)),
      format!("state=done:title={}", STANDARD.encode([b'a'; 193])),
      format!("state=done:msg={}", STANDARD.encode([b'a'; 2049])),
      format!("state=clear:{}=1", "x".repeat(17)),
    ] {
      assert!(
        t.append_output(format!("\x1b]7501;{bad}\x07").as_bytes(), 1)
          .1
          .is_none(),
        "{bad}"
      );
    }
    for bytes in [
      b"\x1b]7501;state=clear\x1bX\x07".as_slice(),
      b"\x1b]7501;state=clear\x18\x07",
      b"\x1b]7501;state=clear\x1a\x07",
      b"\x1b]7502;state=clear\x07",
    ] {
      assert!(t.append_output(bytes, 1).1.is_none());
    }
    assert_eq!(status(&t).primary().unwrap().state, ProgramState::Working);
    let Report::Replace(record) =
      parse("state=idle:junk:future=abc: state = working :app=a/b:kind=auth:progress=101:msg=YQ")
        .unwrap()
    else {
      panic!()
    };
    assert!(record.kind.is_none() && record.app.is_none() && record.progress.is_none());
    assert_eq!(record.message.as_deref(), Some("a"));
    assert_eq!(record.state, ProgramState::Working);
  }

  #[test]
  fn accepts_exact_limits_and_counts_both_terminators() {
    let title = "你".repeat(64);
    let message = "é".repeat(1024);
    for (start, end) in [("\x1b]", "\x07"), ("\x1b]", "\x1b\\"), ("\u{9d}", "\u{9c}")] {
      let mut t = terminal();
      let prefix = format!(
        "{start}7501;state=working:title={}:msg={}:extra=",
        STANDARD.encode(&title),
        STANDARD.encode(&message)
      );
      let padding = "a".repeat(MAX_SEQUENCE_BYTES - prefix.len() - end.len());
      t.append_output(format!("{prefix}{padding}x{end}").as_bytes(), 1);
      assert!(t.shell_state.program_status.is_none());
      t.append_output(format!("{prefix}{padding}{end}").as_bytes(), 1);
      let record = status(&t).primary().unwrap();
      assert_eq!(record.title.as_ref(), Some(&title));
      assert_eq!(record.message.as_ref(), Some(&message));
    }
  }

  #[test]
  fn capability_probes_are_separate_from_reports_and_do_not_echo() {
    let mut t = terminal();
    for &byte in b"\x1b]7501;?\x1b\\" {
      t.append_output(&[byte], 1);
      assert!(t.shell_state.program_status.is_none());
    }
    assert!(std::mem::take(&mut t.program_status.query));
    t.append_output(REPLY, 1);
    t.append_output(b"\x1b]7501;?:state=working\x07", 1);
    assert!(!t.program_status.query);
    assert!(t.shell_state.program_status.is_none());
  }

  #[test]
  fn evicts_least_recently_updated_record() {
    let mut status = None;
    for i in (0..ProgramStatus::MAX_RECORDS).chain([0, ProgramStatus::MAX_RECORDS]) {
      Observer::default().apply(
        &mut status,
        parse(&format!("state=working:id={i}")).unwrap(),
      );
    }
    let status = status.unwrap();
    assert_eq!(status.records.len(), ProgramStatus::MAX_RECORDS);
    assert_eq!(status.records[0].id.as_deref(), Some("2"));
    assert!(status.records.iter().any(|r| r.id.as_deref() == Some("0")));
  }
}
