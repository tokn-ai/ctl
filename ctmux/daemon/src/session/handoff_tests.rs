#![cfg(any(target_os = "macos", target_os = "linux"))]

use super::{
  NewTerminal, SessionEvent, SessionManager, Terminal, TerminalOwner, TerminalPty, TerminalState,
  UnixChild, UnixPty, UnixWorkers, checkpoint::CheckpointLimits, lock, start_session_workers,
};
use ctmux_process_info::{Inspector, ProcessInfo};
use ctmux_proto::{CommandSpec, TerminalSize};
use nix::{
  sys::signal::{Signal, killpg},
  unistd::Pid,
};
use rustix::io::{FdFlags, fcntl_setfd};
use serde::{Deserialize, Serialize};
use std::{
  fs::{self, File},
  io::{ErrorKind, Write as _},
  os::{
    fd::{AsRawFd as _, RawFd},
    unix::{
      fs::{DirBuilderExt as _, OpenOptionsExt as _},
      process::CommandExt as _,
    },
  },
  path::{Path, PathBuf},
  process::{Child, Command},
  sync::Arc,
  thread,
  time::{Duration, Instant},
};
use tokio::sync::broadcast;

const HELPER_TEST: &str = "session::handoff_tests::exec_fixture";
const FIXTURE_DIRECTORY: &str = "CTMUXD_WORKER_HANDOFF_TEST_DIRECTORY";
const FIXTURE_MODE: &str = "CTMUXD_WORKER_HANDOFF_TEST_MODE";
const SESSION_NAME: &str = "worker-handoff";
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(40);
const JOURNAL_BYTES: usize = 16 * 1024;
const CHECKPOINT_BYTES: usize = 1024 * 1024;
const BEFORE: &[u8] = b"line:01\r\nline:02\r\nline:03\r\nline:04\r\nline:05\r\nline:06\r\nline:07\r\nline:08\r\npartial:\xf0\x9f";
const BUFFERED: &[u8] = b"\x8c\x8a\r\nline:09\r\nline:10\r\n";
const AFTER: &[u8] = b"input:handoff-nonce\r\nsize:7 46\r\nline:11\r\nline:12\r\n";
const SHELL_PROGRAM: &str = r#"
stty -opost -echo || exit 90
original_tty=$(tty) || exit 91
printf 'line:01\r\nline:02\r\nline:03\r\nline:04\r\nline:05\r\nline:06\r\nline:07\r\nline:08\r\npartial:\360\237'
while [ ! -f release ]; do sleep 0.1; done
printf '\214\212\r\nline:09\r\nline:10\r\n'
: > buffered
IFS= read -r input || exit 92
[ "$(tty)" = "$original_tty" ] || exit 93
size=$(stty size) || exit 94
printf 'input:%s\r\nsize:%s\r\nline:11\r\nline:12\r\n' "$input" "$size"
exit 37
"#;

#[derive(Deserialize, Serialize)]
struct ShellIdentity {
  daemon_pid: u32,
  shell_pid: u32,
  start_time: u64,
}

impl ShellIdentity {
  fn process(&self) -> Option<ProcessInfo> {
    let shell = Inspector::new(self.shell_pid)
      .ok()?
      .inspect(None)
      .ok()?
      .shell;
    (shell.identity.start_time == self.start_time).then_some(shell)
  }
}

#[derive(Deserialize, Serialize)]
struct SavedTerminal {
  terminal_id: String,
  terminal_created_at_ms: u64,
  session_id: String,
  view_id: String,
  session_created_at_ms: u64,
  inherited_pty: RawFd,
}

struct Fixture {
  directory: PathBuf,
  actor: Option<Child>,
}

impl Fixture {
  fn start(mode: &str) -> Self {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ctmux-worker-handoff");
    fs::create_dir_all(&root).unwrap();
    let directory = root.join(uuid::Uuid::new_v4().simple().to_string());
    fs::DirBuilder::new()
      .mode(0o700)
      .create(&directory)
      .unwrap();
    let mut fixture = Self {
      directory,
      actor: None,
    };
    let log = private_file(&fixture.directory.join("actor.log"));
    fixture.actor = Some(
      helper_command(&fixture.directory, mode)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap(),
    );
    fixture
  }

  fn finish(&mut self) {
    let actor = self.actor.as_mut().unwrap();
    let deadline = Instant::now() + FIXTURE_TIMEOUT;
    let status = loop {
      if let Some(status) = actor.try_wait().unwrap() {
        break status;
      }
      assert!(
        Instant::now() < deadline,
        "handoff fixture timed out\n{}",
        fs::read_to_string(self.directory.join("actor.log")).unwrap()
      );
      thread::sleep(Duration::from_millis(5));
    };
    assert!(
      status.success() && self.directory.join("complete").is_file(),
      "handoff fixture did not finish ({status})\n{}",
      fs::read_to_string(self.directory.join("actor.log")).unwrap()
    );
    let shell: ShellIdentity = read_metadata(&self.directory.join("shell.json"));
    assert_eq!(shell.daemon_pid, actor.id());
    assert!(shell.process().is_none(), "fixture left its shell running");
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    if let Some(actor) = &mut self.actor {
      if let Some(shell) = fs::read(self.directory.join("shell.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ShellIdentity>(&bytes).ok())
        .filter(|identity| identity.daemon_pid == actor.id())
        .and_then(|identity| identity.process())
        && shell.process_group == shell.identity.pid
      {
        let group = Pid::from_raw(i32::try_from(shell.process_group).unwrap());
        let _ = killpg(group, Signal::SIGKILL);
      }
      if actor.try_wait().ok().flatten().is_none() {
        let _ = actor.kill();
        let _ = actor.wait();
      }
    }
    let _ = fs::remove_dir_all(&self.directory);
  }
}

#[test]
fn live_session_workers_continue_after_exec() {
  Fixture::start("capture").finish();
}

#[test]
fn live_session_workers_resume_after_failed_exec() {
  Fixture::start("failed-exec").finish();
}

#[test]
#[ignore = "subprocess entry point for the production worker handoff fixture"]
fn exec_fixture() {
  let Some(directory) = std::env::var_os(FIXTURE_DIRECTORY).map(PathBuf::from) else {
    return;
  };
  match std::env::var(FIXTURE_MODE).unwrap().as_str() {
    "capture" => capture(&directory, false),
    "failed-exec" => capture(&directory, true),
    "restore" => restore(&directory),
    mode => panic!("unexpected handoff fixture mode {mode}"),
  }
}

fn helper_command(directory: &Path, mode: &str) -> Command {
  let mut command = Command::new(std::env::current_exe().unwrap());
  command
    .args(["--exact", HELPER_TEST, "--ignored", "--nocapture"])
    .env_clear()
    .env("PATH", "/usr/bin:/bin")
    .env("HOME", directory)
    .env(FIXTURE_DIRECTORY, directory)
    .env(FIXTURE_MODE, mode)
    .current_dir(directory);
  command
}

fn capture(directory: &Path, fail_exec: bool) {
  let manager = create_manager(directory);
  let terminal = manager
    .create(
      Some(SESSION_NAME.into()),
      Some(CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), SHELL_PROGRAM.into()],
      }),
      None,
      start_size(),
    )
    .unwrap();
  let shell = Inspector::new(terminal.child.pid())
    .unwrap()
    .inspect(None)
    .unwrap()
    .shell;
  assert_eq!(shell.parent_pid, std::process::id());
  let identity = ShellIdentity {
    daemon_pid: shell.parent_pid,
    shell_pid: shell.identity.pid,
    start_time: shell.identity.start_time,
  };
  write_metadata(&directory.join("shell.json"), &identity);

  let events = terminal.subscribe_events().unwrap();
  capture_and_exec(directory, &terminal, fail_exec);
  verify_continuation(directory, &manager, &terminal, &identity, events);
}

fn capture_and_exec(directory: &Path, terminal: &Terminal, fail_exec: bool) {
  wait_until("shell prefix to reach the journal", || {
    terminal.info().next_sequence >= BEFORE.len() as u64
  });
  let _writer = terminal.writer.try_lock().unwrap();
  let _parked = terminal.workers.park(IO_TIMEOUT).unwrap();
  let _publication = terminal.shell_state_publisher.begin();
  // The shell writes these bytes after both workers have acknowledged parking,
  // so the successor must recover them from the original PTY rather than replay.
  drop(private_file(&directory.join("release")));
  wait_until("shell to write while the reader is parked", || {
    directory.join("buffered").is_file()
  });
  let checkpoint = {
    let state = lock(&terminal.state);
    assert_eq!(journal_bytes(&state, 0), BEFORE);
    assert_eq!(state.pending_input, b"\xf0\x9f");
    state.encode_runtime_checkpoint(CHECKPOINT_BYTES).unwrap()
  };
  private_file(&directory.join("terminal.state"))
    .write_all(&checkpoint)
    .unwrap();

  let staged_pty = lock(&terminal.master)
    .as_ref()
    .unwrap()
    .stage_for_exec()
    .unwrap();
  let owner = lock(&terminal.owner).clone();
  write_metadata(
    &directory.join("handoff.json"),
    &SavedTerminal {
      terminal_id: terminal.id.clone(),
      terminal_created_at_ms: terminal.created_at_ms,
      session_id: owner.session_id,
      view_id: owner.view_id,
      session_created_at_ms: owner.created_at_ms,
      inherited_pty: staged_pty.as_raw_fd(),
    },
  );
  fcntl_setfd(&staged_pty, FdFlags::empty()).unwrap();
  if fail_exec {
    let error = Command::new(directory.join("missing-executable")).exec();
    assert_eq!(error.kind(), ErrorKind::NotFound);
  } else {
    let error = helper_command(directory, "restore").exec();
    panic!("could not exec handoff successor: {error}");
  }
}

fn restore(directory: &Path) {
  let shell: ShellIdentity = read_metadata(&directory.join("shell.json"));
  assert_eq!(shell.daemon_pid, std::process::id());
  assert!(
    shell
      .process()
      .is_some_and(|process| process.parent_pid == shell.daemon_pid),
    "original shell did not survive exec"
  );
  let saved: SavedTerminal = read_metadata(&directory.join("handoff.json"));
  let checkpoint = fs::read(directory.join("terminal.state")).unwrap();
  let state = TerminalState::decode_runtime_checkpoint(
    &checkpoint,
    CheckpointLimits {
      max_encoded_bytes: CHECKPOINT_BYTES,
      max_journal_bytes: JOURNAL_BYTES,
      vt: avt::StateLimits::default(),
    },
  )
  .unwrap();
  assert_eq!(journal_bytes(&state, 0), BEFORE);
  assert_eq!(state.pending_input, b"\xf0\x9f");

  let master = UnixPty::adopt_inherited(saved.inherited_pty).unwrap();
  let child = UnixChild::new(shell.shell_pid).unwrap();
  let writer = Box::new(master.try_clone_writer().unwrap());
  let (workers, reader) = UnixWorkers::new(master.try_clone_reader().unwrap()).unwrap();
  let manager = create_manager(directory);
  let terminal_id = saved.terminal_id.clone();
  let terminal = Arc::new(Terminal::new(
    &manager.inner,
    NewTerminal {
      id: saved.terminal_id,
      name: SESSION_NAME.into(),
      initial_working_directory: None,
      managed: false,
      owner: TerminalOwner {
        created_at_ms: saved.session_created_at_ms,
        session_id: saved.session_id.clone(),
        view_id: saved.view_id.clone(),
        name: SESSION_NAME.into(),
      },
      created_at_ms: saved.terminal_created_at_ms,
      process_observation_enabled: false,
    },
    state,
    TerminalPty {
      master,
      writer,
      child,
      workers,
      shell_reporter: None,
    },
  ));
  manager
    .reserve_name(Some(SESSION_NAME.into()))
    .unwrap()
    .commit(terminal_id, Arc::clone(&terminal), None)
    .unwrap();
  assert!(Arc::ptr_eq(
    &terminal,
    &manager.resolve(&saved.session_id).unwrap()
  ));
  assert_eq!(terminal.info().view_id, saved.view_id);

  let events = terminal.subscribe_events().unwrap();
  start_session_workers(reader, &terminal, &manager.inner).unwrap();
  verify_continuation(directory, &manager, &terminal, &shell, events);
}

fn verify_continuation(
  directory: &Path,
  manager: &SessionManager,
  terminal: &Terminal,
  shell: &ShellIdentity,
  mut events: broadcast::Receiver<SessionEvent>,
) {
  wait_until("reader to drain bytes from the original PTY", || {
    terminal.info().next_sequence >= (BEFORE.len() + BUFFERED.len()) as u64
  });
  assert_eq!(
    journal_bytes(&lock(&terminal.state), BEFORE.len() as u64),
    BUFFERED
  );

  let attachment = terminal.create_attachment(true, true);
  assert!(attachment.leases.input.owned_by_client && attachment.leases.layout.owned_by_client);
  terminal
    .resize(&attachment.attachment_id, end_size())
    .unwrap();
  terminal
    .write_input(&attachment.attachment_id, b"handoff-nonce\n")
    .unwrap();
  wait_until("original shell exit to be published", || {
    while let Ok(event) = events.try_recv() {
      if let SessionEvent::Ended { exit_code } = event {
        assert_eq!(exit_code, Some(37));
        return true;
      }
    }
    false
  });
  wait_until("ended terminal to leave the registry", || {
    manager.session_count() == 0
  });
  assert_eq!(terminal.subscribe_events().unwrap_err(), Some(37));
  assert_eq!(
    events.try_recv().unwrap_err(),
    broadcast::error::TryRecvError::Empty
  );
  assert!(
    shell.process().is_none(),
    "the waiter did not reap the shell"
  );
  assert_output(&lock(&terminal.state));
  drop(private_file(&directory.join("complete")));
}

fn assert_output(actual: &TerminalState) {
  let restart_sequence = BEFORE.len() as u64;
  assert_eq!(journal_bytes(actual, 0), [BEFORE, BUFFERED, AFTER].concat());
  assert_eq!(
    journal_bytes(actual, restart_sequence),
    [BUFFERED, AFTER].concat()
  );

  let mut expected = TerminalState::new(
    start_size(),
    JOURNAL_BYTES,
    super::TERMINAL_HISTORY_CAPACITY_BYTES,
  );
  expected.append_output(BEFORE, 1);
  expected.append_output(BUFFERED, 1);
  assert!(expected.resize(end_size()));
  expected.append_output(AFTER, 1);
  assert_eq!(actual.terminal_size, end_size());
  assert_eq!(actual.geometry_revision, expected.geometry_revision);
  assert_eq!(actual.terminal.text(), expected.terminal.text());
  assert_eq!(actual.history.lines, expected.history.lines);
  assert!(!actual.history.lines.is_empty());
  assert_eq!(actual.pending_input.as_slice(), b"");
}

fn journal_bytes(state: &TerminalState, start: u64) -> Vec<u8> {
  let journal = state.journal.snapshot_from(Some(start)).unwrap();
  assert_eq!(journal.replay_from, start);
  assert!(!journal.history_gap);
  let mut next = start;
  let mut bytes = Vec::new();
  for chunk in journal.chunks {
    assert_eq!(chunk.sequence_start, next);
    next = chunk.sequence_end();
    bytes.extend(chunk.data);
  }
  assert_eq!(next, journal.next_sequence);
  bytes
}

fn create_manager(directory: &Path) -> SessionManager {
  SessionManager::new(directory.to_owned(), JOURNAL_BYTES, 1)
}

fn start_size() -> TerminalSize {
  TerminalSize {
    columns: 34,
    rows: 3,
    ..TerminalSize::default()
  }
}

fn end_size() -> TerminalSize {
  TerminalSize {
    columns: 46,
    rows: 7,
    ..TerminalSize::default()
  }
}

fn wait_until(reason: &str, mut condition: impl FnMut() -> bool) {
  let deadline = Instant::now() + IO_TIMEOUT;
  while !condition() {
    assert!(Instant::now() < deadline, "timed out waiting for {reason}");
    thread::sleep(Duration::from_millis(5));
  }
}

fn private_file(path: &Path) -> File {
  File::options()
    .create_new(true)
    .write(true)
    .mode(0o600)
    .open(path)
    .unwrap()
}

fn read_metadata<T: serde::de::DeserializeOwned>(path: &Path) -> T {
  serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn write_metadata(path: &Path, value: &impl Serialize) {
  serde_json::to_writer(private_file(path), value).unwrap();
}
