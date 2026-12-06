//! Desktop admission for native pointer and keyboard gestures. Keep admission
//! from the first delivered down through the last release, including EOF cleanup.
use crate::{
  daemon::{Authority, Delegate},
  desktop_input::InputRequest,
};
use ctream_driver::{UnconfirmedDelivery, UnsupportedKey};
use ctream_proto::Target;
use ctream_proto::live::TurnError;
use std::{
  collections::BTreeSet,
  io::{self, BufRead, Read, Write},
  path::Path,
  sync::mpsc,
  time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
mod helper;
#[cfg(target_os = "macos")]
pub mod picker;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use helper::guard_with;
#[cfg(target_os = "linux")]
pub use helper::{LinuxHelperGuard, monitor_linux_helper};

const LINE_LIMIT: usize = 128;
pub const BATCH_LIMIT: usize = 256;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Mode {
  Legacy,
  Synchronized,
  Viewer { receipts: bool },
}

/// Platform-side fence, kept across held input and cleanup.
pub struct Gate {
  controller: Delegate,
  held: BTreeSet<(bool, String)>,
  active: bool,
  held_until: Option<Instant>,
}

impl Gate {
  pub fn delegated(target: Target, window: Option<&str>, key: &str) -> io::Result<Self> {
    Ok(Self {
      controller: Delegate::connect(target, window, key)?,
      active: false,
      held_until: None,
      held: BTreeSet::new(),
    })
  }
  #[cfg(target_os = "linux")]
  pub fn helper_guard(&mut self) -> io::Result<LinuxHelperGuard> {
    Ok(LinuxHelperGuard(self.controller.helper_handles()?))
  }
  pub fn finish(&mut self) -> io::Result<()> {
    if self.active {
      self.controller.finish()?;
      self.active = false;
    }
    Ok(())
  }
  fn begin(&mut self) -> io::Result<()> {
    if !self.active {
      self.controller.begin()?;
      self.active = true;
    }
    Ok(())
  }
  fn apply(
    &mut self,
    commands: &[String],
    dispatch: &mut impl FnMut(&[String]) -> io::Result<()>,
  ) -> io::Result<()> {
    if self.active {
      // A revoked worker can release its own held inputs. Any other edge
      // still needs permission, including an up for a key it never pressed.
      if !commands.iter().all(|line| {
        let mut words = line.split_ascii_whitespace();
        match (words.next(), words.next(), words.next()) {
          (Some("reset"), None, None) => true,
          (Some(kind @ ("button" | "key")), Some(code), Some("0")) => {
            self.held.contains(&(kind == "key", code.to_owned()))
          }
          _ => false,
        }
      }) {
        self.controller.check()?;
      }
    } else {
      self.begin()?;
    }
    if let Err(error) = dispatch(commands) {
      if UnsupportedKey::from_error(&error).is_some() && self.held.is_empty() {
        self.finish()?;
      }
      return Err(error);
    }
    update_held(&mut self.held, commands);
    if self.held.is_empty() {
      self.held_until = None;
      self.finish()?;
    } else {
      self.held_until.get_or_insert_with(|| {
        // The authority enforces the public hold/turn deadline. This inner
        // orphan watchdog also allows time for the down acknowledgement and
        // the final release batch on a maximum-duration synchronized hold.
        Instant::now()
          + Duration::from_millis(ctream_proto::live::MAX_TURN_MS)
          + Duration::from_secs(2)
      });
    }
    Ok(())
  }
  pub fn semantic(&mut self, apply: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    self.begin()?;
    let result = apply();
    result.and(self.finish())
  }
}

/// Track the same acknowledged edges in the daemon and in its independently fenced worker.
pub(crate) fn update_held(held: &mut BTreeSet<(bool, String)>, commands: &[String]) {
  for command in commands {
    let mut words = command.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
      (Some("reset"), None, None) => held.clear(),
      (Some(kind @ ("button" | "key")), Some(code), Some(edge)) => {
        let item = (kind == "key", code.to_owned());
        if edge == "1" {
          held.insert(item);
        } else {
          held.remove(&item);
        }
      }
      _ => {}
    }
  }
}

pub(crate) fn operation(lines: &[String]) -> &'static str {
  let mut kind = "move";
  for line in lines {
    let mut words = line.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
      (Some("button"), Some("4" | "5" | "6" | "7"), _) => return "scroll",
      (Some("button"), _, Some("1")) => return "pointer_down",
      (Some("button"), _, Some("0")) => return "pointer_up",
      (Some("key"), _, _) => kind = "press_keys",
      (Some("reset"), _, _) => kind = "reset",
      _ => {}
    }
  }
  kind
}
fn line(input: &mut impl BufRead) -> io::Result<Option<String>> {
  bounded_line(input, LINE_LIMIT)
}

fn bounded_line(input: &mut impl BufRead, limit: usize) -> io::Result<Option<String>> {
  let mut line = String::new();
  if input.take((limit + 1) as u64).read_line(&mut line)? == 0 {
    return Ok(None);
  }
  if line.len() > limit || !line.ends_with('\n') {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "incomplete or oversized input line",
    ));
  }
  Ok(Some(line))
}

pub(crate) fn validate_event(command: &str) -> io::Result<()> {
  validate_worker_event(command, false)
}

fn validate_worker_event(command: &str, relative_motion: bool) -> io::Result<()> {
  if command.len() > LINE_LIMIT
    || !command.ends_with('\n')
    || command[..command.len() - 1].contains(['\r', '\n'])
  {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "invalid native input line",
    ));
  }
  let mut words = command.split_ascii_whitespace();
  let operation = words.next();
  let valid = match operation {
    Some("reset") => words.next().is_none(),
    Some("move-relative") if relative_motion => {
      words.next().is_some_and(|v| v.parse::<i32>().is_ok())
        && words.next().is_some_and(|v| v.parse::<i32>().is_ok())
        && words.next().is_none()
    }
    Some("move") => {
      let coords: Vec<_> = words.collect();
      matches!(coords.len(), 2 | 4) && coords.iter().all(|s| s.parse::<u32>().is_ok())
    }
    Some("button") => {
      words.next().is_some_and(|s| s.parse::<u8>().is_ok())
        && matches!(words.next(), Some("0" | "1"))
        && words.next().is_none()
    }
    Some("key") => {
      words
        .next()
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        && matches!(words.next(), Some("0" | "1"))
        && words.next().is_none()
    }
    _ => false,
  };
  if valid {
    Ok(())
  } else {
    // Only include known command classes. Raw tokens can contain typed text.
    let detail = match operation {
      Some("sync") => "unexpected synchronization barrier",
      Some("move-relative") if !relative_motion => "relative motion requires a delegated worker",
      Some("move" | "move-relative") => "invalid pointer motion fields",
      Some("button") => "invalid button fields",
      Some("key") => "invalid key fields",
      Some("reset") => "unexpected reset arguments",
      Some(_) => "unrecognized command",
      None => "empty command",
    };
    Err(io::Error::new(
      io::ErrorKind::InvalidData,
      format!("unknown input event in agent input parser ({detail})"),
    ))
  }
}

enum Packet {
  Sync,
  Batch {
    commands: Vec<String>,
    scoped: bool,
    acknowledge: bool,
  },
  Acquire(u64),
  Release,
}

fn read_packet(
  mode: Mode,
  delegated: bool,
  input: &mut impl BufRead,
) -> io::Result<Option<Packet>> {
  let Some(command) = line(input)? else {
    return Ok(None);
  };
  if command == "sync\n" {
    match mode {
      Mode::Synchronized => return Ok(Some(Packet::Sync)),
      Mode::Legacy => {
        return Err(io::Error::new(
          io::ErrorKind::InvalidData,
          "unknown input event in agent legacy input (sync requires input-sync)",
        ));
      }
      Mode::Viewer { .. } => {}
    }
  }
  if !matches!(mode, Mode::Viewer { .. }) {
    validate_worker_event(&command, delegated && mode == Mode::Synchronized)?;
    let mut commands = vec![command];
    // SDKs fence complete actions. Avoid requesting admission and a
    // backend round-trip for each individual key in an already-admitted batch.
    let mut acknowledge = false;
    if delegated && mode == Mode::Synchronized {
      while commands.len() < BATCH_LIMIT {
        let Some(next) = line(input)? else { break };
        if next == "sync\n" {
          acknowledge = true;
          break;
        }
        validate_worker_event(&next, true)?;
        commands.push(next);
      }
    }
    return Ok(Some(Packet::Batch {
      commands,
      scoped: false,
      acknowledge,
    }));
  }
  let words: Vec<_> = command.split_ascii_whitespace().collect();
  let (count, scoped) = match words.as_slice() {
    ["take-turn", ttl] => {
      let ttl = ttl
        .parse::<u64>()
        .ok()
        .filter(|ttl| (1..=ctream_proto::live::MAX_TURN_MS).contains(ttl))
        .ok_or_else(|| io::Error::other("invalid turn duration"))?;
      return Ok(Some(Packet::Acquire(ttl)));
    }
    ["release-turn"] => return Ok(Some(Packet::Release)),
    ["batch", count] => (*count, false),
    ["batch", "turn", count] => (*count, true),
    _ => return Err(io::Error::other("invalid viewer input request")),
  };
  let count = count
    .parse::<usize>()
    .ok()
    .filter(|n| (1..=BATCH_LIMIT).contains(n))
    .ok_or_else(|| io::Error::other("invalid viewer input batch"))?;
  let mut commands = Vec::with_capacity(count);
  for _ in 0..count {
    let command = line(input)?.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    validate_event(&command)?;
    commands.push(command);
  }
  Ok(Some(Packet::Batch {
    commands,
    scoped,
    acknowledge: true,
  }))
}

/// Translate a retained native channel to complete daemon requests. Drivers
/// and their input state stay on the daemon side of this connection.
pub fn serve_controller(
  mode: Mode,
  mut authority: Authority,
  picker: Option<&str>,
  lease: Option<&str>,
  mut input: impl BufRead,
  output: &mut impl Write,
) -> io::Result<()> {
  let header = authority.prepare_raw(picker, lease)?;
  output.write_all(header.as_bytes())?;
  output.flush()?;
  let mut token: Option<String> = None;
  let result = (|| {
    while let Some(packet) = read_packet(mode, false, &mut input)? {
      let (reply, acknowledge) = match packet {
        Packet::Sync => (Ok(None), true),
        Packet::Acquire(ttl) => (
          authority.acquire(ttl).map(|id| {
            token = Some(id);
            None
          }),
          true,
        ),
        Packet::Release => (
          authority
            .release(token.take().as_deref().unwrap_or(""))
            .map(|()| None),
          true,
        ),
        Packet::Batch {
          commands,
          scoped,
          acknowledge,
        } => {
          let scope = scoped.then(|| token.as_deref().unwrap_or(""));
          let action = authority.execute(scope, InputRequest::Raw { commands });
          (action.map(Some), acknowledge)
        }
      };
      match reply {
        Ok(Some(id)) if mode == (Mode::Viewer { receipts: true }) => writeln!(output, "ok {id}")?,
        Ok(_) if acknowledge => output.write_all(b"ok\n")?,
        Ok(_) => {}
        Err(error) => {
          let failure = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<ctream_proto::live::ActionFailure>());
          let inner = failure.map_or(&error, |f| &f.source);
          let turn = inner.get_ref().and_then(|e| e.downcast_ref::<TurnError>());
          let Mode::Viewer { receipts } = mode else {
            return Err(error);
          };
          let mut wire = if let Some(turn) = turn {
            if turn.code == "stale_turn" {
              token = None;
            }
            serde_json::json!({"error":turn})
          } else if receipts && failure.is_some() {
            let code = if ctream_driver::UnconfirmedDelivery::is(inner) {
              "unknown"
            } else {
              "failed"
            };
            let mut message: String = inner.to_string().chars().take(240).collect();
            message.retain(|c| !c.is_control());
            serde_json::json!({"error":{"code":code,"message":message}})
          } else {
            return Err(error);
          };
          if let Some(failure) = failure.filter(|_| receipts) {
            wire["action_id"] = serde_json::Value::String(failure.action_id.clone());
          }
          serde_json::to_writer(&mut *output, &wire)?;
          output.write_all(b"\n")?;
        }
      }
      if acknowledge {
        output.flush()?;
      }
    }
    Ok(())
  })();
  let closed = authority.close();
  result.and(closed)
}

pub fn controller(
  target: Target,
  window: Option<&str>,
  label: Option<&str>,
  exe: Option<&Path>,
) -> io::Result<Authority> {
  let id = uuid::Uuid::new_v4().to_string();
  let generated;
  let label = match label {
    Some(label) => label,
    None => {
      generated = ctream_client::generate_agent_id();
      &generated
    }
  };
  match exe {
    Some(exe) => Authority::connect_via(exe, target, window, label, &id),
    None => Authority::connect(target, window, label, &id),
  }
}

enum Incoming {
  Input(io::Result<Option<Packet>>, mpsc::Sender<()>),
  #[cfg(any(target_os = "linux", windows))]
  DriverEnded,
}

fn feed(
  mode: Mode,
  delegated: bool,
  mut input: impl BufRead + Send + 'static,
  sender: mpsc::Sender<Incoming>,
) -> io::Result<()> {
  std::thread::Builder::new()
    .name("ctream-native-events".into())
    .spawn(move || {
      loop {
        let next = read_packet(mode, delegated, &mut input);
        let end = !matches!(next, Ok(Some(_)));
        let (done, wait) = mpsc::channel();
        if sender.send(Incoming::Input(next, done)).is_err() || end || wait.recv().is_err() {
          break;
        }
      }
    })?;
  Ok(())
}

fn listen(
  mode: Mode,
  gate: &mut Gate,
  requests: mpsc::Receiver<Incoming>,
  output: &mut impl Write,
  mut dispatch: impl FnMut(&[String]) -> io::Result<()>,
) -> io::Result<()> {
  let mut refusal: Option<UnsupportedKey> = None;
  let mut dispatched_since_ack = false;
  loop {
    let next = if let Some(deadline) = gate.held_until {
      match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Timeout) => {
          dispatch(&["reset\n".into()])?;
          gate.held.clear();
          gate.finish()?;
          return Ok(());
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
      }
    } else {
      match requests.recv() {
        Ok(v) => v,
        Err(_) => return Ok(()),
      }
    };
    let (next, done) = match next {
      Incoming::Input(next, done) => (next, done),
      #[cfg(any(target_os = "linux", windows))]
      Incoming::DriverEnded => return Ok(()),
    };
    let Some(packet) = next? else {
      return Ok(());
    };
    let (acknowledge, delivered) = match packet {
      Packet::Sync => (
        true,
        refusal.as_ref().map_or_else(|| dispatch(&[]), |_| Ok(())),
      ),
      Packet::Batch {
        commands,
        acknowledge,
        ..
      } => (
        acknowledge,
        refusal
          .as_ref()
          .map_or_else(|| gate.apply(&commands, &mut dispatch), |_| Ok(())),
      ),
      _ => return Err(io::Error::other("a platform worker cannot take a turn")),
    };
    if let Err(error) = delivered {
      let Some(key) = UnsupportedKey::from_error(&error).filter(|_| mode == Mode::Synchronized)
      else {
        return Err(error);
      };
      // Large SDK requests may span multiple native batches before their fence.
      // A later refusal does not undo an earlier successful batch.
      if dispatched_since_ack {
        return Err(UnconfirmedDelivery::error(error));
      }
      refusal = Some(key.clone());
    }
    if acknowledge {
      if let Some(key) = refusal.take() {
        writeln!(output, "{}{}", UnsupportedKey::ACK_PREFIX, key.name())?;
      } else {
        output.write_all(b"ok\n")?;
      }
      output.flush()?;
      dispatched_since_ack = false;
    } else if refusal.is_none() {
      dispatched_since_ack = true;
    }
    let _ = done.send(());
  }
}

pub fn receive(
  mode: Mode,
  gate: &mut Gate,
  input: impl BufRead + Send + 'static,
  output: &mut impl Write,
  dispatch: impl FnMut(&[String]) -> io::Result<()>,
) -> io::Result<()> {
  let (send, requests) = mpsc::channel();
  feed(mode, true, input, send)?;
  listen(mode, gate, requests, output, dispatch)
}

/// Keep native parsing and delivery inside the stock backend. Each admitted
/// event/batch is fenced with the backend's synchronization operation.
#[cfg(any(test, target_os = "linux", windows))]
fn dispatch_native(
  writer: &mut impl Write,
  reader: &mut impl BufRead,
  commands: &[String],
) -> io::Result<()> {
  let mut dispatched = false;
  let writes = (|| {
    for command in commands {
      writer.write_all(command.as_bytes())?;
      dispatched = true;
    }
    writer.write_all(b"sync\n")?;
    writer.flush()
  })();
  // A helper that rejected an event can have closed stdin before we sent
  // its sync fence. Read its terminal response from the other pipe.
  let writes_ok = writes.is_ok();
  if let Err(error) = writes
    && error.kind() != io::ErrorKind::BrokenPipe
  {
    return Err(if dispatched {
      ctream_driver::UnconfirmedDelivery::error(error)
    } else {
      error
    });
  }
  let error = match bounded_line(reader, UnsupportedKey::ACK_LIMIT) {
    Ok(Some(line)) if line == "ok\n" => return Ok(()),
    Ok(Some(line)) if line == "refused\n" => return Err(io::Error::other("native input refused")),
    Ok(Some(line)) if let Some(key) = UnsupportedKey::from_ack(&line) => {
      if writes_ok {
        return Err(key.into_error());
      }
      io::Error::new(
        io::ErrorKind::BrokenPipe,
        "native input worker closed after refusal",
      )
    }
    Ok(_) => io::Error::new(
      io::ErrorKind::UnexpectedEof,
      "native input acknowledgement missing or invalid",
    ),
    Err(error) => error,
  };
  Err(if dispatched {
    ctream_driver::UnconfirmedDelivery::error(error)
  } else {
    error
  })
}

#[cfg(any(target_os = "linux", windows))]
pub fn serve_driver(
  mode: Mode,
  mut gate: Gate,
  run: impl FnOnce(io::PipeReader, io::PipeWriter) -> ctream_driver::Result<()> + Send,
) -> ctream_driver::Result<()> {
  let (input_pipe, mut driver) = io::pipe()?;
  let (reader, output_pipe) = io::pipe()?;
  let mut completion = output_pipe.try_clone()?;
  let mut reader = io::BufReader::new(reader);
  let (incoming, requests) = mpsc::channel();
  let stopped = incoming.clone();
  std::thread::scope(|scope| -> io::Result<()> {
    let worker = scope.spawn(move || {
      let result = run(input_pipe, output_pipe).map_err(|error| {
        let error = match error.downcast::<io::Error>() {
          Ok(error) => *error,
          Err(error) => io::Error::other(error.to_string()),
        };
        if !ctream_driver::UnconfirmedDelivery::is(&error) {
          let _ = completion.write_all(b"refused\n");
        }
        error
      });
      drop(completion);
      let _ = stopped.send(Incoming::DriverEnded);
      result
    });
    let mut failed_probe = false;
    let result = (|| -> io::Result<()> {
      let header =
        line(&mut reader)?.ok_or_else(|| io::Error::other("native input driver did not start"))?;
      // Test the backend fence before announcing readiness or delivering input.
      let mut send = |commands: &[String]| dispatch_native(&mut driver, &mut reader, commands);
      send(&[]).inspect_err(|_| failed_probe = true)?;
      let mut stdout = io::stdout().lock();
      stdout.write_all(header.as_bytes())?;
      stdout.flush()?;
      feed(mode, true, io::BufReader::new(io::stdin()), incoming)?;
      listen(mode, &mut gate, requests, &mut stdout, send)
    })();
    drop(driver);
    // The driver releases held keys/buttons on EOF. Keep the admission until
    // that cleanup completes so releases cannot land inside a peer's gesture.
    let native = worker
      .join()
      .unwrap_or_else(|_| Err(io::Error::other("native input driver panicked")));
    let released = gate.finish();
    driver_result(result, native, failed_probe).and(released)
  })?;
  Ok(())
}

#[cfg(any(test, target_os = "linux", windows))]
fn driver_result(
  result: io::Result<()>,
  native: io::Result<()>,
  failed_probe: bool,
) -> io::Result<()> {
  // A malformed acknowledgement makes delivery uncertain, even if the helper
  // subsequently reports an unrelated error during cleanup.
  if result
    .as_ref()
    .is_err_and(ctream_driver::UnconfirmedDelivery::is)
  {
    return result;
  }
  // Prefer a concrete worker failure over a missing acknowledgement or EOF.
  native
    .map_err(|error| io::Error::new(error.kind(), error.to_string()))
    .and(result)
    .map_err(|error| {
      if failed_probe {
        io::Error::new(
          error.kind(),
          format!(
            "native input backend synchronization probe failed before input delivery: {error}"
          ),
        )
      } else {
        error
      }
    })
}

#[cfg(test)]
mod delivery_tests {
  use super::*;

  #[test]
  fn rejected_packets_identify_the_parser_without_echoing_payloads() {
    for (mode, wire, detail) in [
      (
        Mode::Legacy,
        "sync\n",
        "agent legacy input (sync requires input-sync)",
      ),
      (
        Mode::Viewer { receipts: true },
        "batch 1\nkey private-name 1\n",
        "agent input parser (invalid key fields)",
      ),
      (
        Mode::Synchronized,
        "private-command\n",
        "agent input parser (unrecognized command)",
      ),
      (
        Mode::Synchronized,
        "move-relative 123 -456\n",
        "agent input parser (relative motion requires a delegated worker)",
      ),
    ] {
      let error = read_packet(mode, false, &mut wire.as_bytes())
        .err()
        .unwrap();
      assert_eq!(error.kind(), io::ErrorKind::InvalidData);
      assert_eq!(
        error.to_string(),
        format!("unknown input event in {detail}")
      );
    }
  }

  #[test]
  fn failed_startup_probe_preserves_the_backends_failure() {
    let probe = dispatch_native(&mut Vec::new(), &mut &b""[..], &[]);
    let native = Err(io::Error::other("backend exited with status 1"));
    let error = driver_result(probe, native, true).unwrap_err();
    assert_eq!(
      error.to_string(),
      "native input backend synchronization probe failed before input delivery: backend exited with status 1"
    );
    assert!(!ctream_driver::UnconfirmedDelivery::is(&error));
  }

  #[test]
  fn only_a_lost_post_dispatch_ack_leaves_native_delivery_unconfirmed() {
    for (mutation, reply, unknown) in [
      (false, "", false),
      (false, "invalid\n", false),
      (true, "refused\n", false),
      (true, "invalid\n", true),
      (true, "ok", true),
      (true, "", true),
    ] {
      let commands = if mutation {
        vec!["key a 1\n".into()]
      } else {
        Vec::new()
      };
      let mut sent = Vec::new();
      let error = dispatch_native(&mut sent, &mut reply.as_bytes(), &commands).unwrap_err();
      assert_eq!(ctream_driver::UnconfirmedDelivery::is(&error), unknown);
      assert_eq!(sent.starts_with(b"key a 1\n"), mutation);
    }
  }
}
