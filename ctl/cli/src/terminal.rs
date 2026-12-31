//! Short, host-scoped commands lower to the same typed actions as `ctl ctmux`.
use clap::{Args, Subcommand};
use ctl_core::windows_shell::WindowsShell;
use ctmux_cli::{Command, PaneCommand, panes};

#[derive(Debug, Args)]
pub(super) struct Launch {
  /// Initial working directory on the selected host.
  #[arg(long, short = 'c')]
  cwd: Option<String>,
  /// Local Windows shell profile.
  #[arg(
    long,
    conflicts_with = "command",
    value_name = "cmd|powershell|pwsh|wsl|mingw"
  )]
  shell: Option<WindowsShell>,
  /// Program and arguments. Omit to use the default shell.
  #[arg(last = true)]
  command: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(super) enum Pane {
  /// List stable terminal IDs, including detached panes.
  #[command(visible_alias = "ls")]
  List(ctmux_cli::ListPanes),
  /// Read the screen or recent scrollback without attaching.
  Capture(ctmux_cli::CapturePane),
  /// Send explicit input without attaching or changing the input owner.
  ///
  /// Write 1–65,536 UTF-8 bytes to one live terminal. A viewer can be typing
  /// at the same time. Use --if-idle to require an unheld input lease.
  Send(ctmux_cli::SendPane),
  /// Watch events for one terminal or every pane on the selected host.
  Watch(ctmux_cli::WatchPane),
  /// Inspect shell metadata and program status without command text.
  State {
    /// Terminal ID or session selector. A session selects its first terminal.
    target: String,
    /// Print the state snapshot as JSON.
    #[arg(long)]
    json: bool,
  },
  /// Create a terminal beside an existing pane.
  Split {
    /// Stable ID of the terminal to split.
    terminal_id: String,
    /// Stack the panes vertically.
    #[arg(long)]
    vertical: bool,
    #[command(flatten)]
    launch: Launch,
  },
  /// Place a running terminal beside a tiled anchor on this host.
  Move(panes::MovePane),
  /// Float or reposition a pane using canvas percentages.
  Float(panes::FloatPane),
  /// Hide a pane for all viewers while keeping its process running.
  Detach(panes::Target),
  /// Return a floating or detached pane to the grid.
  Dock(panes::Target),
  /// Move the running terminal to its own session.
  Promote {
    /// Stable ID of the terminal to move.
    terminal_id: String,
    /// Name of the new session.
    #[arg(long)]
    name: Option<String>,
  },
  /// Close for up to 60 seconds and print a private undo receipt.
  Close(panes::Target),
  /// Restore a closed pane with its receipt.
  Undo(panes::UndoClose),
}

impl From<Pane> for Command {
  fn from(pane: Pane) -> Self {
    match pane {
      Pane::List(options) => Self::ListPanes(options),
      Pane::Capture(options) => Self::CapturePane(options),
      Pane::Send(options) => Self::SendPane(options),
      Pane::Watch(options) => Self::Events(options.into()),
      Pane::State { target, json } => Self::State {
        session: target,
        json,
      },
      Pane::Split {
        terminal_id,
        vertical,
        launch,
      } => Self::Split {
        terminal_id,
        vertical,
        cwd: launch.cwd,
        shell: launch.shell,
        command: launch.command,
      },
      Pane::Move(options) => Self::Panes(PaneCommand::MovePane(options)),
      Pane::Float(options) => Self::Panes(PaneCommand::FloatPane(options)),
      Pane::Detach(target) => Self::Panes(PaneCommand::DetachPane(target)),
      Pane::Dock(target) => Self::Panes(PaneCommand::DockPane(target)),
      Pane::Promote { terminal_id, name } => Self::Promote { terminal_id, name },
      Pane::Close(target) => Self::Panes(PaneCommand::ClosePane(target)),
      Pane::Undo(options) => Self::Panes(PaneCommand::UndoClose(options)),
    }
  }
}

#[derive(Debug, Subcommand)]
pub(super) enum Session {
  /// Create a detached session and print its ID and name.
  #[command(visible_alias = "new")]
  Create {
    /// Optional session name.
    name: Option<String>,
    #[command(flatten)]
    launch: Launch,
  },
  /// List sessions on the selected host.
  #[command(visible_alias = "ls")]
  List {
    /// Show only sessions without connected viewers.
    #[arg(long)]
    unused: bool,
    /// Print session records as JSON.
    #[arg(long)]
    json: bool,
  },
  /// Attach to an existing session by name or ID. Detach with Ctrl+].
  Attach {
    session: String,
    /// Attach without requesting the input lease.
    #[arg(long, short = 'r')]
    read_only: bool,
    /// Request layout ownership and resize to this terminal.
    #[arg(long)]
    resize: bool,
  },
  /// Inspect the session's layout and terminal IDs as JSON.
  View { session: String },
  /// Show viewers of one session or all sessions.
  Clients {
    /// Limit the list to a session by name or ID.
    session: Option<String>,
    /// Print viewer records as JSON.
    #[arg(long)]
    json: bool,
  },
  /// Change the session name while keeping its terminals running.
  Rename { session: String, name: String },
  /// Terminate the session and all of its panes.
  #[command(visible_alias = "kill")]
  Terminate { session: String },
}

impl From<Session> for Command {
  fn from(session: Session) -> Self {
    match session {
      Session::Create { name, launch } => Self::New {
        name,
        detached: true,
        attach_if_exists: false,
        cwd: launch.cwd,
        shell: launch.shell,
        command: launch.command,
      },
      Session::List { unused, json } => Self::List { unused, json },
      Session::Attach {
        session,
        read_only,
        resize,
      } => Self::Attach {
        session: Some(session),
        target: None,
        raw: true,
        resume_from: None,
        read_only,
        resize,
      },
      Session::View { session } => Self::View { session },
      Session::Clients { session, json } => Self::Clients { session, json },
      Session::Rename { session, name } => Self::Rename {
        target: session,
        name,
      },
      Session::Terminate { session } => Self::Kill {
        session: Some(session),
        target: None,
      },
    }
  }
}
