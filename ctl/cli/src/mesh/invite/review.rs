//! Keep terminal approval cancellable by both the invitation deadline and
//! peer disconnect. Do not leave a blocking stdin reader behind on timeout.
use std::time::Duration;

use crossterm::{
  event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
  terminal,
};

use super::{Channel, Error};

const DECLINED: Error = Error::Invalid("Invitation declined. No membership changes made.");

struct RestoreTerminal;

impl Drop for RestoreTerminal {
  fn drop(&mut self) {
    let _ = terminal::disable_raw_mode();
    eprintln!();
  }
}

pub(super) async fn confirm(channel: &Channel, question: String) -> Result<(), Error> {
  terminal::enable_raw_mode()?;
  let _restore = RestoreTerminal;
  // A pasted invitation may contain more lines. Never treat input that
  // predates this question as consent.
  while event::poll(Duration::ZERO)? {
    if matches!(event::read()?, Event::Key(key) if key.kind == KeyEventKind::Press) {
      return Err(DECLINED);
    }
  }
  eprint!("{question} [y/N] ");
  tokio::select! {
    biased;
    error = channel.interrupted() => Err(error),
    answer = read_answer() => answer,
  }
}

async fn read_answer() -> Result<(), Error> {
  let mut yes = false;
  loop {
    if !event::poll(Duration::ZERO)? {
      tokio::time::sleep(Duration::from_millis(40)).await;
      continue;
    }
    let Event::Key(key) = event::read()? else {
      continue;
    };
    if key.kind != KeyEventKind::Press {
      continue;
    }
    if key
      .modifiers
      .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
      return Err(DECLINED);
    }
    match key.code {
      KeyCode::Char('y' | 'Y') if !yes => {
        eprint!("y");
        yes = true;
      }
      KeyCode::Backspace if yes => {
        eprint!("\x08 \x08");
        yes = false;
      }
      KeyCode::Enter if yes => return Ok(()),
      KeyCode::Enter | KeyCode::Esc | KeyCode::Char(_) => return Err(DECLINED),
      _ => {}
    }
  }
}
