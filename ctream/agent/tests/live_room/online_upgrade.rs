use super::{AGENT, Daemon, Host, LIMIT, LiveAction, LiveEvent, Target, Watcher, publish};
use serde_json::Value;
use std::{
  fs,
  io::{self, Read as _},
  path::Path,
  process::Stdio,
  time::{Duration, Instant},
};
use uuid::Uuid;

const CANDIDATE: &str = "startup-candidate";

// Record each real candidate bootstrap before entering its production path.
pub(super) fn run_fixture_build(directory: &Path) -> io::Result<()> {
  let standby = std::env::args().any(|arg| arg == "standby");
  let executable = std::env::current_exe()?.canonicalize()?;
  if executable.file_stem().and_then(|name| name.to_str()) == Some(CANDIDATE) {
    let retry = std::env::var("CTREAM_DAEMON_STARTUP_TICKET").ok();
    let phase = if standby {
      let ticket = std::env::var("CTREAM_DAEMON_UPGRADE_TICKET").map_err(io::Error::other)?;
      format!("standby {ticket}")
    } else if let Some(ticket) = &retry {
      format!("retry {ticket}")
    } else {
      String::from("cold")
    };
    fs::write(
      directory
        .join("candidate-launches")
        .join(std::process::id().to_string()),
      phase,
    )?;
    if retry.is_some() {
      let gate = fs::File::open(directory.join("retry.lock"))?;
      gate.lock()?;
    }
  }
  if standby {
    ctream_agent::daemon::standby()
  } else {
    ctream_agent::daemon::run_daemon()
  }
}

fn recorded_launches(directory: &Path) -> io::Result<Vec<String>> {
  let mut launches = fs::read_dir(directory.join("candidate-launches"))?
    .map(|entry| fs::read_to_string(entry?.path()))
    .collect::<io::Result<Vec<_>>>()?;
  launches.sort();
  Ok(launches)
}

fn wait_for<T>(mut check: impl FnMut() -> io::Result<Option<T>>, message: &str) -> io::Result<T> {
  let until = Instant::now() + LIMIT;
  loop {
    if let Some(value) = check()? {
      return Ok(value);
    }
    assert!(Instant::now() < until, "{message}");
    std::thread::sleep(Duration::from_millis(10));
  }
}

fn assert_selected(status: &Value, executable: &Path) -> io::Result<()> {
  assert_eq!(
    fs::canonicalize(status["selected_executable"].as_str().unwrap())?,
    executable,
    "{status}"
  );
  Ok(())
}

enum Startup {
  CrashLoop,
  SuccessfulRetry,
  LostSupervisor,
}

fn exercise_startup(startup: Startup) -> io::Result<()> {
  let retry_succeeds = matches!(startup, Startup::SuccessfulRetry);
  let host = Host::new()?;
  let previous = std::env::current_exe()?.canonicalize()?;
  let candidate = host
    .directory
    .join(format!("{CANDIDATE}{}", std::env::consts::EXE_SUFFIX));
  fs::copy(&previous, &candidate)?;
  let candidate = candidate.canonicalize()?;
  fs::create_dir(host.directory.join("candidate-launches"))?;
  let parent = fs::File::create_new(host.directory.join("rescue-parent.lock"))?;
  parent.lock()?;
  let gate = fs::File::create_new(host.directory.join("retry.lock"))?;
  gate.lock()?;
  let guarded = |exe: &Path| {
    let mut cmd = host.agent(exe);
    cmd.env("CTREAM_TEST_RECOVERY_DAEMON", "1");
    cmd
  };
  let mut stable = guarded(&previous);
  if !retry_succeeds {
    stable.env("CTREAM_TEST_DAEMON_FAIL_STARTUP", &candidate);
  }
  let original_log_path = host.directory.join("original.log");
  let original_log = fs::File::create_new(&original_log_path)?;
  // The offline upgrade path establishes a known-good selection.
  let mut original = Daemon(
    stable
      .args(["daemon", "standby"])
      .stdout(original_log.try_clone()?)
      .stderr(original_log)
      .spawn()?,
  );
  let initial = host.wait_for(|s| s["pid"] == original.0.id())?;
  assert_selected(&initial, &previous)?;
  assert_eq!(initial["upgrade_format"], 2);
  // A desktop worker pins this fence through a gesture. Holding the same
  // fence makes the interval after SWITCH deterministic on every platform.
  let gesture = fs::File::open(host.directory.join("gestures.lock"))?;
  gesture.lock_shared()?;
  let viewer =
    |agent: &str| Watcher::open_with(guarded(AGENT.as_ref()), Target::X11(12), "x11-a", agent);
  let mut alice = viewer("alice");
  assert_eq!(alice.snapshot(), [alice.me.clone()]);
  let mut bob = viewer("bob");
  assert!(bob.snapshot().contains(&alice.me));
  assert_eq!(
    alice.next(),
    LiveEvent::Joined {
      participant: bob.me.clone()
    }
  );

  let mut operator = Daemon(
    guarded(AGENT.as_ref())
      .args(["daemon", "upgrade"])
      .arg(&candidate)
      .env("CTREAM_TEST_DAEMON_FAIL_STARTUP", &candidate)
      .stdout(Stdio::null())
      .stderr(Stdio::piped())
      .spawn()?,
  );
  let ticket = wait_for(
    || {
      let selection: Value =
        serde_json::from_slice(&fs::read(host.directory.join("selected.json"))?)?;
      if selection["previous_executable"].is_null() {
        return Ok(None);
      }
      Ok(Some(serde_json::from_value::<Uuid>(
        selection["ticket"].clone(),
      )?))
    },
    "candidate never prepared its checkpoint",
  )?;
  let image = host.directory.join(format!("handoff-{ticket}.json"));
  let click = publish(
    &mut alice,
    LiveAction::Click {
      point: [0.25, 0.75],
    },
  )?;
  let movement = publish(&mut alice, LiveAction::Move { point: [0.5, 0.25] })?;
  gesture.unlock()?;
  let attempts = vec![format!("retry {ticket}"), format!("standby {ticket}")];
  wait_for(
    || Ok((recorded_launches(&host.directory)? == attempts).then_some(())),
    "supervisor never launched exactly one retry",
  )?;
  // The retry has a ticket, but the previous build must still be available to
  // the supervisor until the candidate becomes authoritative.
  let selection: Value = serde_json::from_slice(&fs::read(host.directory.join("selected.json"))?)?;
  assert_eq!(
    fs::canonicalize(selection["previous_executable"].as_str().unwrap())?,
    previous
  );
  assert!(image.is_file());
  if matches!(startup, Startup::LostSupervisor) {
    // The retry budget is already spent. With the supervisor gone, the two
    // relays must elect a replacement that adopts that same durable decision.
    original.0.kill()?;
    original.0.wait()?;
  }
  gate.unlock()?;

  let exit = wait_for(|| operator.0.try_wait(), "upgrade CLI never returned")?;
  let mut message = String::new();
  operator
    .0
    .stderr
    .take()
    .unwrap()
    .read_to_string(&mut message)?;
  assert_eq!(exit.success(), retry_succeeds, "{message}");
  if !retry_succeeds {
    assert!(
      message.contains("previous daemon was restored"),
      "{message}"
    );
  }

  let active = host.wait_for(|s| {
    s["state"] == "running" && s["active_lanes"] == 2 && s["resuming_lanes"] == 0 && !image.exists()
  })?;
  let expected = if retry_succeeds {
    &candidate
  } else {
    &previous
  };
  assert_selected(&active, expected)?;
  assert_eq!(
    fs::canonicalize(active["executable"].as_str().unwrap())?,
    *expected
  );
  let same_pid = active["pid"] == original.0.id();
  let expect_same_pid = matches!(startup, Startup::CrashLoop);
  if same_pid != expect_same_pid {
    panic!(
      "expected same daemon PID: {expect_same_pid}; original PID: {}, status: {:?}; active PID: {}; original output:\n{}",
      original.0.id(),
      original.0.try_wait()?,
      active["pid"],
      fs::read_to_string(&original_log_path)?
    );
  }
  for event in [click, movement] {
    assert_eq!(alice.next(), event);
    assert_eq!(bob.next(), event);
  }
  let reply = publish(&mut bob, LiveAction::Click { point: [0.75, 0.5] })?;
  assert_eq!(alice.next(), reply);
  assert_eq!(bob.next(), reply);
  bob.close();
  assert_eq!(
    alice.next(),
    LiveEvent::Left {
      participant_id: bob.me.participant_id.clone()
    }
  );
  alice.close();
  assert_eq!(recorded_launches(&host.directory)?, attempts);

  // Stop the elected process and bootstrap again through an original viewer.
  // The persisted selection determines which executable serves the empty room.
  drop(original);
  parent.unlock()?;
  host.wait_for(|s| s["state"] == "offline")?;
  parent.lock()?;
  let mut cold = viewer("cold");
  assert_eq!(cold.snapshot(), [cold.me.clone()]);
  let restarted = host.status()?;
  assert_selected(&restarted, expected)?;
  assert_eq!(
    fs::canonicalize(restarted["executable"].as_str().unwrap())?,
    *expected
  );
  assert_ne!(restarted["generation"], active["generation"]);
  let mut expected_launches = attempts;
  if retry_succeeds {
    expected_launches.insert(0, "cold".into());
  }
  assert_eq!(recorded_launches(&host.directory)?, expected_launches);
  cold.close();
  parent.unlock()?;
  host.wait_for(|s| s["state"] == "offline")?;
  Ok(())
}

#[test]
fn crash_loop_restores_the_previous_build_and_both_viewer_lanes() -> io::Result<()> {
  exercise_startup(Startup::CrashLoop)
}

#[test]
fn successful_retry_preserves_both_viewer_lanes_and_promotes_the_candidate() -> io::Result<()> {
  exercise_startup(Startup::SuccessfulRetry)
}

#[test]
fn orphaned_retry_preserves_viewers_and_never_resets_the_budget() -> io::Result<()> {
  exercise_startup(Startup::LostSupervisor)
}
