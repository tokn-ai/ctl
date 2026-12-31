use super::*;

fn checkpoint_pair(
  text: &str,
  sequence: u64,
  id: &str,
  generation: u64,
) -> io::Result<(AttachmentEvent, AttachmentEvent)> {
  let mut source = avt::Vt::builder()
    .size(20, 2)
    .scrollback_limit(10_000)
    .build();
  drop(source.feed_str(text));
  snapshot_events(&source, sequence, id, generation, sequence, 10_000, vec![])
}

fn saved(text: &str) -> io::Result<Fixture> {
  let fixture = Fixture::new();
  let (checkpoint, synced) = checkpoint_pair(text, 100, "first", 0)?;
  fixture.store.apply(&fixture.identity, &checkpoint)?;
  fixture.store.apply(&fixture.identity, &synced)?;
  Ok(fixture)
}

fn reopen(fixture: &Fixture) -> io::Result<CachedPresentation> {
  CacheStore::new(fixture.store.directory.clone())
    .load("local", "session", None)?
    .ok_or_else(|| invalid("Missing disk preview"))
}

fn read_view(fixture: &Fixture, view: CacheView) -> io::Result<CachedPresentation> {
  fixture
    .store
    .load_view("local", "session", Some("pane"), view)?
    .ok_or_else(|| invalid("Missing cached view"))
}

#[test]
fn preview_reads_a_tail_and_expansion_preserves_physical_styles_and_wraps() -> io::Result<()> {
  let lines: Vec<_> = (0..2300).map(|n| format!("line {n}")).collect();
  let fixture = saved(&format!(
    "\x1b[32m{}\x1b[0m\r\n{}\r\nlive\r\nprompt",
    "a".repeat(25),
    lines.join("\r\n")
  ))?;
  let current = fixture.current()?;
  let physical = current.physical_history.as_ref().unwrap();
  assert!(physical.end > 64 * 1024);
  let mut file = OpenOptions::new()
    .append(true)
    .open(fixture.directory(false).join(&physical.file))?;
  writeln!(file, "uncommitted junk")?;
  let preview = read_view(&fixture, CacheView::Preview)?;
  assert_eq!(preview.history, lines[lines.len() - 64..]);
  assert!(preview.history_deferred && preview.rows.is_none());
  assert!(!preview.history_gap && !preview.history_limited);
  assert_eq!(preview.history_generation, Some(0));

  let expanded = read_view(&fixture, CacheView::Scrollback)?;
  assert_eq!(expanded.checkpoint, preview.checkpoint);
  assert_eq!(expanded.history_generation, preview.history_generation);
  assert!(expanded.history.is_empty() && !expanded.history_deferred);
  let rows = expanded.rows.unwrap();
  assert_eq!(rows.len(), 2302);
  assert!(rows[0].wrapped && !rows[0].styles.is_empty());
  assert_eq!(
    ctmux_proto::normalize_history_rows(&rows),
    reopen(&fixture)?.history
  );
  Ok(())
}

#[test]
fn a_preview_skips_older_records_without_weakening_full_reads() -> io::Result<()> {
  let fixture = saved(&format!("{}prompt", "before\r\n".repeat(2200)))?;
  let physical = fixture.current()?.physical_history.unwrap();
  assert!(physical.end > 64 * 1024);
  let mut file = OpenOptions::new()
    .write(true)
    .open(fixture.directory(false).join(&physical.file))?;
  file.write_all(b"invalid")?;
  let preview = read_view(&fixture, CacheView::Preview)?;
  assert!(preview.history_deferred);
  assert_eq!(preview.history.len(), 64);
  assert!(read_view(&fixture, CacheView::Scrollback).is_err());
  assert!(reopen(&fixture).is_err());
  Ok(())
}

#[test]
fn preview_bounds_utf8_bytes_and_preserves_line_only_cache_on_demand() -> io::Result<()> {
  let fixture = Fixture::new();
  let line = "界".repeat(1000);
  fixture.checkpoint(7, "screen", &[line.as_str(); 64])?;
  let preview = read_view(&fixture, CacheView::Preview)?;
  assert_eq!(preview.history, vec![line.as_str(); 5]);
  assert!(preview.history_deferred && !preview.history_gap);
  let expanded = read_view(&fixture, CacheView::Scrollback)?;
  assert_eq!(expanded.history, vec![line; 64]);
  assert!(!expanded.history_deferred && expanded.rows.is_none());
  let long = "x".repeat(17_000);
  fixture.checkpoint(8, "screen", &["older", &long])?;
  let preview = read_view(&fixture, CacheView::Preview)?;
  assert!(preview.history_deferred && preview.history.is_empty());
  assert_eq!(
    read_view(&fixture, CacheView::Scrollback)?.history,
    ["older", &long]
  );
  Ok(())
}

#[test]
fn interrupted_sync_preserves_the_full_file_until_verified_replay_commits() -> io::Result<()> {
  let lines: Vec<_> = (1..=2300).map(|n| format!("Codex task {n}")).collect();
  let text = lines.join("\r\n");
  let fixture = saved(&format!("{text}\r\nold\r\nprompt"))?;
  let directory = fixture.directory(false);
  let old = directory.join(fixture.current()?.physical_history.unwrap().file);
  let original = fs::read(&old)?;
  let (checkpoint, synced) = checkpoint_pair(
    &format!("{text}\r\nadded\r\nlive\r\nprompt"),
    200,
    "next",
    0,
  )?;
  fixture.store.apply(&fixture.identity, &checkpoint)?;
  let preview = reopen(&fixture)?;
  assert_eq!(preview.history, lines);
  let tail = read_view(&fixture, CacheView::Preview)?;
  assert!(tail.history_deferred && tail.history_gap);
  assert_eq!(tail.history, lines[lines.len() - 64..]);
  let pending = read_view(&fixture, CacheView::Scrollback)?;
  assert!(pending.rows.is_none() && pending.history_gap);
  assert_eq!(pending.history, lines);
  assert_eq!(preview.history_generation, Some(0));
  assert!(preview.history_gap);
  assert_eq!(preview.checkpoint.sequence, 200);
  assert!(String::from_utf8_lossy(&preview.checkpoint.payload).contains("live"));

  let end = fixture.output(200, "\r\nnew output")?;
  let pending = reopen(&fixture)?;
  let mut expected = lines;
  expected.push("live".into());
  assert_eq!(pending.history, expected);
  assert_eq!(pending.checkpoint.sequence, end);
  assert_eq!(fs::read(&old)?, original);
  let mut incomplete = synced.clone();
  if let AttachmentEvent::HistoryReady { rows, .. } = &mut incomplete {
    *rows = rows[..rows.len() - 1].into();
  }
  assert!(fixture.store.apply(&fixture.identity, &incomplete).is_err());
  assert_eq!(reopen(&fixture)?.history, expected);
  assert_eq!(fs::read(&old)?, original);
  let store = CacheStore::new(fixture.store.directory.clone());
  store.apply(&fixture.identity, &synced)?;
  store.apply(&fixture.identity, &synced)?;
  let committed = reopen(&fixture)?;
  expected.insert(2300, "added".into());
  assert_eq!(committed.history, expected);
  assert_eq!(committed.checkpoint, pending.checkpoint);
  assert!(!committed.history_gap);
  assert!(!old.exists());
  assert_eq!(fs::read_dir(directory)?.count(), 2);
  Ok(())
}

#[test]
fn retries_keep_one_saved_file_and_can_reuse_it_by_exact_hash() -> io::Result<()> {
  let text = "first\r\nsecond\r\nold\r\nprompt";
  let fixture = saved(text)?;
  let directory = fixture.directory(false);
  let old = fixture.current()?.physical_history.unwrap().file;
  let (pending, late) = checkpoint_pair("other\r\nnew\r\nprompt", 200, "slow", 0)?;
  fixture.store.apply(&fixture.identity, &pending)?;
  fixture.store.mark_history_gap(&fixture.identity)?;
  let (retry, also_late) = checkpoint_pair("other\r\nnew\r\nprompt", 201, "retry", 0)?;
  fixture.store.apply(&fixture.identity, &retry)?;
  fixture.store.apply(&fixture.identity, &late)?;
  assert_eq!(reopen(&fixture)?.history, ["first", "second"]);
  assert_eq!(fs::read_dir(&directory)?.count(), 3);
  let (matched, _) = checkpoint_pair(text, 202, "matched", 0)?;
  fixture.store.apply(&fixture.identity, &matched)?;
  fixture.store.apply(&fixture.identity, &also_late)?;
  let current = fixture.current()?;
  assert!(current.history_synced);
  assert!(current.retained_history.is_none());
  assert_eq!(current.physical_history.unwrap().file, old);
  assert_eq!(fs::read_dir(directory)?.count(), 2);
  assert_eq!(reopen(&fixture)?.checkpoint.sequence, 202);
  Ok(())
}

#[test]
fn a_clear_rewind_or_new_generation_cannot_resurrect_retained_rows() -> io::Result<()> {
  for kind in ["\x1b[3J", "\x1bc", "rewind", "generation", "empty"] {
    let fixture = saved("private\r\nold\r\nprompt")?;
    let old = fixture
      .directory(false)
      .join(fixture.current()?.physical_history.unwrap().file);
    let (pending, late) = checkpoint_pair("other\r\nnew\r\nprompt", 200, "slow", 0)?;
    fixture.store.apply(&fixture.identity, &pending)?;
    assert_eq!(reopen(&fixture)?.history, ["private"]);
    match kind {
      "rewind" => {
        let (restart, _) = checkpoint_pair("restarted\r\nnew\r\nprompt", 10, "restart", 0)?;
        fixture.store.apply_from_attachment(
          &fixture.identity,
          &restart,
          &mut CacheWriteScope::new(Some(200)),
        )?;
      }
      "generation" | "empty" => {
        let (next, _) = if kind == "empty" {
          checkpoint_pair("prompt", 300, "empty", 0)?
        } else {
          checkpoint_pair("cleared\r\nnew\r\nprompt", 300, "clear", 1)?
        };
        fixture.store.apply(&fixture.identity, &next)?;
      }
      clear => {
        fixture.output(200, clear)?;
      }
    }
    fixture.store.apply(&fixture.identity, &late)?;
    assert!(
      !reopen(&fixture)?
        .history
        .iter()
        .any(|line| line.contains("private"))
    );
    assert!(!old.exists());
  }
  Ok(())
}

#[test]
fn archive_during_sync_preserves_styles_and_separates_the_old_wrapped_line() -> io::Result<()> {
  let fixture = saved("\x1b[31mred\x1b[0m\r\n12345678901234567890continued\r\nlast")?;
  let (pending, _) = checkpoint_pair("seed\r\nlive\r\nprompt", 200, "slow", 0)?;
  fixture.store.apply(&fixture.identity, &pending)?;
  fixture.output(200, "\r\nnew")?;
  let archive = fixture.archive()?;
  assert!(archive.history_gap);
  assert_eq!(
    archive.lines,
    ["red", "12345678901234567890", "live", "prompt", "new"]
  );
  assert_eq!(archive.styles[0].line, 0);
  Ok(())
}

#[test]
fn a_gap_or_resize_before_the_first_pending_checkpoint_keeps_the_saved_rows() -> io::Result<()> {
  for resize in [false, true] {
    let fixture = saved("first\r\nsecond\r\nold\r\nprompt")?;
    if resize {
      fixture.store.apply(
        &fixture.identity,
        &AttachmentEvent::PtyGeometryChanged {
          observed_sequence: 100,
          terminal_size: TerminalSize {
            columns: 30,
            ..fixture.identity.terminal_size.clone()
          },
        },
      )?;
    } else {
      fixture.store.mark_history_gap(&fixture.identity)?;
    }
    let (pending, synced) = checkpoint_pair("next\r\nscreen\r\nprompt", 200, "next", 0)?;
    fixture.store.apply(&fixture.identity, &pending)?;
    let preview = reopen(&fixture)?;
    assert_eq!(preview.history, ["first", "second"]);
    assert_eq!(preview.history_generation, Some(0));
    assert!(preview.history_gap);
    fixture.store.apply(&fixture.identity, &synced)?;
    assert_eq!(reopen(&fixture)?.history, ["next"]);
  }
  Ok(())
}

#[test]
fn rotation_cannot_revive_a_corrupt_or_missing_saved_file() -> io::Result<()> {
  for missing in [false, true] {
    let fixture = saved("first\r\nsecond\r\nold\r\nprompt")?;
    let directory = fixture.directory(false);
    let old = directory.join(fixture.current()?.physical_history.unwrap().file);
    let (pending, synced) = checkpoint_pair("next\r\nseed\r\nlive\r\nprompt", 200, "slow", 0)?;
    fixture.store.apply(&fixture.identity, &pending)?;
    if missing {
      fs::remove_file(&old)?;
    } else {
      fs::write(&old, fs::read_to_string(&old)?.replace("second", "broken"))?;
    }
    assert_eq!(reopen(&fixture)?.history, ["seed"]);
    trim_live_history(&directory, 1)?;
    assert!(fixture.current()?.retained_history.is_none());
    let preview = reopen(&fixture)?;
    assert_eq!(preview.history, if missing { vec![] } else { vec!["seed"] });
    fixture.store.apply(&fixture.identity, &synced)?;
    assert_eq!(reopen(&fixture)?.history, ["next", "seed"]);
  }
  Ok(())
}

#[test]
fn rotation_reclaims_oldest_saved_rows_before_seed_or_replay() -> io::Result<()> {
  let fixture = saved("first\r\nsecond\r\nold\r\nprompt")?;
  let directory = fixture.directory(false);
  let (pending, synced) = checkpoint_pair("third\r\nfourth\r\nnew\r\nprompt", 200, "slow", 0)?;
  fixture.store.apply(&fixture.identity, &pending)?;
  fixture.output(200, "\r\nend")?;
  trim_live_history(&directory, 1)?;
  assert_eq!(reopen(&fixture)?.history, ["second", "new"]);
  fixture.store.apply(&fixture.identity, &synced)?;
  assert_eq!(reopen(&fixture)?.history, ["third", "fourth", "new"]);
  let (pending, _) = checkpoint_pair("fifth\r\nscreen\r\nprompt", 300, "last", 0)?;
  fixture.store.apply(&fixture.identity, &pending)?;
  trim_live_history(&directory, u64::MAX)?;
  assert_eq!(reopen(&fixture)?.history, Vec::<String>::new());
  assert!(fixture.current()?.retained_history.is_none());
  Ok(())
}

#[test]
fn shallow_refresh_after_contiguous_output_preserves_the_local_offline_prefix() -> io::Result<()> {
  for change in [
    "same",
    "gap",
    "generation",
    "suffix",
    "screen",
    "trim",
    "corrupt",
  ] {
    let fixture = saved("older\r\nsame\r\nscreen\r\nprompt")?;
    let sequence = fixture.output(100, "\r\nmore")?;
    let saved = fixture.current()?.physical_history.unwrap();
    assert_eq!(saved.rows, 3);
    let tail = match change {
      "suffix" => "other\r\nprompt\r\nmore",
      "screen" => "screen\r\nprompt\r\nnew",
      _ => "screen\r\nprompt\r\nmore",
    };
    let (mut replace, ready) = checkpoint_pair(
      tail,
      sequence + u64::from(change == "gap"),
      "short",
      u64::from(change == "generation"),
    )?;
    let AttachmentEvent::Replace {
      history_manifest: Some(manifest),
      ..
    } = &mut replace
    else {
      unreachable!()
    };
    manifest.deferred_rows = if change == "trim" { 1 } else { 2 };
    if change == "corrupt" {
      let mut file = OpenOptions::new()
        .write(true)
        .open(fixture.directory(false).join(&saved.file))?;
      file.write_all(b"invalid")?;
    }
    fixture.store.apply(&fixture.identity, &replace)?;
    fixture.store.apply(&fixture.identity, &ready)?;
    let expanded = read_view(&fixture, CacheView::Scrollback)?;
    let rows = expanded.rows.unwrap();
    let expected = match change {
      "same" => vec!["older", "same", "screen"],
      "suffix" => vec!["other"],
      _ => vec!["screen"],
    };
    assert_eq!(
      ctmux_proto::normalize_history_rows(&rows),
      expected,
      "{change}"
    );
    assert_eq!(fixture.archive()?.history_gap, change != "same");
  }
  Ok(())
}

#[test]
fn shallow_window_preserves_a_verified_deeper_projection_only_at_the_same_base() -> io::Result<()> {
  for (generation, sequence, keep) in [(0, 100, true), (1, 100, false), (0, 101, false)] {
    let fixture = saved("older\r\nsame\r\nscreen\r\nprompt")?;
    let (mut replace, ready) =
      checkpoint_pair("same\r\nscreen\r\nprompt", sequence, "short", generation)?;
    let AttachmentEvent::Replace {
      history_manifest: Some(manifest),
      ..
    } = &mut replace
    else {
      unreachable!()
    };
    manifest.deferred_rows = 1;
    fixture.store.apply(&fixture.identity, &replace)?;
    fixture.store.apply(&fixture.identity, &ready)?;
    let saved = reopen(&fixture)?;
    assert!(!saved.history_gap && !saved.history_limited);
    assert_eq!(
      saved.history,
      if keep {
        vec!["older", "same"]
      } else {
        vec!["same"]
      }
    );
    assert_eq!(fixture.archive()?.history_gap, !keep);
  }
  Ok(())
}
