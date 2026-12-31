use super::{CommandError, Connector, ProtocolError, view_client};
use clap::{
  Args,
  builder::{StringValueParser, TypedValueParser as _},
};
use ctmux_client::view::TerminalId;
use ctmux_proto::{MAX_PANE_INPUT_BYTES, PaneInput};
use std::io::{self, Read as _, Write as _};

#[derive(Debug, Args)]
pub struct SendPane {
  /// Exact terminal ID from pane list. Session selectors are never accepted.
  terminal_id: String,

  #[command(flatten)]
  input: Input,

  /// Refuse while an input lease is held, including during reconnect. A program can still be busy.
  #[arg(long)]
  if_idle: bool,

  /// Print the terminal ID and the number of bytes written to the PTY.
  #[arg(long)]
  json: bool,
}

#[derive(Debug, Args)]
struct Input {
  /// Literal UTF-8 text. Use --stdin to keep text out of process arguments.
  #[arg(
    value_name = "TEXT",
    value_parser = StringValueParser::new().map(PaneInput),
    required_unless_present_any = ["stdin", "key", "enter"],
    conflicts_with_all = ["stdin", "key"]
  )]
  text: Option<PaneInput>,

  /// Read UTF-8 until EOF. Preserved newlines can submit commands.
  #[arg(long, conflicts_with = "key")]
  stdin: bool,

  /// Send a control key (Enter, Tab, Escape, Backspace, Space or Ctrl+A through Ctrl+Z).
  #[arg(long, value_parser = control_key, conflicts_with = "enter")]
  key: Option<char>,

  /// Append a carriage return to the same write, or send Enter by itself.
  #[arg(long)]
  enter: bool,
}

fn control_key(value: &str) -> Result<char, &'static str> {
  let upper = value.to_ascii_uppercase();
  match upper.as_str() {
    "ENTER" | "RETURN" => Ok('\r'),
    "TAB" => Ok('\t'),
    "ESC" | "ESCAPE" => Ok('\x1b'),
    "BACKSPACE" => Ok('\x7f'),
    "SPACE" => Ok(' '),
    name => match name.strip_prefix("CTRL+").map(str::as_bytes) {
      Some([letter @ b'A'..=b'Z']) => Ok(char::from(letter - b'A' + 1)),
      _ => Err("expected Enter, Tab, Escape, Backspace, Space or Ctrl+A through Ctrl+Z"),
    },
  }
}

impl Input {
  fn read(self, stdin: impl io::Read) -> Result<PaneInput, CommandError> {
    let mut data = if self.stdin {
      let mut bytes = Vec::new();
      stdin
        .take((MAX_PANE_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(CommandError::ReadPaneInput)?;
      if bytes.len() > MAX_PANE_INPUT_BYTES {
        return Err(ProtocolError::InvalidPaneInput.into());
      }
      String::from_utf8(bytes).map_err(|_| CommandError::PaneInputEncoding)?
    } else if let Some(key) = self.key {
      key.to_string()
    } else {
      self.text.map(|text| text.0).unwrap_or_default()
    };
    if self.enter {
      data.push('\r');
    }
    let input = PaneInput(data);
    if !input.is_valid() {
      return Err(ProtocolError::InvalidPaneInput.into());
    }
    Ok(input)
  }
}

impl SendPane {
  pub(super) async fn run<C: Connector>(self, connector: &C) -> Result<(), CommandError> {
    let input = self.input.read(io::stdin())?;
    let receipt = view_client(connector)
      .await?
      .send_pane(TerminalId(self.terminal_id), input, self.if_idle)
      .await?;
    if self.json {
      writeln!(io::stdout().lock(), "{}", serde_json::to_string(&receipt)?)
        .map_err(CommandError::PaneReceiptOutput)?;
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use clap::Parser;

  #[derive(Parser)]
  struct Args {
    #[command(flatten)]
    send: SendPane,
  }

  fn parse(args: &[&str]) -> Result<Input, clap::Error> {
    Args::try_parse_from(["send", "target"].into_iter().chain(args.iter().copied()))
      .map(|args| args.send.input)
  }

  #[test]
  fn text_and_stdin_are_literal_and_enter_is_explicit() {
    let text = parse(&[r"private\n$HOME"]).unwrap();
    assert!(!format!("{text:?}").contains("private"));
    assert_eq!(text.read(io::empty()).unwrap().0, r"private\n$HOME");
    assert_eq!(
      parse(&["--enter"]).unwrap().read(io::empty()).unwrap().0,
      "\r"
    );
    let piped = parse(&["--stdin", "--enter"]).unwrap();
    assert_eq!(piped.read(" λ\n\n".as_bytes()).unwrap().0, " λ\n\n\r");
    let dashed = parse(&["--", "--help"]).unwrap();
    assert_eq!(dashed.read(io::empty()).unwrap().0, "--help");
  }

  #[test]
  fn rejects_mixed_sources_and_unknown_keys() {
    for args in [
      &[][..],
      &["--key", "typo"],
      &["hi", "--key", "Enter"],
      &["--stdin", "hi"],
      &["--stdin", "--key", "Escape"],
      &["--key", "Tab", "--enter"],
    ] {
      assert!(parse(args).is_err(), "{args:?}");
    }
    for (key, expected) in [
      ("Ctrl+C", '\x03'),
      ("ctrl+z", '\x1a'),
      ("ctrl+D", '\x04'),
      ("Enter", '\r'),
      ("Space", ' '),
      ("Backspace", '\x7f'),
      ("ESC", '\x1b'),
      ("tab", '\t'),
    ] {
      assert_eq!(
        parse(&["--key", key]).unwrap().read(io::empty()).unwrap().0,
        expected.to_string()
      );
    }
  }

  #[test]
  fn stdin_is_bounded_including_the_last_carriage_return() {
    let max = vec![b'x'; MAX_PANE_INPUT_BYTES];
    let plain = || parse(&["--stdin"]).unwrap();
    assert_eq!(plain().read(max.as_slice()).unwrap().0.len(), max.len());
    assert!(plain().read(io::empty()).is_err());
    assert!(plain().read(&[0xff][..]).is_err());
    let mut infinite = io::repeat(b'x').take(9 * MAX_PANE_INPUT_BYTES as u64);
    assert!(plain().read(&mut infinite).is_err());
    assert_eq!(infinite.limit(), 8 * MAX_PANE_INPUT_BYTES as u64 - 1);
    let enter = parse(&["--stdin", "--enter"]).unwrap();
    assert!(enter.read(max.as_slice()).is_err());
  }
}
