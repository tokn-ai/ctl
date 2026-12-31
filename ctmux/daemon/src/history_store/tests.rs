use super::*;

struct Scratch(PathBuf);

impl Scratch {
  fn new() -> Self {
    Self(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ctmux-history-store-tests")
        .join(Uuid::new_v4().to_string()),
    )
  }

  fn open(&self) -> HistoryStore {
    HistoryStore::for_workspace(&self.0.join("workspace.json")).unwrap()
  }
}

impl Drop for Scratch {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

fn row(text: &str) -> TerminalHistoryRow {
  TerminalHistoryRow {
    text: text.into(),
    wrapped: false,
    styles: Vec::new(),
  }
}

fn update<'a>(
  next_row: u64,
  committed: &'a [TerminalHistoryRow],
  tail: &'a [TerminalHistoryRow],
) -> PaneUpdate<'a> {
  PaneUpdate {
    session_id: "session",
    pane_id: "pane",
    generation: 0,
    next_row,
    committed_rows: committed,
    retained_rows: tail,
    retained_prefix_omitted: false,
    truncated: false,
  }
}

fn read(store: &HistoryStore, session: &str) -> Option<(Vec<String>, bool)> {
  let mut rows = Vec::new();
  store
    .visit_pane(session, "pane", |row| {
      rows.push(row.text.clone());
      Ok(())
    })
    .unwrap()
    .map(|truncated| (rows, truncated))
}

fn stored_pane(store: &HistoryStore) -> Pane {
  load_pane(&store.connection().unwrap(), "pane")
    .unwrap()
    .unwrap()
}

fn events(store: &HistoryStore) -> i64 {
  store
    .connection()
    .unwrap()
    .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
    .unwrap()
}

#[cfg(unix)]
#[test]
fn a_symlinked_ancestor_opens_the_same_history_store() -> io::Result<()> {
  let scratch = Scratch::new();
  let physical = scratch.0.join("physical");
  let profile = physical.join("profile");
  let alias = scratch.0.join("alias");
  fs::create_dir_all(&profile)?;
  std::os::unix::fs::symlink(&physical, &alias)?;

  let store = HistoryStore::for_workspace(&alias.join("profile/workspace.json"))?;
  store.record(b"checkpoint", &[])?;
  drop(store);

  let reopened = HistoryStore::for_workspace(&profile.join("workspace.json"))?;
  assert_eq!(
    reopened.workspace()?.as_deref(),
    Some(b"checkpoint".as_slice())
  );
  Ok(())
}

#[cfg(unix)]
#[test]
fn the_history_directory_and_database_reject_symlinks() -> io::Result<()> {
  let scratch = Scratch::new();
  let store = scratch.open();
  let directory = store.directory.clone();
  drop(store);

  let aliased_workspace = scratch.0.join("alias.json");
  std::os::unix::fs::symlink(&directory, aliased_workspace.with_extension("history"))?;
  assert!(HistoryStore::for_workspace(&aliased_workspace).is_err());

  let database = directory.join("journal.sqlite3");
  let moved = directory.join("moved.sqlite3");
  fs::rename(&database, &moved)?;
  std::os::unix::fs::symlink(&moved, &database)?;
  assert!(HistoryStore::for_workspace(&scratch.0.join("workspace.json")).is_err());
  Ok(())
}

#[test]
fn overlaps_keep_identical_lines_at_distinct_offsets_and_replay_after_reopen() {
  let scratch = Scratch::new();
  let store = scratch.open();
  assert_eq!(store.workspace().unwrap(), None);
  store
    .record(
      b"first",
      &[update(2, &[row("same"), row("same")], &[row("old tail")])],
    )
    .unwrap();
  store
    .record(
      b"latest",
      &[update(3, &[row("same"), row("third")], &[row("new tail")])],
    )
    .unwrap();
  assert_eq!(events(&store), 2);
  drop(store);

  let store = scratch.open();
  assert_eq!(store.workspace().unwrap().unwrap(), b"latest");
  let window = store.load("pane").unwrap().unwrap();
  assert_eq!(window.next_row, 3);
  assert_eq!(window.rows, [row("new tail")]);
  let expected = Some((
    ["same", "same", "third", "new tail"]
      .map(String::from)
      .into(),
    false,
  ));
  assert_eq!(read(&store, "session"), expected);
  store.compact().unwrap();
  assert_eq!(events(&store), 0);
  assert_eq!(read(&store, "session"), expected);
  let pane = stored_pane(&store);
  let len = fs::metadata(store.directory.join(format!("{}.1.tail.jsonl", pane.key)))
    .unwrap()
    .len();
  store
    .record(b"latest", &[update(3, &[], &[row("new tail")])])
    .unwrap();
  store.compact().unwrap();
  assert_eq!(stored_pane(&store).tail_end, len);
}

#[test]
fn unreconciled_file_suffixes_are_ignored_and_replayed_once() {
  let scratch = Scratch::new();
  let store = scratch.open();
  store
    .record(b"first", &[update(1, &[row("first")], &[row("tail")])])
    .unwrap();
  store.compact().unwrap();
  let pane = stored_pane(&store);
  let rows = store.directory.join(format!("{}.1.rows.jsonl", pane.key));
  let tail = store.directory.join(format!("{}.1.tail.jsonl", pane.key));
  store
    .record(b"second", &[update(2, &[row("second")], &[row("latest")])])
    .unwrap();
  for path in [&rows, &tail] {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(b"torn JSONL record").unwrap();
    file.sync_all().unwrap();
  }
  drop(store);

  let store = scratch.open();
  let expected = Some((
    ["first", "second", "latest"].map(String::from).into(),
    false,
  ));
  assert_eq!(read(&store, "session"), expected);
  store.compact().unwrap();
  assert_eq!(events(&store), 0);
  assert_eq!(read(&store, "session"), expected);
  assert_eq!(
    fs::metadata(rows).unwrap().len(),
    stored_pane(&store).stable.active_end
  );
  let tail = fs::read_to_string(tail).unwrap();
  assert_eq!(tail.lines().count(), 2);
  assert!(
    tail
      .lines()
      .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok())
  );
  assert!(tail.lines().last().unwrap().contains("latest"));
}

#[test]
fn compaction_failure_does_not_roll_back_workspace_or_discard_live_events() {
  let scratch = Scratch::new();
  let store = scratch.open();
  store
    .record(b"first", &[update(1, &[row("first")], &[])])
    .unwrap();
  store.compact().unwrap();
  let pane = stored_pane(&store);
  let path = store.directory.join(format!("{}.1.rows.jsonl", pane.key));
  File::create(path).unwrap();
  store
    .record(
      b"latest",
      &[
        update(2, &[row("second")], &[row("recover me")]),
        PaneUpdate {
          pane_id: "working-pane",
          ..update(1, &[row("healthy")], &[])
        },
      ],
    )
    .unwrap();
  assert_eq!(
    store.compact().unwrap_err().kind(),
    io::ErrorKind::InvalidData
  );
  assert_eq!(store.workspace().unwrap().unwrap(), b"latest");
  assert_eq!(
    store.load("pane").unwrap().unwrap().rows,
    [row("recover me")]
  );
  assert_eq!(events(&store), 1);
  let healthy = load_pane(&store.connection().unwrap(), "working-pane")
    .unwrap()
    .unwrap();
  assert_eq!(healthy.pending_bytes, 0);
  assert_ne!(healthy.stable.active_end, 0);
  let error = store.visit_pane("session", "pane", |_| Ok(())).unwrap_err();
  assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn a_pane_move_keeps_history_and_a_clear_or_removal_retires_its_logs() {
  let scratch = Scratch::new();
  let store = scratch.open();
  store
    .record(b"first", &[update(1, &[row("keep")], &[])])
    .unwrap();
  store.compact().unwrap();
  let key = stored_pane(&store).key;
  let older_rows = store.directory.join(format!("{key}.1.rows.jsonl"));
  let older_tail = store.directory.join(format!("{key}.1.tail.jsonl"));
  assert!(older_rows.is_file());
  assert!(older_tail.is_file());
  store
    .record(
      b"moved",
      &[PaneUpdate {
        session_id: "moved",
        ..update(1, &[], &[])
      }],
    )
    .unwrap();
  assert_eq!(stored_pane(&store).key, key);
  assert!(read(&store, "session").is_none());
  assert_eq!(read(&store, "moved"), Some((vec!["keep".into()], false)));

  store
    .record(
      b"cleared",
      &[PaneUpdate {
        session_id: "moved",
        generation: 1,
        ..update(0, &[], &[row("new")])
      }],
    )
    .unwrap();
  store.compact().unwrap();
  assert!(!older_rows.exists());
  assert!(!older_tail.exists());
  assert_eq!(read(&store, "moved"), Some((vec!["new".into()], false)));
  let new_key = stored_pane(&store).key;
  store.record(b"removed", &[]).unwrap();
  assert!(store.load("pane").unwrap().is_none());
  store.compact().unwrap();
  assert!(
    !store
      .directory
      .join(format!("{new_key}.1.tail.jsonl"))
      .exists()
  );
}

#[test]
fn replaceable_history_segments_rotate_and_prune_old_revisions() {
  let scratch = Scratch::new();
  let mut store = scratch.open();
  store.max_segment_bytes = 8 * 1024;
  for digit in ["1", "2", "3"] {
    let tail = [row(&digit.repeat(3 * 1024))];
    store
      .record(digit.as_bytes(), &[update(0, &[], &tail)])
      .unwrap();
    store.compact().unwrap();
  }

  let pane = stored_pane(&store);
  assert_eq!(pane.tail_segment, 2);
  assert!(
    !store
      .directory
      .join(format!("{}.1.tail.jsonl", pane.key))
      .exists()
  );
  let latest = fs::read(store.directory.join(format!("{}.2.tail.jsonl", pane.key))).unwrap();
  let contents: serde_json::Value = serde_json::from_slice(&latest).unwrap();
  assert!(
    contents["rows"][0]["text"]
      .as_str()
      .unwrap()
      .starts_with('3')
  );
}

#[test]
fn history_validation_and_gap_detection_are_atomic_with_workspace() {
  let scratch = Scratch::new();
  let store = scratch.open();
  store
    .record(b"before", &[update(0, &[], &[row("old")])])
    .unwrap();
  assert!(
    store
      .record(b"invalid", &[update(0, &[], &[row("\x1b")])])
      .is_err()
  );
  assert!(
    store
      .record(b"gap", &[update(2, &[row("missing first")], &[])])
      .is_err()
  );
  assert_eq!(store.workspace().unwrap().unwrap(), b"before");
  assert_eq!(read(&store, "session"), Some((vec!["old".into()], false)));
  store
    .record(
      b"truncated",
      &[PaneUpdate {
        truncated: true,
        ..update(2, &[row("saved after gap")], &[row("new tail")])
      }],
    )
    .unwrap();
  assert_eq!(
    read(&store, "session"),
    Some((vec!["saved after gap".into(), "new tail".into()], true))
  );
}

#[test]
fn archive_does_not_join_wrapped_fragments_across_a_gap() {
  let scratch = Scratch::new();
  let store = scratch.open();
  let partial = TerminalHistoryRow {
    wrapped: true,
    ..row("partial")
  };
  store
    .record(b"first", &[update(1, &[partial], &[])])
    .unwrap();
  store.compact().unwrap();
  store
    .record(
      b"after gap",
      &[PaneUpdate {
        truncated: true,
        ..update(3, &[row("continuation")], &[])
      }],
    )
    .unwrap();
  let mut archived = Vec::new();
  let truncated = store
    .visit_pane("session", "pane", |row| {
      archived.push(row.clone());
      Ok(())
    })
    .unwrap();
  assert_eq!(truncated, Some(true));
  assert_eq!(archived, [row("partial"), row("continuation")]);
}

#[test]
fn archive_breaks_wraps_at_an_omitted_retained_prefix() {
  let scratch = Scratch::new();
  let store = scratch.open();
  let partial = TerminalHistoryRow {
    wrapped: true,
    ..row("partial")
  };
  store
    .record(
      b"bounded suffix",
      &[PaneUpdate {
        retained_prefix_omitted: true,
        ..update(1, &[partial], &[row("later")])
      }],
    )
    .unwrap();
  let mut archived = Vec::new();
  let truncated = store
    .visit_pane("session", "pane", |row| {
      archived.push(row.clone());
      Ok(())
    })
    .unwrap();
  assert_eq!(truncated, Some(true));
  assert_eq!(archived, [row("partial"), row("later")]);
  assert!(store.load("pane").unwrap().unwrap().truncated);

  store
    .record(b"full suffix", &[update(1, &[], &[row("continued")])])
    .unwrap();
  let mut wraps = Vec::new();
  let truncated = store
    .visit_pane("session", "pane", |row| {
      wraps.push(row.wrapped);
      Ok(())
    })
    .unwrap();
  assert_eq!(truncated, Some(false));
  assert_eq!(wraps, [true, false]);
}

#[test]
fn pending_and_published_history_are_bounded_and_loss_is_reported() {
  const ROW_BYTES: usize = 3 * 1024;
  let scratch = Scratch::new();
  let mut store = scratch.open();
  store.max_segment_bytes = 8 * 1024;
  store.max_pending_bytes = 16 * 1024;
  for next in 1..=6 {
    let committed = [row(&next.to_string().repeat(ROW_BYTES))];
    store
      .record(b"pending", &[update(next, &committed, &[])])
      .unwrap();
  }
  let pane = stored_pane(&store);
  assert!(pane.pending_bytes <= store.max_pending_bytes);
  assert_eq!(events(&store), 5);
  assert!(pane.truncated);
  store.compact().unwrap();
  assert_eq!(events(&store), 1);
  store.compact().unwrap();
  assert_eq!(events(&store), 0);
  let pane = stored_pane(&store);
  assert_eq!(pane.stable.active, 3);
  assert!(
    !store
      .directory
      .join(format!("{}.1.rows.jsonl", pane.key))
      .exists()
  );
  let mut remaining = String::new();
  let truncated = store
    .visit_pane("session", "pane", |row| {
      remaining.push(row.text.chars().next().unwrap());
      Ok(())
    })
    .unwrap();
  assert_eq!(remaining, "456");
  assert_eq!(truncated, Some(true));
}

#[test]
fn a_live_undo_window_protects_committed_rows_without_putting_a_pane_in_the_workspace() {
  let scratch = Scratch::new();
  let store = scratch.open();
  store
    .record(
      b"before",
      &[update(2, &[row("oldest"), row("older")], &[row("tail")])],
    )
    .unwrap();
  store
    .record_retaining(b"closed", &[], &HashSet::from(["pane".to_owned()]))
    .unwrap();
  assert_eq!(
    read(&store, "session").unwrap().0,
    ["oldest", "older", "tail"]
  );
  let incoming = [row("tail")];
  let live = [row("current")];
  let mut moved = update(3, &incoming, &live);
  moved.session_id = "destination";
  store.record(b"restored", &[moved]).unwrap();
  assert_eq!(
    read(&store, "destination").unwrap().0,
    ["oldest", "older", "tail", "current"]
  );
  store.record(b"expired", &[]).unwrap();
  assert!(read(&store, "destination").is_none());
}
