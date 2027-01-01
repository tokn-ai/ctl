//! Shared command surface for the local `ctmux` CLI and `ctl ctmux`.

mod commands;
mod shell;

use clap::{Subcommand, ValueEnum};
use ctl_core::windows_shell::WindowsShell;

pub use commands::{
  CapturePane, CommandError, ConnectFuture, Connector, Events, ListPanes, LocalConnector,
  PaneCommand, SendPane, WatchPane, attach_session, new_session, new_session_with_shell, panes,
  resolve_session, run, run_tui, run_tui_with_startup, run_tui_with_startup_and_settings,
  run_workspace, workspace_host,
};
pub use ctmux_tui::{Settings, StartupMode, validate_prefix};

/// Canonical ctmux commands, independent of how the daemon is reached.
#[derive(Debug, Subcommand)]
pub enum Command {
  /// Browse and open sessions across your local and saved hosts.
  #[command(long_flag = "workspace")]
  Workspace,

  /// Pick an existing session, creating a shell only when none are running.
  #[command(long_flag = "resume")]
  Resume,

  /// Create a persistent terminal session.
  #[command(name = "new-session", visible_alias = "new")]
  New {
    /// Stable, human-readable session name.
    #[arg(long, short = 's', visible_short_alias = 'n')]
    name: Option<String>,

    /// Create without opening a terminal UI.
    #[arg(short = 'd', long)]
    detached: bool,

    /// Attach to the named session if it already exists.
    #[arg(short = 'A', long, requires = "name")]
    attach_if_exists: bool,

    /// Initial working directory. Local sessions default to the current directory.
    #[arg(long, short = 'c')]
    cwd: Option<String>,

    /// Local Windows shell profile. Omit to keep the default shell.
    #[arg(
      long,
      conflicts_with = "command",
      value_name = "cmd|powershell|pwsh|wsl|mingw"
    )]
    shell: Option<WindowsShell>,

    /// Program and arguments. Omit to use the target's default shell.
    #[arg(last = true)]
    command: Vec<String>,
  },

  /// List running sessions.
  #[command(name = "list-sessions", visible_aliases = ["ls", "list"])]
  List {
    /// Show sessions without any connected viewer.
    #[arg(long)]
    unused: bool,
    /// Print machine-readable session and viewer details.
    #[arg(long)]
    json: bool,
  },

  /// Show the clients viewing a session, or all sessions.
  #[command(visible_alias = "list-clients")]
  Clients {
    /// Session name or session ID.
    session: Option<String>,
    #[arg(long)]
    json: bool,
  },

  /// List retained read-only session archives.
  Archives,

  /// Open a retained session archive by ID.
  Archive { session_id: String },

  /// List stable terminal IDs across sessions, including detached panes.
  ListPanes(ListPanes),

  /// Inspect the server-owned layout and terminal IDs.
  View { session: String },

  /// Split a terminal, creating another terminal in the same view.
  Split {
    terminal_id: String,
    /// Stack panes vertically instead of side by side.
    #[arg(long)]
    vertical: bool,
    #[arg(long)]
    cwd: Option<String>,
    /// Local Windows shell profile for the new pane.
    #[arg(
      long,
      conflicts_with = "command",
      value_name = "cmd|powershell|pwsh|wsl|mingw"
    )]
    shell: Option<WindowsShell>,
    #[arg(last = true)]
    command: Vec<String>,
  },

  #[command(flatten)]
  Panes(PaneCommand),

  /// Move a terminal into a new top-level session.
  Promote {
    terminal_id: String,
    #[arg(long)]
    name: Option<String>,
  },

  /// Join the source and destination layouts in a horizontal split.
  Merge { source: String, destination: String },

  /// Terminate one terminal, keeping its siblings alive.
  KillTerminal { terminal_id: String },

  /// Watch terminal activity without attaching. Defaults to all sessions on this host.
  Events(Events),

  /// Write literal input to one terminal without attaching or taking its lease.
  ///
  /// Send 1–65,536 UTF-8 bytes. A viewer can be typing at the same time.
  /// Use --if-idle to require an unheld input lease.
  #[command(visible_alias = "send")]
  SendPane(SendPane),

  /// Print the rendered text of a live terminal without attaching.
  #[command(visible_alias = "capture")]
  CapturePane(CapturePane),

  /// Show shell metadata and program status for a session or terminal.
  State {
    session: String,
    /// Emit a machine-readable snapshot without command text.
    #[arg(long)]
    json: bool,
  },

  /// Attach to a session by name or ID.
  #[command(name = "attach-session", visible_aliases = ["attach", "a"])]
  Attach {
    /// Legacy positional target.
    #[arg(conflicts_with = "target")]
    session: Option<String>,

    /// Session name or ID; defaults to the newest running session.
    #[arg(short = 't', long)]
    target: Option<String>,

    /// Use the original single-terminal presenter instead of the TUI.
    #[arg(long)]
    raw: bool,

    /// Resume at this raw output byte sequence.
    #[arg(long = "from")]
    resume_from: Option<u64>,

    /// Attach without requesting the input lease.
    #[arg(long, short = 'r')]
    read_only: bool,

    /// Request layout ownership and explicitly resize the PTY to this terminal.
    #[arg(long)]
    resize: bool,
  },

  /// Terminate a session by name or ID.
  #[command(name = "kill-session", visible_alias = "kill")]
  Kill {
    #[arg(required_unless_present = "target", conflicts_with = "target")]
    session: Option<String>,
    #[arg(short = 't', long)]
    target: Option<String>,
  },

  /// Rename a session without replacing its terminals or attachments.
  #[command(name = "rename-session", visible_alias = "rename")]
  Rename {
    /// Session name or ID on the selected host.
    #[arg(short = 't', long)]
    target: String,
    /// New human-readable session name.
    name: String,
  },

  /// Print shell integration helpers that do not require a daemon connection.
  Shell {
    #[command(subcommand)]
    command: ShellCommand,
  },
}

#[derive(Debug, Subcommand)]
pub enum ShellCommand {
  /// Print a shell startup snippet for ctmux session awareness.
  Init {
    #[arg(value_enum)]
    shell: ShellKind,
  },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ShellKind {
  Bash,
  Zsh,
}

impl From<ShellKind> for shell::Shell {
  fn from(value: ShellKind) -> Self {
    match value {
      ShellKind::Bash => Self::Bash,
      ShellKind::Zsh => Self::Zsh,
    }
  }
}
