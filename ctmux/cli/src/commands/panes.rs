use super::{CommandError, Connector, view_client};
use clap::{Args, Subcommand};
use ctmux_proto::{FloatBounds, PaneAction, PaneEdit, PaneGuard, PaneReceipt, PaneSide};
use std::io::{self, BufRead as _, Read as _};

#[derive(Debug, Args)]
pub struct Target {
  /// Stable terminal ID from the pane list or view.
  terminal_id: String,
  /// Require the pane to still belong to this view.
  #[arg(long, requires = "revision")]
  view_id: Option<String>,
  /// Require the source view to still have this revision.
  #[arg(long, requires = "view_id")]
  revision: Option<u64>,
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct Anchor {
  /// Place the pane to the left of this tiled terminal.
  #[arg(long, value_name = "ANCHOR_ID")]
  left: Option<String>,
  /// Place the pane to the right of this tiled terminal.
  #[arg(long, value_name = "ANCHOR_ID")]
  right: Option<String>,
  /// Place the pane above this tiled terminal.
  #[arg(long, value_name = "ANCHOR_ID")]
  above: Option<String>,
  /// Place the pane below this tiled terminal.
  #[arg(long, value_name = "ANCHOR_ID")]
  below: Option<String>,
}

impl Anchor {
  fn placement(self, percent: u8) -> PaneAction {
    let (anchor_id, side) = if let Some(id) = self.left {
      (id, PaneSide::Left)
    } else if let Some(id) = self.right {
      (id, PaneSide::Right)
    } else if let Some(id) = self.above {
      (id, PaneSide::Above)
    } else {
      (self.below.expect("one required anchor"), PaneSide::Below)
    };
    PaneAction::Move {
      anchor_id,
      side,
      percent,
    }
  }
}

#[derive(Debug, Args)]
pub struct MovePane {
  #[command(flatten)]
  target: Target,
  #[command(flatten)]
  anchor: Anchor,
  /// Percentage of the split assigned to the moved pane.
  #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u8).range(1..=99))]
  percent: u8,
  /// Require the anchor to still belong to this view.
  #[arg(long, requires = "destination_revision")]
  destination_view_id: Option<String>,
  /// Require the anchor view to still have this revision.
  #[arg(long, requires = "destination_view_id")]
  destination_revision: Option<u64>,
}

#[derive(Debug, Args)]
pub struct FloatPane {
  #[command(flatten)]
  target: Target,
  /// Left offset as a percentage of canvas width.
  #[arg(long, default_value_t = 15)]
  left: u8,
  /// Top offset as a percentage of canvas height.
  #[arg(long, default_value_t = 15)]
  top: u8,
  /// Width as a percentage of canvas width.
  #[arg(long, default_value_t = 70)]
  width: u8,
  /// Height as a percentage of canvas height.
  #[arg(long, default_value_t = 70)]
  height: u8,
}

#[derive(Debug, Args)]
pub struct UndoClose {
  /// Closed terminal ID from the receipt.
  #[arg(required_unless_present = "stdin", requires = "ticket")]
  terminal_id: Option<String>,
  /// Private single-use undo ticket. Prefer --stdin to keep it out of arguments.
  #[arg(requires = "terminal_id")]
  ticket: Option<String>,
  /// Read the entire JSON close receipt from standard input.
  #[arg(long, conflicts_with_all = ["terminal_id", "ticket"])]
  stdin: bool,
}

#[derive(Debug, Subcommand)]
pub enum PaneCommand {
  /// Move a live pane beside a tiled anchor on this daemon.
  MovePane(MovePane),
  /// Float or reposition a pane. Coordinates and dimensions are canvas percentages.
  FloatPane(FloatPane),
  /// Keep the terminal running and listed, without a screen rectangle.
  DetachPane(Target),
  /// Return a floating or detached pane to the grid.
  DockPane(Target),
  /// Remove a pane for 60 seconds. Save the returned ticket to undo the close.
  ClosePane(Target),
  /// Recover a pane with its original process using the close-pane receipt.
  #[command(visible_alias = "undo")]
  UndoClose(UndoClose),
}

fn guard(id: Option<String>, revision: Option<u64>) -> Option<PaneGuard> {
  id.zip(revision)
    .map(|(view_id, expected_revision)| PaneGuard {
      view_id,
      expected_revision,
      attachment_token: None,
    })
}

fn read_close_receipt() -> Result<(String, String), CommandError> {
  // Use one bounded line. A malformed receipt should not echo a credential.
  let mut line = String::new();
  io::stdin()
    .lock()
    .take(4097)
    .read_line(&mut line)
    .map_err(|_| CommandError::InvalidPaneReceipt)?;
  if line.len() > 4096 {
    return Err(CommandError::InvalidPaneReceipt);
  }
  let receipt: PaneReceipt =
    serde_json::from_str(&line).map_err(|_| CommandError::InvalidPaneReceipt)?;
  let undo = receipt.undo.ok_or(CommandError::InvalidPaneReceipt)?;
  Ok((receipt.terminal_id, undo.ticket))
}

impl PaneCommand {
  fn edit(self) -> Result<PaneEdit, CommandError> {
    let mut destination = None;
    let (target, action) = match self {
      Self::MovePane(MovePane {
        target,
        anchor,
        percent,
        destination_view_id,
        destination_revision,
      }) => {
        destination = guard(destination_view_id, destination_revision);
        (target, anchor.placement(percent))
      }
      Self::FloatPane(FloatPane {
        target,
        left,
        top,
        width,
        height,
      }) => (
        target,
        PaneAction::Float {
          bounds: FloatBounds {
            left,
            top,
            width,
            height,
          },
        },
      ),
      Self::DetachPane(target) => (target, PaneAction::Detach),
      Self::DockPane(target) => (target, PaneAction::Dock),
      Self::ClosePane(target) => (target, PaneAction::Close),
      Self::UndoClose(UndoClose {
        terminal_id,
        ticket,
        stdin,
      }) => {
        let (terminal_id, ticket) = if stdin {
          read_close_receipt()?
        } else {
          terminal_id
            .zip(ticket)
            .ok_or(CommandError::InvalidPaneReceipt)?
        };
        (
          Target {
            terminal_id,
            view_id: None,
            revision: None,
          },
          PaneAction::Undo { ticket },
        )
      }
    };
    Ok(PaneEdit {
      terminal_id: target.terminal_id,
      action,
      source: guard(target.view_id, target.revision),
      destination,
    })
  }

  pub(super) async fn run<C: Connector>(self, connector: &C) -> Result<(), CommandError> {
    let edit = self.edit()?;
    let receipt = view_client(connector).await?.edit_pane(edit).await?;
    println!("{}", serde_json::to_string(&receipt)?);
    Ok(())
  }
}
