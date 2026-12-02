//! One controller connection. The daemon makes the admission decision, journals
//! it, runs the selected platform worker, and publishes the confirmed result.
use super::{
  Command, Membership, Reply,
  lane::{Gate, LaneState, Phase},
};
use crate::{
  activity::{Journal, Outcome},
  daemon::{invalid, read_json, write_json},
  desktop_input::{DesktopDriver, InputRequest},
};
use ctream_proto::{
  Target,
  live::{MAX_TURN_MS, TurnError},
};
use std::{
  io,
  sync::{Arc, Mutex},
  time::Duration,
};
use tokio::{
  io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite},
  task::spawn_blocking,
  time::Instant,
};

// A legal 64 KiB public SDK request plus the private transport envelope.
const COMMAND_LIMIT: usize = 2 * 65536;

struct Turn {
  token: String,
  reference: String,
  expires: Instant,
}

struct Controller {
  member: Membership,
  journal: Journal,
  driver: DesktopDriver,
  target: Target,
  turn: Option<Turn>,
  held_until: Option<Instant>,
  expired_hold: bool,
}

impl Controller {
  fn new(member: Membership, saved: Option<&LaneState>) -> io::Result<Self> {
    let target = Target::parse(&member.room.target).map_err(io::Error::other)?;
    let mut driver = DesktopDriver::new(
      target,
      member.room.window.clone(),
      member.key.clone().expect("registered controller"),
    );
    if let Some(checkpoint) = saved.and_then(|s| s.driver.as_ref()) {
      driver.restore(checkpoint);
    }
    let turn = Self::turn(&member);
    Ok(Self {
      journal: member.rooms.journal.for_session(&member.id)?,
      member,
      driver,
      target,
      turn,
      held_until: None,
      expired_hold: saved.is_some_and(|s| s.expired_hold),
    })
  }

  fn turn(member: &Membership) -> Option<Turn> {
    member.turn_lease().map(|(token, reference, expires)| Turn {
      token,
      reference,
      expires,
    })
  }

  fn park(&mut self) -> io::Result<LaneState> {
    Ok(LaneState {
      driver: Some(self.driver.park()?),
      expired_hold: self.expired_hold,
      ..LaneState::default()
    })
  }

  fn deadline(&self) -> Option<Instant> {
    self
      .held_until
      .into_iter()
      .chain(self.turn.as_ref().map(|t| t.expires))
      .min()
  }

  fn expire(&mut self) -> io::Result<()> {
    if self.deadline().is_some_and(|t| t <= Instant::now()) {
      let raw_held = self.driver.raw_held();
      self.driver.release_held()?;
      self.held_until = None;
      // Legacy viewer batches lack scope IDs. Discard the next delayed
      // batch. A scoped SDK continuation is always checked against its UUID.
      self.expired_hold |= raw_held && self.turn.is_none();
      if self
        .turn
        .as_ref()
        .is_some_and(|t| t.expires <= Instant::now())
      {
        self.turn = None;
      }
    }
    Ok(())
  }

  fn handle(&mut self, command: Command, epoch: u64) -> io::Result<Reply> {
    self.expire()?;
    match command {
      Command::Acquire { ttl_ms } => {
        let reply = self.member.acquire_at(ttl_ms, epoch);
        if matches!(&reply, Reply::Ok { value: Some(_) }) {
          self.turn = Self::turn(&self.member);
          self.expired_hold = false;
        }
        Ok(reply)
      }
      Command::Release { turn_id } => {
        if self.turn.as_ref().is_some_and(|t| t.token == turn_id) {
          if self.driver.input_held() {
            self.driver.release_held()?;
          }
          self.held_until = None;
          self.turn = None;
        }
        Ok(self.member.command(Command::Release { turn_id }))
      }
      Command::PrepareRaw { picker, lease } => {
        let header = self
          .driver
          .raw_header(picker.as_deref(), lease.as_deref())?;
        Ok(Reply::value(header))
      }
      Command::Execute { turn_id, request } => self.execute(turn_id, request, epoch),
      #[cfg(test)]
      Command::Begin { .. } | Command::Finish {} => Ok(self.member.command(command)),
      _ => Ok(Reply::invalid(
        "controller requires a complete input request",
      )),
    }
  }

  fn execute(
    &mut self,
    turn_id: Option<String>,
    request: InputRequest,
    epoch: u64,
  ) -> io::Result<Reply> {
    let operation = request.operation();
    let label = &self.member.participant.agent_id;
    let window = self.member.room.window.as_deref();
    let turn_ref = self
      .turn
      .as_ref()
      .filter(|t| Some(&t.token) == turn_id.as_ref())
      .map(|t| t.reference.as_str());
    let admission = if self.member.rooms.state.lock().unwrap().input_stopped {
      super::turns::input_stopped()
    } else if std::mem::take(&mut self.expired_hold) {
      Reply::Conflict {
        code: "stale_turn".into(),
        owner_id: None,
      }
    } else if let Some(TurnError { code, owner_id }) =
      self.driver.scope_conflict(&request, &self.member.id)
    {
      Reply::Conflict { code, owner_id }
    } else {
      self.member.admit_at(turn_id.clone(), epoch)
    };
    match admission {
      Reply::Conflict { code, owner_id } => {
        let conflict = TurnError { code, owner_id };
        let action_id =
          self
            .journal
            .refuse(label, self.target, window, operation, turn_ref, &conflict)?;
        return Ok(Reply::ActionFailed {
          action_id,
          failure: crate::daemon::authority::Failure::Conflict(conflict),
        });
      }
      Reply::Ok { .. } => {}
      other => return Ok(other),
    }
    let result = (|| {
      let action_id = self
        .journal
        .start(label, self.target, window, operation, turn_ref)?;
      let overlay = self.driver.overlay(&request);
      let key = self.member.key.as_deref().expect("registered controller");
      let held_until = self.held_until;
      let result = self.driver.execute(request, || {
        self
          .member
          .rooms
          .check_input(key, epoch, turn_id.as_deref())?;
        if held_until.is_some_and(|end| end <= Instant::now()) {
          return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            TurnError {
              code: "stale_turn".into(),
              owner_id: None,
            },
          ));
        }
        Ok(())
      });
      let outcome = Outcome::from_result(&result);
      if self.driver.input_held() {
        self
          .held_until
          .get_or_insert_with(|| Instant::now() + Duration::from_millis(MAX_TURN_MS));
      } else {
        self.held_until = None;
      }
      if let Err(error) = self.journal.finish(&action_id, outcome) {
        // The pre-dispatch unknown row remains durable. Preserve its ID even
        // when the final SQLite transaction cannot commit.
        let uncertain = ctream_driver::UnconfirmedDelivery::error(io::Error::other(format!(
          "input outcome could not be recorded: {error}"
        )));
        return Ok(Reply::action_error(action_id, uncertain));
      }
      match result {
        Ok(()) => {
          if let Some(action) = overlay.filter(|action| action.valid()) {
            self
              .member
              .publish_recorded(action, Some(action_id.clone()))?;
          }
          Ok(Reply::value(action_id))
        }
        Err(error) => Ok(Reply::action_error(action_id, error)),
      }
    })();
    if !matches!(&result, Ok(Reply::Ok { .. })) {
      let _ = self.driver.abort_sdk_hold();
      if !self.driver.input_held() {
        self.held_until = None;
      }
    }
    self.member.command(Command::Finish {});
    result
  }
}

async fn blocking<T: Send + 'static>(
  work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
  spawn_blocking(work).await.map_err(io::Error::other)?
}

pub(super) async fn serve(
  member: Membership,
  reader: &mut (impl AsyncBufRead + Unpin),
  writer: &mut (impl AsyncWrite + Unpin),
  gate: &Gate,
) -> io::Result<()> {
  let rooms = member.rooms.clone();
  let mut input_changes = rooms.input_changes.subscribe();
  let key = member.key.clone().expect("registered controller");
  // Only worker processes launched by the daemon get a delegation key.
  #[cfg(test)]
  let ready = Reply::value(key.clone());
  #[cfg(not(test))]
  let ready = Reply::done();
  let cancellation = member
    .attachment
    .as_ref()
    .map(|attachment| attachment.revoked.clone());
  let revoked = async {
    match cancellation {
      Some(signal) => signal.notified().await,
      None => std::future::pending().await,
    }
  };
  tokio::pin!(revoked);
  let controller = Arc::new(Mutex::new(Controller::new(member, gate.saved())?));
  let mut close_requested = false;
  let result = async {
    if !gate.resumed() {
      write_json(writer, &ready).await?;
    }
    'commands: loop {
      let command = {
        let packet = read_json::<Command>(reader, COMMAND_LIMIT);
        tokio::pin!(packet);
        loop {
          let (deadline, can_park) = {
            let state = controller.lock().unwrap();
            (state.deadline(), !state.driver.input_held())
          };
          let expiry = async {
            match deadline {
              Some(at) => tokio::time::sleep_until(at).await,
              None => std::future::pending().await,
            }
          };
          tokio::select! {
            biased;
            _ = &mut revoked => break 'commands,
            result = input_changes.changed() => {
              result.map_err(io::Error::other)?;
              let state = controller.clone();
              blocking(move || {
                let mut state = state.lock().unwrap();
                state.turn = Controller::turn(&state.member);
                state.held_until = None;
                state.expired_hold = false;
                state.driver.stop_input()
              }).await?;
            }
            _ = gate.requested(Phase::DrainInput), if can_park => {
              // Parking releases idle delegated workers. Input held across
              // requests gets its ordinary release/expiry path before this.
              let state = controller.clone();
              let saved = blocking(move || state.lock().unwrap().park()).await?;
              if gate.park(Phase::DrainInput, Phase::Freeze, Some(saved)).await {
                break 'commands;
              }
            }
            _ = expiry => {
              let state = controller.clone();
              blocking(move || state.lock().unwrap().expire()).await?;
            }
            packet = &mut packet => {
              let Some(command) = packet? else { break 'commands };
              break command;
            }
          }
        }
      };
      if matches!(command, Command::Close {}) {
        close_requested = true;
        break;
      }
      if command.needs_mouse_buttons() && !gate.mouse_buttons() {
        write_json(
          writer,
          &Reply::invalid("mouse buttons require a negotiated controller lane"),
        )
        .await?;
        continue;
      }
      // Private control lanes are request/response: until the reply, the next
      // read can only be an EOF, transport failure, or a protocol violation.
      // Wake queued admission immediately. Work already admitted retains its
      // capability and finishes its driver call and durable audit.
      let state = controller.clone();
      let epoch = *input_changes.borrow();
      let work = blocking(move || state.lock().unwrap().handle(command, epoch));
      tokio::pin!(work);
      let disconnected = async {
        tokio::select! {
          biased;
          _ = &mut revoked => Ok(()),
          result = reader.fill_buf() => match result? {
            [] => Ok(()),
            _ => Err(invalid("controller sent input before receiving its reply")),
          },
        }
      };
      let response = tokio::select! {
        biased;
        reason = disconnected => {
          rooms.stop_admitting(&key);
          let _ = work.await;
          reason?;
          break;
        }
        result = &mut work => result.unwrap_or_else(|error| Reply::invalid(&error.to_string())),
      };
      tokio::select! {
        biased;
        _ = &mut revoked => break,
        result = write_json(writer, &response) => result?,
      }
    }
    Ok(())
  }
  .await;
  // Driver shutdown may wait on a delegated worker connected to this same
  // reactor. Drain it on a blocking thread before acknowledging Close.
  let cleanup = blocking(move || {
    let mut owner = Arc::try_unwrap(controller)
      .map_err(|_| invalid("controller still executing"))?
      .into_inner()
      .unwrap();
    owner.driver.stop_input()
  })
  .await;
  result.and(cleanup)?;
  if close_requested {
    write_json(writer, &Reply::done()).await?;
  }
  Ok(())
}
