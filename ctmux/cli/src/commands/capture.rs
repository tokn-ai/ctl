use super::{CommandError, Connector, view_client};
use clap::Args;
use ctmux_proto::MAX_CAPTURE_LINES;
use std::io::{self, Write as _};

#[derive(Debug, Args)]
pub struct CapturePane {
  /// Terminal ID, session name or session ID. A session selects its first terminal.
  #[arg(
    value_name = "TARGET",
    required_unless_present = "target",
    conflicts_with = "target"
  )]
  selector: Option<String>,

  /// Alternative to the positional TARGET.
  #[arg(short, long, value_name = "TARGET")]
  target: Option<String>,

  /// Last N rendered rows including primary scrollback (1–10000). Defaults to the active screen.
  #[arg(short = 'n', long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..=i64::from(MAX_CAPTURE_LINES)))]
  lines: Option<u16>,

  /// Join soft-wrapped rows after selecting the requested range.
  #[arg(short = 'J', long)]
  join_wrapped: bool,

  /// Include terminal IDs, output sequence, buffer, dimensions and truncation.
  #[arg(long)]
  json: bool,
}

impl CapturePane {
  pub(super) async fn run<C: Connector>(self, connector: &C) -> Result<(), CommandError> {
    let selector = self
      .target
      .or(self.selector)
      .ok_or(CommandError::MissingSession)?;
    let capture = view_client(connector)
      .await?
      .capture_pane(selector, self.lines, self.join_wrapped)
      .await?;
    let output = if self.json {
      serde_json::to_string(&capture)?
    } else {
      capture.text
    };
    if output.is_empty() {
      return Ok(());
    }
    let mut stdout = io::stdout().lock();
    match writeln!(stdout, "{output}").and_then(|()| stdout.flush()) {
      Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
        Err(CommandError::CaptureOutput(error))
      }
      _ => Ok(()),
    }
  }
}
