mod capture;
mod events;
mod list_panes;
pub mod panes;
mod send;
pub use capture::CapturePane;
pub use events::{Events, WatchPane};
pub use list_panes::ListPanes;
pub use panes::PaneCommand;
pub use send::SendPane;

use super::{Command, ShellCommand, shell};
use ctl_core::presence::display_label;
use ctl_core::windows_shell::WindowsShell;
use ctmux_client::session::{CreateSessionRequest, SessionClient, SessionId};
use ctmux_client::view::{SplitTerminalRequest, TerminalId, ViewClient};
use ctmux_client::{
  AttachExitReason, AttachRequest, AttachedSession, ClientError as ProtocolError, ClientIdentity,
  DEFAULT_PRESENTATION_WINDOW_BYTES, InteractiveAttachOptions, attach_interactive_with_options,
  current_terminal_size, get_shell_state, resume_attach,
};
use ctmux_ipc::Stream;
use ctmux_proto::{
  CodecError, ErrorCode, PromptPhase, SessionInfo, ShellType, SplitAxis, TuiHint, ViewInfo,
};
use std::error::Error;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::sleep;

const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(250);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(5);

pub type ConnectFuture<'a, Stream, ConnectError> =
  Pin<Box<dyn Future<Output = Result<Stream, ConnectError>> + Send + 'a>>;

/// Supplies a fresh raw `ctmux-proto` stream without owning ctmux commands.
pub trait Connector {
  type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;
  type Error: Error + Send + Sync + 'static;

  fn connect(&self) -> ConnectFuture<'_, Self::Stream, Self::Error>;

  /// Identifies the history cache for this particular authenticated stream.
  fn history_cache_key(&self, _stream: &Self::Stream) -> Option<String> {
    None
  }

  /// Prepare an explicit reconnect after the TUI releases terminal ownership.
  /// Automatic maintenance continues to use `connect` with interaction disabled.
  fn reconnect_interactive(&self) -> Option<ConnectFuture<'_, Self::Stream, Self::Error>> {
    None
  }

  /// Suspend direct host-terminal interaction while the shared TUI owns it.
  fn set_terminal_ui_active(&self, _active: bool) {}

  fn is_retryable(&self, error: &Self::Error) -> bool;
  /// Only a typed missing-authentication failure may resume after authorization.
  fn is_authentication_required(&self, _error: &Self::Error) -> bool {
    false
  }
  fn recovery_generation(&self) -> u64 {
    0
  }
  fn is_local(&self) -> bool;
  fn is_wsl(&self) -> bool {
    false
  }
  fn label(&self) -> &str;
  fn archive_key(&self) -> String {
    self.label().to_owned()
  }
  fn connection_kind(&self) -> &'static str;
  fn client_name(&self) -> &'static str;
  fn status_prefix(&self) -> &'static str;
}

struct TuiTransport<T>(T);

impl<T> ctmux_tui::Transport for TuiTransport<T>
where
  T: std::ops::Deref + Sync,
  T::Target: Connector + Sync,
{
  fn connect(&self) -> ctmux_tui::ConnectFuture<'_> {
    Box::pin(async move {
      let stream = self.0.connect().await?;
      Ok(Box::new(stream) as ctmux_tui::Stream)
    })
  }

  fn connect_pane(&self) -> ctmux_tui::PaneConnectFuture<'_> {
    Box::pin(async move {
      let stream = self.0.connect().await?;
      let history_cache = self
        .0
        .history_cache_key(&stream)
        .and_then(|key| ctmux_client::history_cache::HistoryCache::for_client("tui", key).ok());
      Ok((Box::new(stream) as ctmux_tui::Stream, history_cache))
    })
  }

  fn reconnect_interactive(&self) -> Option<ctmux_tui::ConnectFuture<'_>> {
    self.0.reconnect_interactive().map(|job| {
      Box::pin(async move { Ok(Box::new(job.await?) as ctmux_tui::Stream) })
        as ctmux_tui::ConnectFuture<'_>
    })
  }

  fn archive_key(&self) -> String {
    self.0.archive_key()
  }

  fn label(&self) -> &str {
    self.0.label()
  }

  fn is_local(&self) -> bool {
    self.0.is_local()
  }

  fn inherits_cwd(&self) -> bool {
    self.0.is_local() && !self.0.is_wsl()
  }

  fn is_retryable(&self, error: &ctmux_tui::Error) -> bool {
    error
      .downcast_ref::<<T::Target as Connector>::Error>()
      .is_none_or(|error| self.0.is_retryable(error))
  }

  fn is_authentication_required(&self, error: &ctmux_tui::Error) -> bool {
    error
      .downcast_ref::<<T::Target as Connector>::Error>()
      .is_some_and(|error| self.0.is_authentication_required(error))
  }

  fn recovery_generation(&self) -> u64 {
    self.0.recovery_generation()
  }

  fn set_terminal_ui_active(&self, active: bool) {
    self.0.set_terminal_ui_active(active);
  }
}

/// Adapt a lazily resolved saved route to the same transport used in focus.
pub fn workspace_host<'a, C, F, Fut, E>(name: String, resolve: F) -> ctmux_tui::WorkspaceHost<'a>
where
  C: Connector + Send + Sync + 'a,
  E: Error + Send + Sync + 'static,
  F: Fn() -> Fut + Send + Sync + 'a,
  Fut: Future<Output = Result<C, E>> + Send + 'a,
{
  ctmux_tui::WorkspaceHost::new(name, move || {
    let job = resolve();
    async move { Ok(TuiTransport(Box::new(job.await?))) }
  })
}

/// Open a workspace with one primary endpoint and optional saved routes.
///
/// # Errors
/// Returns configuration or terminal errors from the shared TUI.
pub async fn run_workspace<'a, C: Connector + Sync>(
  connector: &'a C,
  prefix: &str,
  saved: Vec<ctmux_tui::WorkspaceHost<'a>>,
) -> Result<(), CommandError> {
  let name = if connector.is_wsl() {
    "WSL"
  } else if connector.is_local() {
    "Local"
  } else {
    connector.label()
  };
  let primary =
    ctmux_tui::WorkspaceHost::new(
      name.into(),
      move || async move { Ok(TuiTransport(connector)) },
    );
  let mut hosts = vec![primary];
  hosts.extend(saved);
  ctmux_tui::run_workspace(hosts, prefix)
    .await
    .map_err(CommandError::Tui)
}

/// Open the shared terminal UI over the connector, including SSH.
///
/// # Errors
/// Returns configuration, transport, protocol, or terminal presentation errors.
pub async fn run_tui<C: Connector + Sync>(
  connector: &C,
  session: Option<String>,
  read_only: bool,
) -> Result<(), CommandError> {
  ctmux_tui::run_with_transport(&TuiTransport(connector), session, read_only)
    .await
    .map_err(CommandError::Tui)
}

/// Open the shared terminal UI using an explicit session startup policy.
///
/// # Errors
/// Returns configuration, transport, protocol, or terminal presentation errors.
pub async fn run_tui_with_startup<C: Connector + Sync>(
  connector: &C,
  startup: ctmux_tui::StartupMode,
  read_only: bool,
) -> Result<(), CommandError> {
  ctmux_tui::run_with_transport_startup(&TuiTransport(connector), startup, read_only)
    .await
    .map_err(CommandError::Tui)
}

/// Open the shared terminal UI using settings validated before session creation.
///
/// # Errors
/// Returns transport, protocol, or terminal presentation errors.
pub async fn run_tui_with_startup_and_settings<C: Connector + Sync>(
  connector: &C,
  startup: ctmux_tui::StartupMode,
  read_only: bool,
  settings: ctmux_tui::Settings,
) -> Result<(), CommandError> {
  ctmux_tui::run_with_transport_startup_and_settings(
    &TuiTransport(connector),
    startup,
    read_only,
    settings,
  )
  .await
  .map_err(CommandError::Tui)
}

/// Connector used by the standalone local `ctmux` executable.
#[derive(Debug, Clone)]
pub struct LocalConnector {
  socket_path: PathBuf,
}

impl LocalConnector {
  #[must_use]
  pub fn new(socket_path: PathBuf) -> Self {
    Self { socket_path }
  }
}

impl Connector for LocalConnector {
  type Stream = Stream;
  type Error = ctmux_ipc::ConnectError;

  fn connect(&self) -> ConnectFuture<'_, Self::Stream, Self::Error> {
    Box::pin(ctmux_ipc::connect_or_start_daemon(&self.socket_path))
  }

  fn is_retryable(&self, error: &Self::Error) -> bool {
    error.is_endpoint_unavailable()
  }

  fn is_local(&self) -> bool {
    true
  }

  fn label(&self) -> &'static str {
    "local"
  }

  fn archive_key(&self) -> String {
    self.socket_path.to_string_lossy().into_owned()
  }

  fn connection_kind(&self) -> &'static str {
    "local"
  }

  fn client_name(&self) -> &'static str {
    "ctmux"
  }

  fn status_prefix(&self) -> &'static str {
    "ctmux"
  }
}

/// Runs one canonical ctmux command through the supplied transport connector.
///
/// # Errors
///
/// Returns an error when the target cannot be reached, the protocol exchange
/// fails, or local command input such as the current directory is invalid.
pub async fn run<C>(command: Command, connector: &C) -> Result<(), CommandError>
where
  C: Connector + Sync,
{
  match command {
    Command::Workspace => run_workspace(connector, "Ctrl+b", Vec::new()).await,
    Command::Resume => run_tui_with_startup(connector, ctmux_tui::StartupMode::Resume, false).await,
    Command::New {
      name,
      cwd,
      shell,
      command,
      attach_if_exists,
      ..
    } => {
      let session =
        new_session_with_shell(connector, name, command, cwd, attach_if_exists, shell).await?;
      println!("{}\t{}", session.session_id, session.name);
      Ok(())
    }
    Command::View { session } => {
      let client = view_client(connector).await?;
      print_view(&client.get(SessionId(session)).await?);
      Ok(())
    }
    Command::Split {
      terminal_id,
      vertical,
      cwd,
      shell,
      command,
    } => split_terminal(connector, terminal_id, vertical, cwd, shell, command).await,
    Command::Panes(command) => command.run(connector).await,
    Command::Promote { terminal_id, name } => {
      let view = view_client(connector)
        .await?
        .promote(TerminalId(terminal_id), name)
        .await?;
      print_view(&view);
      Ok(())
    }
    Command::Merge {
      source,
      destination,
    } => {
      let view = view_client(connector)
        .await?
        .merge(SessionId(source), SessionId(destination))
        .await?;
      print_view(&view);
      Ok(())
    }
    Command::KillTerminal { terminal_id } => {
      view_client(connector)
        .await?
        .terminate_terminal(TerminalId(terminal_id))
        .await?;
      Ok(())
    }
    Command::List { unused, json } => list_sessions(connector, unused, json).await,
    Command::Clients { session, json } => list_clients(connector, session.as_deref(), json).await,
    Command::Archives => show_archives(None),
    Command::Archive { session_id } => show_archives(Some(&session_id)),
    Command::Events(options) => options.run(connector).await,
    Command::ListPanes(options) => options.run(connector).await,
    Command::SendPane(options) => options.run(connector).await,
    Command::CapturePane(options) => options.run(connector).await,
    Command::State { session, json } => show_shell_state(connector, &session, json).await,
    Command::Attach {
      session,
      resume_from,
      read_only,
      resize,
      target,
      ..
    } => {
      let session = resolve_session(connector, target.or(session)).await?;
      attach_session(connector, &session, resume_from, !read_only, resize).await
    }
    Command::Kill { session, target } => {
      let session = target.or(session).ok_or(CommandError::MissingSession)?;
      kill_session(connector, &session).await
    }
    Command::Rename { target, name } => rename_session(connector, target, name).await,
    Command::Shell {
      command: ShellCommand::Init { shell: shell_kind },
    } => {
      print!("{}", shell::init_script(shell_kind.into()));
      Ok(())
    }
  }
}

async fn split_terminal<C: Connector>(
  connector: &C,
  terminal_id: String,
  vertical: bool,
  mut cwd: Option<String>,
  shell: Option<WindowsShell>,
  command: Vec<String>,
) -> Result<(), CommandError> {
  let command = selected_command(connector, shell, command, &mut cwd)?;
  let view = view_client(connector)
    .await?
    .split(SplitTerminalRequest {
      terminal_id: TerminalId(terminal_id),
      axis: split_axis(vertical),
      command,
      cwd,
      terminal_size: current_terminal_size(),
    })
    .await?;
  print_view(&view);
  Ok(())
}

fn split_axis(vertical: bool) -> SplitAxis {
  if vertical {
    SplitAxis::Vertical
  } else {
    SplitAxis::Horizontal
  }
}

async fn rename_session<C: Connector>(
  connector: &C,
  target: String,
  name: String,
) -> Result<(), CommandError> {
  let view = view_client(connector).await?.get(SessionId(target)).await?;
  let stream = connector.connect().await.map_err(connection_error)?;
  let session = SessionClient::new(stream, client_identity(connector))
    .rename(SessionId(view.session_id), name)
    .await?;
  println!("{}\t{}", session.session_id, session.name);
  Ok(())
}

async fn view_client<C: Connector>(connector: &C) -> Result<ViewClient<C::Stream>, CommandError> {
  let stream = connector.connect().await.map_err(connection_error)?;
  Ok(ViewClient::new(stream, client_identity(connector)))
}

fn print_view(view: &ViewInfo) {
  println!(
    "{}",
    serde_json::to_string_pretty(view).expect("view serialization")
  );
}

/// Create a session, or reuse an exact name when requested.
///
/// # Errors
/// Returns transport, protocol, or working-directory errors.
pub async fn new_session<C: Connector>(
  connector: &C,
  name: Option<String>,
  command: Vec<String>,
  working_directory: Option<String>,
  attach_if_exists: bool,
) -> Result<SessionInfo, CommandError> {
  new_session_with_shell(
    connector,
    name,
    command,
    working_directory,
    attach_if_exists,
    None,
  )
  .await
}

fn selected_command<C: Connector>(
  connector: &C,
  shell: Option<WindowsShell>,
  command: Vec<String>,
  cwd: &mut Option<String>,
) -> Result<Vec<String>, CommandError> {
  if shell.is_none() {
    return Ok(command);
  }
  if !command.is_empty() {
    return Err(CommandError::Shell(
      "Choose either --shell or an explicit command.",
    ));
  }
  WindowsShell::local_command(
    shell,
    cfg!(windows) && connector.is_local(),
    connector.is_wsl(),
    cwd,
  )
  .map_err(CommandError::Shell)
}

/// Create a session with an optional local Windows profile.
///
/// # Errors
/// Returns an error for invalid profiles, directories, transport or protocol failures.
pub async fn new_session_with_shell<C: Connector>(
  connector: &C,
  name: Option<String>,
  command: Vec<String>,
  working_directory: Option<String>,
  attach_if_exists: bool,
  shell: Option<WindowsShell>,
) -> Result<SessionInfo, CommandError> {
  let mut working_directory = target_working_directory(connector, working_directory)?;
  let command = selected_command(connector, shell, command, &mut working_directory)?;
  let stream = connector.connect().await.map_err(connection_error)?;
  let response = SessionClient::new(stream, client_identity(connector))
    .create(CreateSessionRequest {
      name: name.clone(),
      command,
      cwd: working_directory,
      terminal_size: current_terminal_size(),
    })
    .await
    .map_err(CommandError::Protocol);
  match response {
    Ok(session) => Ok(session),
    Err(
      error @ CommandError::Protocol(ProtocolError::Server {
        code: ErrorCode::SessionAlreadyExists,
        ..
      }),
    ) if attach_if_exists => {
      let stream = connector.connect().await.map_err(connection_error)?;
      let sessions = SessionClient::new(stream, client_identity(connector))
        .list()
        .await?;
      sessions
        .into_iter()
        .find(|session| Some(&session.name) == name.as_ref())
        .ok_or(error)
    }
    Err(error) => Err(error),
  }
}

/// Resolve an explicit selector or choose the newest running session.
///
/// # Errors
/// Returns an error when discovery fails or there are no running sessions.
pub async fn resolve_session<C: Connector>(
  connector: &C,
  selected: Option<String>,
) -> Result<String, CommandError> {
  if let Some(selected) = selected {
    return Ok(selected);
  }
  let stream = connector.connect().await.map_err(connection_error)?;
  let sessions = SessionClient::new(stream, client_identity(connector))
    .list()
    .await?;
  sessions
    .into_iter()
    .filter(|session| session.status == ctmux_proto::SessionStatus::Running)
    .max_by_key(|session| session.created_at_ms)
    .map(|session| session.session_id)
    .ok_or(CommandError::MissingSession)
}

fn show_archives(id: Option<&str>) -> Result<(), CommandError> {
  let archives = ctmux_client::archive::ArchiveStore::for_client("tui")?.list_compact()?;
  println!("ID\tNAME\tARCHIVED_AT_MS\tEXPIRES_AT_MS");
  for archive in archives
    .into_iter()
    .filter(|archive| id.is_none_or(|id| id == archive.info.session_id))
  {
    println!(
      "{}\t{}\t{}\t{}",
      archive.info.session_id,
      archive.info.name,
      archive.info.archived_at_ms,
      archive.info.expires_at_ms.unwrap_or_default()
    );
    if id.is_some() {
      let multiple_panes = archive.panes.len() > 1;
      for pane in archive.panes {
        if multiple_panes {
          println!("\n{}", display_label(&pane.name));
        }
        if pane.history_gap {
          println!("[Some output is unavailable]");
        }
        for row in pane.rows {
          println!("{}", row.text);
        }
      }
    }
  }
  Ok(())
}

async fn session_usage<C: Connector>(
  connector: &C,
) -> Result<Vec<ctmux_proto::SessionUsage>, CommandError> {
  let stream = connector.connect().await.map_err(connection_error)?;
  Ok(
    SessionClient::new(stream, client_identity(connector))
      .list_with_clients()
      .await?,
  )
}

async fn list_sessions<C: Connector>(
  connector: &C,
  unused: bool,
  json: bool,
) -> Result<(), CommandError> {
  let mut sessions = session_usage(connector).await?;
  if unused {
    if sessions.iter().any(|row| row.clients.is_none()) {
      return Err(CommandError::UnknownPresence);
    }
    sessions.retain(|row| row.unused() == Some(true));
  }
  if json {
    println!("{}", serde_json::to_string(&sessions)?);
    return Ok(());
  }
  if sessions.is_empty() {
    println!(
      "{}",
      if unused {
        "no unused sessions"
      } else {
        "no sessions"
      }
    );
    return Ok(());
  }
  println!("NAME\tID\tSTATUS\tSIZE\tNEXT_SEQUENCE\tVIEWERS");
  for session in &sessions {
    print_session(session);
  }
  Ok(())
}

async fn list_clients<C: Connector>(
  connector: &C,
  selector: Option<&str>,
  json: bool,
) -> Result<(), CommandError> {
  let mut sessions = session_usage(connector).await?;
  if let Some(selector) = selector {
    // Match the daemon's root resolution: prefer an exact ID to a session name.
    let session = sessions
      .iter()
      .position(|row| row.session.session_id == selector)
      .or_else(|| sessions.iter().position(|row| row.session.name == selector))
      .ok_or_else(|| CommandError::SessionNotFound(display_label(selector)))?;
    sessions = vec![sessions.swap_remove(session)];
  }
  if json {
    println!("{}", serde_json::to_string(&sessions)?);
    return Ok(());
  }
  if sessions.is_empty() {
    println!("no sessions");
    return Ok(());
  }
  println!("SESSION\tCLIENT\tVERSION\tDEVICE\tINSTANCE\tCONNECTED\tRECONNECTING");
  for row in sessions {
    let name = display_label(&row.session.name);
    match row.clients {
      None => println!("{name}\tunknown (older daemon)"),
      Some(clients) if clients.is_empty() => println!("{name}\tunused"),
      Some(clients) => {
        for client in clients {
          let identity = &client.identity;
          println!(
            "{name}\t{}\t{}\t{}\t{}\t{}\t{}",
            display_label(&identity.client_name),
            display_label(&identity.client_version),
            display_label(identity.device_name.as_deref().unwrap_or("—")),
            display_label(&identity.instance_id),
            client.connected_attachments,
            client.reconnecting_attachments
          );
        }
      }
    }
  }
  Ok(())
}

async fn show_shell_state<C: Connector>(
  connector: &C,
  session: &str,
  json: bool,
) -> Result<(), CommandError> {
  let stream = connect(connector).await?;
  let state = get_shell_state(stream, &client_identity(connector), session).await?;
  let command_line = if state.shell_state.command_line_redacted {
    "redacted"
  } else if state.shell_state.current_command_line.is_some() {
    // State inspection reports availability without disclosing typed input.
    "available (not displayed)"
  } else {
    "none"
  };
  let running_command = if state.shell_state.running_command_redacted {
    "redacted"
  } else if state.shell_state.running_command.is_some() {
    // Keep this defensive branch non-disclosing if daemon policy changes.
    "available (not displayed)"
  } else {
    "none"
  };

  if json {
    // Explicit allowlist. Even a peer that sent command text cannot disclose it.
    let shell = &state.shell_state;
    let snapshot = serde_json::json!({
      "session": state.session.name,
      "session_id": state.session.session_id,
      "terminal_id": state.session.terminal_id,
      "shell": shell_type_name(shell.shell.shell_type),
      "cwd": shell.cwd,
      "cwd_display": shell.displayed_cwd(),
      "prompt_phase": prompt_phase_name(shell.prompt_phase),
      "tui_hint": tui_hint_name(shell.tui_hint),
      "command_line": command_line,
      "running_command": running_command,
      "revision": shell.revision,
      "observed_sequence": shell.observed_sequence,
      "program_status": shell.program_status,
    });
    println!("{snapshot}");
    return Ok(());
  }

  println!("SESSION\t{}", display_label(&state.session.name));
  println!(
    "SHELL\t{}",
    shell_type_name(state.shell_state.shell.shell_type)
  );
  println!(
    "CWD\t{}",
    state
      .shell_state
      .displayed_cwd()
      .map_or_else(|| "-".into(), escaped_for_terminal)
  );
  println!(
    "PROMPT_PHASE\t{}",
    prompt_phase_name(state.shell_state.prompt_phase)
  );
  println!("TUI_HINT\t{}", tui_hint_name(state.shell_state.tui_hint));
  println!("COMMAND_LINE\t{command_line}");
  println!("RUNNING_COMMAND\t{running_command}");
  println!("REVISION\t{}", state.shell_state.revision);
  println!("OBSERVED_SEQUENCE\t{}", state.shell_state.observed_sequence);
  if let Some(status) = state.shell_state.program_status {
    for record in &status.records {
      let app = status.app_for(record).unwrap_or("-");
      let id = record.id.as_deref().unwrap_or("/");
      let mut line = format!("PROGRAM\t{app}\t{id}\t{}", record.label());
      for text in [&record.title, &record.message].into_iter().flatten() {
        line.push('\t');
        line.push_str(&display_label(text));
      }
      println!("{line}");
    }
  }
  Ok(())
}

async fn kill_session<C: Connector>(connector: &C, session: &str) -> Result<(), CommandError> {
  let store = ctmux_client::archive::ArchiveStore::for_client("tui")?;
  let stream = connector.connect().await.map_err(connection_error)?;
  let archived = SessionClient::new(stream, client_identity(connector))
    .archive(SessionId(session.into()))
    .await?;
  if let Some(mut archive) = archived {
    let id = archive.info.session_id.clone();
    archive.info.host_key = Some(connector.archive_key());
    archive.info.reason = Some("Session terminated".into());
    store.save_compact(archive)?;
    let stream = connector.connect().await.map_err(connection_error)?;
    SessionClient::new(stream, client_identity(connector))
      .terminate(SessionId(id))
      .await?;
    return Ok(());
  }
  let view = match view_client(connector).await {
    Ok(client) => client.get(SessionId(session.into())).await.ok(),
    Err(_) => None,
  };
  let stream = connector.connect().await.map_err(connection_error)?;
  SessionClient::new(stream, client_identity(connector))
    .terminate(SessionId(
      view
        .as_ref()
        .map_or_else(|| session.to_owned(), |view| view.session_id.clone()),
    ))
    .await?;
  store.save(ctmux_client::archive::SessionArchive {
    session_id: view
      .as_ref()
      .map_or_else(|| session.to_owned(), |view| view.session_id.clone()),
    name: view
      .as_ref()
      .map_or_else(|| session.to_owned(), |view| view.session_name.clone()),
    host_key: connector.archive_key(),
    archived_at_ms: 0,
    expires_at_ms: 0,
    terminals: view.map_or_else(Vec::new, |view| {
      view
        .terminals
        .into_iter()
        .map(|terminal| ctmux_client::archive::ArchivedPane {
          terminal_id: terminal.terminal_id,
          reason: "Session terminated".into(),
          lines: Vec::new(),
          history_gap: true,
        })
        .collect()
    }),
  })?;
  Ok(())
}

/// Attach to a known session with the raw presenter and reconnect policy.
///
/// # Errors
/// Returns transport, protocol, or terminal presentation errors.
pub async fn attach_session<C: Connector>(
  connector: &C,
  session: &str,
  mut resume_from: Option<u64>,
  request_input_lease: bool,
  request_layout_lease: bool,
) -> Result<(), CommandError> {
  let identity = client_identity(connector);
  let mut terminal_selector = session.to_owned();
  let mut reconnect_delay = INITIAL_RECONNECT_DELAY;
  let mut recover_leases_after_connection_loss = false;
  let mut attachment_token = None;

  loop {
    let stream = match connector.connect().await {
      Ok(stream) => stream,
      Err(error) if connector.is_retryable(&error) => {
        wait_to_reconnect(connector.status_prefix(), &mut reconnect_delay, &error).await;
        continue;
      }
      Err(error) => return Err(connection_error(error)),
    };
    let request = AttachRequest {
      // The raw presenter restores the screen and leaves scrollback to
      // its host terminal. Select the smallest negotiated history window.
      history_rows: Some(1),
      session: terminal_selector.clone(),
      resume_from,
      terminal_size: current_terminal_size(),
      request_input_lease,
      request_layout_lease,
      request_command_line: false,
      request_running_command: false,
      presentation_window_bytes: DEFAULT_PRESENTATION_WINDOW_BYTES,
    };
    let attachment =
      open_raw_attachment(stream, &identity, attachment_token.as_deref(), request).await;
    let (stream, attached) = match attachment {
      Ok(attachment) => attachment,
      Err(ProtocolError::Server {
        code: ErrorCode::AttachmentResumeRejected,
        ..
      }) if attachment_token.is_some() => {
        attachment_token = None;
        recover_leases_after_connection_loss = true;
        continue;
      }
      Err(ProtocolError::Server {
        code: ErrorCode::SequenceAhead,
        ..
      }) if attachment_token.is_none()
        && recover_leases_after_connection_loss
        && resume_from.is_some() =>
      {
        // The previous cursor can outlive a daemon's durable workspace.
        // Preserve normal delta retries and ask for a checkpoint only when
        // the newly attached instance rejects that cursor.
        resume_from = None;
        continue;
      }
      Err(error) if is_retryable_protocol_error(&error) => {
        wait_to_reconnect(connector.status_prefix(), &mut reconnect_delay, &error).await;
        continue;
      }
      Err(error) => return Err(error.into()),
    };
    terminal_selector = attached.session.terminal_id.clone();
    attachment_token = Some(attached.attachment_token.clone());

    let interactive_options = interactive_attach_options(
      connector,
      &attached,
      recover_leases_after_connection_loss && request_input_lease,
      recover_leases_after_connection_loss && request_layout_lease,
    );
    reconnect_delay = INITIAL_RECONNECT_DELAY;
    match attach_interactive_with_options(stream, &attached, interactive_options).await {
      Ok(exit) => match exit.reason {
        AttachExitReason::Detached => {
          eprintln!(
            "{}: detached from {}:{session}",
            connector.status_prefix(),
            connector.label()
          );
          return Ok(());
        }
        AttachExitReason::SessionEnded { exit_code } => {
          eprintln!(
            "{}: {}:{session} ended with exit code {exit_code:?}; not reconnecting",
            connector.status_prefix(),
            connector.label()
          );
          return Ok(());
        }
        AttachExitReason::ConnectionClosed => {
          resume_from = exit.next_sequence;
          recover_leases_after_connection_loss = true;
          wait_to_reconnect(
            connector.status_prefix(),
            &mut reconnect_delay,
            format!("{} connection closed", connector.connection_kind()),
          )
          .await;
        }
      },
      Err(error) if is_retryable_protocol_error(&error) => {
        recover_leases_after_connection_loss = true;
        wait_to_reconnect(connector.status_prefix(), &mut reconnect_delay, &error).await;
      }
      Err(error) => return Err(error.into()),
    }
  }
}

async fn open_raw_attachment<S: AsyncRead + AsyncWrite + Unpin>(
  stream: S,
  identity: &ClientIdentity,
  attachment_token: Option<&str>,
  request: AttachRequest,
) -> Result<(S, AttachedSession), ProtocolError> {
  if let Some(token) = attachment_token {
    resume_attach(stream, identity, token.to_owned(), request).await
  } else {
    SessionClient::new(stream, identity.clone())
      .attach(request)
      .await
  }
}

fn interactive_attach_options(
  connector: &impl Connector,
  attached: &AttachedSession,
  reacquire_input: bool,
  reacquire_layout: bool,
) -> InteractiveAttachOptions {
  let reacquire_layout_lease = reacquire_layout && !attached.layout_lease.owned_by_client;
  InteractiveAttachOptions {
    reacquire_input_lease: reacquire_input && !attached.input_lease.owned_by_client,
    reacquire_layout_lease,
    resize_after_layout_reacquire: reacquire_layout_lease,
    history_compression: if connector.is_local() {
      ctmux_client::HistoryCompression::None
    } else {
      ctmux_client::HistoryCompression::Zstd
    },
  }
}

async fn connect<C: Connector>(connector: &C) -> Result<C::Stream, CommandError> {
  connector.connect().await.map_err(connection_error)
}

fn target_working_directory<C: Connector>(
  connector: &C,
  requested: Option<String>,
) -> Result<Option<String>, CommandError> {
  if requested.is_some() || !connector.is_local() || connector.is_wsl() {
    return Ok(requested);
  }
  let directory = std::env::current_dir().map_err(CommandError::CurrentDirectory)?;
  directory
    .into_os_string()
    .into_string()
    .map(Some)
    .map_err(CommandError::NonUtf8CurrentDirectory)
}

fn client_identity<C: Connector>(connector: &C) -> ClientIdentity {
  ClientIdentity {
    name: connector.client_name().into(),
    version: CLIENT_VERSION.into(),
  }
}

fn print_session(row: &ctmux_proto::SessionUsage) {
  let session = &row.session;
  let viewers = row.clients.as_ref().map_or_else(
    || "unknown (older daemon)".into(),
    |clients| {
      let count = clients
        .iter()
        .filter(|client| client.connected_attachments > 0)
        .count();
      let summary = match count {
        0 => "unused".into(),
        1 => "1 client".into(),
        _ => format!("{count} clients"),
      };
      let reconnecting = clients
        .iter()
        .filter(|client| client.reconnecting_attachments > 0)
        .count();
      if reconnecting > 0 {
        format!("{summary}, {reconnecting} reconnecting")
      } else {
        summary
      }
    },
  );
  println!(
    "{}\t{}\t{:?}\t{}x{}\t{}\t{}",
    display_label(&session.name),
    display_label(&session.session_id),
    session.status,
    session.terminal_size.columns,
    session.terminal_size.rows,
    session.next_sequence,
    viewers
  );
}

fn shell_type_name(shell_type: ShellType) -> &'static str {
  match shell_type {
    ShellType::Bash => "bash",
    ShellType::Fish => "fish",
    ShellType::Pwsh => "pwsh",
    ShellType::Zsh => "zsh",
    ShellType::Cmd => "cmd",
    ShellType::Sh => "sh",
    ShellType::Unknown => "unknown",
  }
}

fn prompt_phase_name(prompt_phase: PromptPhase) -> &'static str {
  match prompt_phase {
    PromptPhase::Unknown => "unknown",
    PromptPhase::AtPrompt => "at_prompt",
    PromptPhase::Editing => "editing",
    PromptPhase::Running => "running",
  }
}

fn tui_hint_name(tui_hint: TuiHint) -> &'static str {
  match tui_hint {
    TuiHint::Unknown => "unknown",
    TuiHint::Inline => "inline",
    TuiHint::AlternateScreen => "alternate_screen",
  }
}

fn escaped_for_terminal(value: &str) -> String {
  value.escape_default().to_string()
}

fn is_retryable_protocol_error(error: &ProtocolError) -> bool {
  match error {
    ProtocolError::UnexpectedEof => true,
    ProtocolError::Codec(CodecError::Io(source)) => !matches!(
      source.kind(),
      io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
    ),
    _ => false,
  }
}

async fn wait_to_reconnect(
  status_prefix: &str,
  delay: &mut Duration,
  reason: impl std::fmt::Display,
) {
  eprintln!(
    "{status_prefix}: connection interrupted ({reason}); reconnecting in {} ms",
    delay.as_millis()
  );
  sleep(*delay).await;
  *delay = delay.saturating_mul(2).min(MAX_RECONNECT_DELAY);
}

fn connection_error(error: impl Error + Send + Sync + 'static) -> CommandError {
  CommandError::Connection(Box::new(error))
}

#[derive(Debug, Error)]
pub enum CommandError {
  #[error("{0}")]
  Shell(&'static str),
  #[error("this daemon does not report client presence; --unused requires ctmux protocol 1.3.23")]
  UnknownPresence,
  #[error("expected a close-pane JSON receipt on standard input")]
  InvalidPaneReceipt,
  #[error("session '{0}' was not found")]
  SessionNotFound(String),
  #[error(transparent)]
  Json(#[from] serde_json::Error),
  #[error("could not write subscription output: {0}")]
  EventOutput(io::Error),
  #[error("could not write pane list: {0}")]
  PaneListOutput(io::Error),
  #[error("could not read pane input: {0}")]
  ReadPaneInput(io::Error),
  #[error("pane input must be UTF-8")]
  PaneInputEncoding,
  #[error("pane input was sent but the receipt could not be printed: {0}")]
  PaneReceiptOutput(io::Error),
  #[error("could not write pane capture: {0}")]
  CaptureOutput(io::Error),
  #[error("terminal UI failed: {0}")]
  Tui(#[source] Box<dyn Error + Send + Sync>),
  #[error("local archive failed: {0}")]
  Archive(#[from] io::Error),
  #[error("no running session; create one with ctmux new")]
  MissingSession,
  #[error("transport connection failed: {0}")]
  Connection(#[source] Box<dyn Error + Send + Sync>),
  #[error("could not determine the current working directory: {0}")]
  CurrentDirectory(io::Error),
  #[error("the current working directory is not valid UTF-8: {0:?}")]
  NonUtf8CurrentDirectory(std::ffi::OsString),
  #[error(transparent)]
  Protocol(#[from] ProtocolError),
  #[error("expected {expected}, received {actual}")]
  UnexpectedResponse {
    expected: &'static str,
    actual: String,
  },
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn local_connector_preserves_the_standalone_identity() {
    let connector = LocalConnector::new(std::path::Path::new("/tmp/ctmux.sock").into());
    assert!(connector.is_local());
    assert_eq!(connector.client_name(), "ctmux");
    assert_eq!(connector.status_prefix(), "ctmux");
  }
}
