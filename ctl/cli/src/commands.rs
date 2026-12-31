use super::{Arguments, Command, RemotePlatform};
use ctl_client::{
  ConnectionTarget, CoreError, TaskTransport, Transport, open_task_transport_with_interaction,
  open_transport_with_interaction,
};
use ctmux_cli::{CommandError, ConnectFuture, Connector};
use std::path::PathBuf;
use std::sync::{
  Arc,
  atomic::{AtomicBool, Ordering},
};
use thiserror::Error;

#[cfg(all(test, unix))]
mod existing_master_tests;
mod reconnect;
#[cfg(all(test, unix, ctl_repository_tui_tests))]
mod tui_tests;
mod workspace;

fn validate_local_command_target(arguments: &Arguments) -> Result<(), CliError> {
  let error = match &arguments.command {
    Command::Components {
      command:
        crate::components::Command::Status { .. }
        | crate::components::Command::Restart { .. }
        | crate::components::Command::Stop { .. },
    } => return Ok(()),
    #[cfg(unix)]
    Command::Components {
      command: crate::components::Command::Update { .. },
    } => return Ok(()),
    Command::Components {
      command: crate::components::Command::Check { .. },
    } => CliError::ComponentsTarget,
    #[cfg(unix)]
    Command::Components { .. } => CliError::ComponentsTarget,
    Command::Setup(_) => CliError::SetupTarget,
    Command::Skill(_) => CliError::SkillTarget,
    Command::Passwords { .. } => CliError::PasswordsTarget,
    Command::Mesh { .. } => CliError::MeshTarget,
    Command::Logs(_) | Command::Audit(_) => CliError::HistoryTarget,
    Command::Who { .. } => CliError::WhoTarget,
    _ => return Ok(()),
  };
  if arguments.has_remote_target()
    || arguments.method.is_some()
    || arguments.remote_platform.is_some()
  {
    Err(error)
  } else {
    Ok(())
  }
}

fn validate_arguments(arguments: &Arguments) -> Result<(), CliError> {
  crate::caller_auth::validate(arguments).map_err(CliError::CallerAuthentication)?;
  // Clap checks conflicts in each command scope. Global saved-host options
  // can also arrive after the subcommand, beyond the top-level destination.
  if arguments.destination.is_some() && (arguments.host.is_some() || arguments.method.is_some()) {
    return Err(CliError::ConflictingTargets);
  }
  validate_local_command_target(arguments)?;
  if arguments.remote_platform.is_some() && !arguments.has_remote_target() {
    return Err(CliError::RemotePlatformTarget);
  }
  validate_terminal_command(&arguments.command)?;
  if arguments.has_remote_target() {
    if matches!(arguments.command, Command::Taskd { .. }) {
      return Err(CliError::RemoteTaskDaemonRestartUnsupported);
    }
    if matches!(arguments.command, Command::Ssh { .. } | Command::Scp { .. }) {
      return Err(CliError::CompatibilityHost);
    }
    if matches!(arguments.command, Command::Host { .. }) {
      return Err(CliError::HostManagementTarget);
    }
  }
  if matches!(
    arguments.command,
    Command::Vpn {
      command: crate::vpn::Command::Create { .. } | crate::vpn::Command::Remove { .. }
    }
  ) && (arguments.has_remote_target() || arguments.method.is_some())
  {
    return Err(crate::vpn::Error::LocalProfilesOnly.into());
  }
  if matches!(arguments.command, Command::Vpn { .. })
    && matches!(arguments.remote_platform, Some(RemotePlatform::Windows))
  {
    return Err(CliError::RemoteVpnUnsupported);
  }
  Ok(())
}

pub async fn run(arguments: Arguments) -> Result<i32, CliError> {
  validate_arguments(&arguments)?;
  if !arguments.has_remote_target() && arguments.method.is_none() {
    match &arguments.command {
      Command::Workspace { prefix } => return workspace::run(prefix).await,
      Command::Ctmux {
        command: ctmux_cli::Command::Workspace,
      } => {
        return workspace::run("Ctrl+b").await;
      }
      _ => {}
    }
  }
  if let Some(result) = crate::history::dispatch(&arguments.command) {
    result.map_err(CliError::History)?;
    return Ok(0);
  }
  match arguments.command {
    Command::Who { json } => {
      crate::who::run(json).map_err(CliError::Who)?;
      return Ok(0);
    }
    Command::Components { command } => {
      crate::components::run(
        command,
        arguments.host.as_deref(),
        arguments.destination.as_deref(),
        arguments.method.as_deref(),
        arguments.remote_platform,
      )
      .await
      .map_err(CliError::Components)?;
      return Ok(0);
    }
    Command::Setup(setup_arguments) => {
      crate::setup::run(setup_arguments).await?;
      return Ok(0);
    }
    Command::Skill(skill_arguments) => {
      crate::skill::run(skill_arguments)?;
      return Ok(0);
    }
    Command::Host { command } => {
      crate::host::run(command, arguments.method.as_deref()).await?;
      return Ok(0);
    }
    Command::Mesh { command } => return Ok(crate::mesh::run(command).await?),
    Command::Passwords { command, json } => {
      crate::passwords::run(command, json).await?;
      return Ok(0);
    }
    Command::Ssh {
      arguments: ssh_arguments,
    } => return Ok(crate::openssh::run_ssh(ssh_arguments, arguments.method.as_deref()).await?),
    Command::Scp {
      arguments: scp_arguments,
    } => {
      return Ok(crate::openssh::run_scp(
        scp_arguments,
        arguments.method.as_deref(),
      )?);
    }
    _ => {}
  }
  run_on_target(arguments).await
}

async fn run_on_target(mut arguments: Arguments) -> Result<i32, CliError> {
  let resolved = crate::target::resolve(
    arguments.host.as_deref(),
    arguments.destination.as_deref(),
    arguments.method.as_deref(),
  )
  .await?;
  let mut settings = resolved.target;
  if settings.is_local() && arguments.remote_platform.is_some() {
    return Err(CliError::RemotePlatformTarget);
  }
  if matches!(arguments.command, Command::Shell { shell: Some(_), .. }) && !settings.is_local() {
    return Err(CommandError::Shell("Windows shell profiles require a local Windows host.").into());
  }
  crate::target::apply_remote_platform(&mut settings, arguments.remote_platform);
  let platform = settings.remote_platform();
  if platform == ctl_client::RemotePlatform::Windows
    && matches!(arguments.command, Command::Vpn { .. })
  {
    return Err(CliError::RemoteVpnUnsupported);
  }
  let caller_auth = crate::caller_auth::prepare(&mut arguments, &mut settings)
    .await
    .map_err(CliError::CallerAuthentication)?;
  if let Some(authentication) = &caller_auth {
    match &arguments.command {
      Command::Shell { plain: true, .. } => {
        return crate::connection::caller_command(&settings, authentication, None, platform)
          .await
          .map_err(Into::into);
      }
      Command::Exec { command } => {
        return crate::connection::caller_command(
          &settings,
          authentication,
          Some(command),
          platform,
        )
        .await
        .map_err(Into::into);
      }
      _ => {}
    }
  }
  let mut connector = CtlConnector::new(settings.to_core(), settings);
  connector.caller_auth = caller_auth;
  // The updater can reproduce a saved route or an OpenSSH alias. It cannot
  // reproduce temporary SSH account and port overrides supplied to ctl.
  if arguments.user.is_none() && arguments.port.is_none() {
    connector.update_command = crate::remote::update_command(
      arguments.host.as_deref(),
      arguments.destination.as_deref(),
      arguments.method.as_deref(),
    );
  }
  run_selected(arguments.command, &connector, platform).await
}

async fn run_selected(
  command: Command,
  connector: &CtlConnector,
  platform: ctl_client::RemotePlatform,
) -> Result<i32, CliError> {
  match command {
    Command::Shell {
      session,
      resume,
      plain,
      cwd,
      shell,
    } => return run_shell(connector, session, resume, plain, cwd, shell).await,
    Command::Exec { command } => {
      return Ok(crate::connection::execute(&connector.settings, command, platform).await?);
    }
    Command::Port { command } => crate::port::run(&connector.settings, command).await?,
    Command::ComponentInfo
    | Command::Who { .. }
    | Command::Logs(_)
    | Command::Audit(_)
    | Command::Setup(_)
    | Command::Skill(_)
    | Command::Host { .. }
    | Command::Mesh { .. }
    | Command::Passwords { .. }
    | Command::Ssh { .. }
    | Command::Scp { .. } => {
      unreachable!("commands dispatched before target resolution")
    }
    Command::Components { .. } => {
      unreachable!("component store commands run before target resolution")
    }
    Command::Pane(pane) => ctmux_cli::run(pane.into(), connector).await?,
    Command::Session(session) => ctmux_cli::run(session.into(), connector).await?,
    Command::Workspace { prefix } => {
      ctmux_cli::run_workspace(connector, &prefix, Vec::new()).await?;
    }
    Command::Ctmux { command } => {
      ctmux_cli::run(command, connector).await?;
    }
    Command::Taskd {
      command: super::TaskdCommand::Restart,
    } => {
      if !connector.target.is_local() {
        return Err(CliError::RemoteTaskDaemonRestartUnsupported);
      }
      ctl_task_client::restart_daemon().await?;
      println!("ctl-taskd is ready");
    }
    Command::Task { command } => {
      ctl_task_cli::run_with_connector(command, connector).await?;
    }
    Command::Vpn { command } => {
      crate::vpn::run(command, &connector.settings).await?;
    }
  }
  Ok(0)
}

async fn run_shell(
  connector: &CtlConnector,
  session: Option<String>,
  resume: bool,
  plain: bool,
  cwd: Option<String>,
  shell: Option<ctl_core::windows_shell::WindowsShell>,
) -> Result<i32, CliError> {
  if plain {
    return Ok(crate::connection::plain_shell(&connector.settings, shell).await?);
  }
  require_terminal()?;
  let settings = ctmux_cli::Settings::load().map_err(CommandError::Tui)?;
  if resume {
    ctmux_cli::run_tui_with_startup_and_settings(
      connector,
      ctmux_cli::StartupMode::Resume,
      false,
      settings,
    )
    .await?;
    return Ok(0);
  }
  let attach_if_exists = session.is_some();
  let session =
    ctmux_cli::new_session_with_shell(connector, session, Vec::new(), cwd, attach_if_exists, shell)
      .await?;
  ctmux_cli::run_tui_with_startup_and_settings(
    connector,
    ctmux_cli::StartupMode::Standard(Some(session.session_id)),
    false,
    settings,
  )
  .await?;
  Ok(0)
}

fn validate_terminal_command(command: &Command) -> Result<(), CliError> {
  if matches!(
    command,
    Command::Workspace { .. }
      | Command::Ctmux {
        command: ctmux_cli::Command::Resume | ctmux_cli::Command::Workspace
      }
  ) {
    require_terminal()?;
  }
  Ok(())
}

fn require_terminal() -> Result<(), CliError> {
  use std::io::IsTerminal as _;
  if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
    return Err(CliError::TerminalRequired);
  }
  Ok(())
}

struct CtlConnector {
  caller_auth: Option<Arc<crate::caller_auth::CallerAuth>>,
  target: ConnectionTarget,
  settings: ctl_client::hosts::ConnectionTargetDto,
  update_command: Option<String>,
  terminal_ui_active: Arc<AtomicBool>,
  #[cfg(unix)]
  recovery_watch: Arc<ctl_client::recovery::RecoveryClient>,
  #[cfg(unix)]
  broker: Arc<crate::ssh_broker::MasterClient>,
}

impl CtlConnector {
  async fn interaction(&self) -> Result<ctl_client::SshInteraction, CtlConnectError> {
    if let Some(caller) = &self.caller_auth {
      let mut authentication = caller.authentication.clone();
      // Background channels must not compete with the TUI's terminal reader.
      // Explicit reconnect restores the terminal before allowing prompts again.
      authentication.allow_host_key_confirmation &=
        !self.terminal_ui_active.load(Ordering::Acquire);
      return Ok(ctl_client::SshInteraction::CallerSupplied(authentication));
    }
    ssh_interaction(
      &self.settings,
      #[cfg(unix)]
      &self.broker,
      !self.terminal_ui_active.load(Ordering::Acquire),
    )
    .await
  }

  fn new(target: ConnectionTarget, settings: ctl_client::hosts::ConnectionTargetDto) -> Self {
    Self {
      caller_auth: None,
      target,
      settings,
      update_command: None,
      terminal_ui_active: Arc::default(),
      #[cfg(unix)]
      recovery_watch: Arc::default(),
      #[cfg(unix)]
      broker: Arc::default(),
    }
  }

  async fn identified_remote(
    &self,
    interaction: &ctl_client::SshInteraction,
    service: ctl_client::RemoteService,
  ) -> Result<Option<ctl_client::SshTransport>, CtlConnectError> {
    let ConnectionTarget::Ssh {
      destination,
      options,
    } = &self.target
    else {
      return Ok(None);
    };
    if self.caller_auth.is_some() {
      return ctl_client::open_identified_ssh_service(destination, options, interaction, service)
        .await
        .map(Some)
        .map_err(Into::into);
    }
    let stream =
      ctl_client::open_identified_ssh_service(destination, options, interaction, service)
        .await
        .map_err(|error| {
          crate::remote::update_required(
            &error,
            options.remote_platform,
            self.update_command.as_deref(),
          )
          .map_or_else(|| CtlConnectError::from(error), CtlConnectError::from)
        })?;
    let identity = stream.remote_identity.as_ref().ok_or_else(|| {
      ctl_client::hosts::HostError::new(
        "identity_missing",
        "The remote host did not provide its saved identity.",
      )
    })?;
    self.settings.verify_remote_identity(identity)?;
    Ok(Some(stream))
  }

  fn for_interactive_session(&self, ctmux_socket: PathBuf) -> Self {
    Self {
      caller_auth: self.caller_auth.clone(),
      settings: self.settings.clone(),
      update_command: self.update_command.clone(),
      terminal_ui_active: Arc::clone(&self.terminal_ui_active),
      #[cfg(unix)]
      recovery_watch: Arc::clone(&self.recovery_watch),
      #[cfg(unix)]
      broker: Arc::clone(&self.broker),
      target: match &self.target {
        #[cfg(windows)]
        ConnectionTarget::LocalWsl { .. } => ConnectionTarget::LocalWsl { task_session: true },
        ConnectionTarget::Local { .. } => ConnectionTarget::Local {
          socket_path: ctmux_socket,
        },
        ConnectionTarget::Ssh { .. } => self.target.clone(),
      },
    }
  }
}

impl ctl_task_cli::Connector for CtlConnector {
  type Stream = TaskTransport;
  type Error = CtlConnectError;

  fn connect_task(&self) -> ctl_task_cli::ConnectFuture<'_, TaskTransport, CtlConnectError> {
    Box::pin(async {
      let interaction = self.interaction().await?;
      if let Some(stream) = self
        .identified_remote(&interaction, ctl_client::RemoteService::Task)
        .await?
      {
        return Ok(Transport::Ssh(stream));
      }
      open_task_transport_with_interaction(&self.target, &interaction)
        .await
        .map_err(Into::into)
    })
  }

  fn is_local_task_target(&self) -> bool {
    self.target.is_local() && !self.settings.is_wsl()
  }

  fn attach_interactive(
    &self,
    session: String,
    ctmux_socket: PathBuf,
  ) -> ctl_task_cli::AttachFuture<'_> {
    let connector = self.for_interactive_session(ctmux_socket);
    Box::pin(async move { ctl_task_cli::attach_session(session, &connector).await })
  }
}

impl Connector for CtlConnector {
  type Stream = Transport;
  type Error = CtlConnectError;

  fn connect(&self) -> ConnectFuture<'_, Transport, CtlConnectError> {
    Box::pin(async {
      let interaction = self.interaction().await?;
      if let Some(stream) = self
        .identified_remote(&interaction, ctl_client::RemoteService::Ctmux)
        .await?
      {
        return Ok(Transport::Ssh(stream));
      }
      open_transport_with_interaction(&self.target, &interaction)
        .await
        .map_err(Into::into)
    })
  }

  fn history_cache_key(&self, stream: &Transport) -> Option<String> {
    match (stream, &self.target) {
      #[cfg(windows)]
      (Transport::Local(_), ConnectionTarget::LocalWsl { .. }) => Some(format!(
        "local-wsl:{}",
        ctmux_ipc::wsl_socket_path().display()
      )),
      (Transport::Ssh(stream), _) => stream
        .remote_identity
        .as_ref()
        .map(|identity| format!("remote:{}", identity.remote_id)),
      (Transport::Local(_), ConnectionTarget::Local { socket_path }) => {
        let endpoint = std::path::absolute(socket_path).ok()?;
        Some(format!(
          "local:{}",
          hex::encode(endpoint.as_os_str().as_encoded_bytes())
        ))
      }
      _ => None,
    }
  }

  fn reconnect_interactive(&self) -> Option<ConnectFuture<'_, Transport, CtlConnectError>> {
    matches!(
      self.settings,
      ctl_client::hosts::ConnectionTargetDto::Ssh { .. }
    )
    .then(|| self.connect())
  }

  fn is_retryable(&self, error: &CtlConnectError) -> bool {
    reconnect::is_retryable(error)
  }

  fn is_authentication_required(&self, error: &CtlConnectError) -> bool {
    reconnect::is_authentication_required(error)
  }

  fn recovery_generation(&self) -> u64 {
    #[cfg(unix)]
    return self.recovery_watch.generation();
    #[cfg(not(unix))]
    0
  }

  fn set_terminal_ui_active(&self, active: bool) {
    self.terminal_ui_active.store(active, Ordering::Release);
    #[cfg(unix)]
    if active && self.caller_auth.is_none() {
      if let Ok(target) = self.settings.to_ssh_target() {
        self.recovery_watch.start(target);
      }
    } else {
      self.recovery_watch.stop();
    }
  }

  fn is_local(&self) -> bool {
    self.target.is_local()
  }

  fn is_wsl(&self) -> bool {
    self.settings.is_wsl()
  }

  fn label(&self) -> &str {
    self.target.label()
  }

  fn connection_kind(&self) -> &'static str {
    if self.target.is_local() {
      "local"
    } else {
      "SSH"
    }
  }

  fn client_name(&self) -> &'static str {
    "ctl"
  }

  fn status_prefix(&self) -> &'static str {
    "ctl"
  }
}

#[cfg(unix)]
async fn ssh_interaction(
  target: &ctl_client::hosts::ConnectionTargetDto,
  broker: &crate::ssh_broker::MasterClient,
  interactive: bool,
) -> Result<ctl_client::SshInteraction, CtlConnectError> {
  if target.is_local() {
    return Ok(ctl_client::SshInteraction::Inherit);
  }
  let ssh_target = target.to_ssh_target()?;
  match broker.existing_master(ssh_target.clone()).await {
    Ok(Some(control_path)) => {
      // An established transport already owns its route. Reusing it must not
      // restart a VPN or authenticate a gateway before opening another channel.
      // An explicit connection also publishes recovery to older blocked shells.
      // Keep background activity passive, and propagate failed or canceled
      // explicit requests without starting a second authentication attempt.
      let control_path = if interactive {
        broker.ensure_master(ssh_target.clone(), true).await?
      } else {
        control_path
      };
      return Ok(ctl_client::SshInteraction::Brokered {
        target: ssh_target,
        control_path,
      });
    }
    Ok(None) => {}
    Err(crate::ssh_broker::Error::Daemon { code, .. })
      if interactive && code == "ssh_host_disconnected" => {}
    Err(error) => return Err(error.into()),
  }
  crate::target::ensure_vpn_with_interaction(target, interactive).await?;
  let control_path = broker
    .ensure_master(ssh_target.clone(), interactive)
    .await?;
  Ok(ctl_client::SshInteraction::Brokered {
    target: ssh_target,
    control_path,
  })
}

#[cfg(not(unix))]
async fn ssh_interaction(
  target: &ctl_client::hosts::ConnectionTargetDto,
  interactive: bool,
) -> Result<ctl_client::SshInteraction, CtlConnectError> {
  Ok(if interactive {
    crate::target::ensure_vpn(target).await?;
    ctl_client::SshInteraction::Inherit
  } else {
    ctl_client::SshInteraction::Batch
  })
}

#[derive(Debug, Error)]
enum CtlConnectError {
  #[error(transparent)]
  UpdateRequired(#[from] crate::remote::UpdateRequired),
  #[error(transparent)]
  Host(#[from] ctl_client::hosts::HostError),
  #[error(transparent)]
  Target(#[from] crate::target::Error),
  #[error(transparent)]
  Core(#[from] CoreError),
  #[cfg(unix)]
  #[error(transparent)]
  Broker(#[from] crate::ssh_broker::Error),
}

#[derive(Debug, Error)]
pub enum CliError {
  #[error(
    "Use ctl mesh with its own machine and route selectors. Omit --host, --destination, --method and --remote-platform."
  )]
  MeshTarget,
  #[error(transparent)]
  Mesh(#[from] crate::mesh::Error),
  #[error(
    "Run ctl who on the account that owns the connections. Omit --host, --destination, --method, and --remote-platform."
  )]
  WhoTarget,
  #[error("Could not list active service connections: {0}")]
  Who(std::io::Error),
  #[error("Caller-supplied SSH authentication failed: {0}")]
  CallerAuthentication(std::io::Error),
  #[error("History is local; omit --host, --destination, --method, and --remote-platform.")]
  HistoryTarget,
  #[error("Could not read local history: {0}")]
  History(std::io::Error),
  #[error(
    "Component catalog and bundle-store commands do not accept --host, --destination, --method, or --remote-platform."
  )]
  ComponentsTarget,
  #[error("Component maintenance failed: {0}")]
  Components(std::io::Error),
  #[error(transparent)]
  Setup(#[from] ctl_client::setup::Error),
  #[error(
    "Setup installs the local signed helper; omit --host, --destination, --method, and --remote-platform."
  )]
  SetupTarget,
  #[error(transparent)]
  Skill(#[from] crate::skill::Error),
  #[error(
    "Skill documentation is bundled locally; omit --host, --destination, --method, and --remote-platform."
  )]
  SkillTarget,
  #[error(
    "Passwords manage the local credential store; omit --host, --destination, --method, and --remote-platform."
  )]
  PasswordsTarget,
  #[error(transparent)]
  Passwords(#[from] crate::passwords::Error),
  #[error(transparent)]
  HostCommand(#[from] crate::host::Error),
  #[error(
    "Host management edits the local catalog; select a host with its positional name or ID, not --host or the top-level --destination."
  )]
  HostManagementTarget,
  #[error(transparent)]
  Host(#[from] ctl_client::hosts::HostError),
  #[error(transparent)]
  Connection(#[from] crate::connection::Error),
  #[error(transparent)]
  Port(#[from] crate::port::Error),
  #[error("Use the destination argument with ssh/scp, rather than --host or --destination.")]
  CompatibilityHost,
  #[error("--remote-platform requires --host or --destination.")]
  RemotePlatformTarget,
  #[error("--destination cannot be combined with --host or --method.")]
  ConflictingTargets,
  #[error("ctl shell requires a terminal; use ctl exec for commands or ctl ctmux new --detached.")]
  TerminalRequired,
  #[error("Remote VPN execution currently requires a Unix host.")]
  RemoteVpnUnsupported,
  #[error(transparent)]
  Vpn(#[from] crate::vpn::Error),
  #[error("ctl-taskd restart is only supported locally; run it on the task host")]
  RemoteTaskDaemonRestartUnsupported,
  #[error(transparent)]
  Ctmux(#[from] CommandError),
  #[error(transparent)]
  TaskDaemon(#[from] ctl_task_client::ClientError),
  #[error(transparent)]
  Task(#[from] ctl_task_cli::CommandError),
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(windows)]
  #[tokio::test]
  async fn direct_ssh_checks_vpn_routes_only_on_explicit_connect() {
    let target = serde_json::from_value(serde_json::json!({
      "kind": "ssh", "destination": "build", "vpn_connection_id": "local",
      "gateways": [
        { "gateway_id": "edge", "name": "Edge", "destination": "jump", "mode": "automatic" },
        { "gateway_id": "vpn:work", "name": "Work", "kind": "vpn", "destination": "work", "vpn_connection_id": "work", "mode": "automatic" }
      ]
    })).unwrap();
    assert!(matches!(
      ssh_interaction(&target, false).await,
      Ok(ctl_client::SshInteraction::Batch)
    ));
    assert!(matches!(
      ssh_interaction(&target, true).await,
      Err(CtlConnectError::Target(
        crate::target::Error::RemoteVpnUnsupported
      ))
    ));
    let direct = ctl_client::hosts::ConnectionTargetDto::ssh("build");
    assert!(matches!(
      ssh_interaction(&direct, true).await,
      Ok(ctl_client::SshInteraction::Inherit)
    ));
  }

  #[cfg(unix)]
  #[test]
  fn component_updates_accept_batch_targets_and_only_supported_package_choices() {
    use clap::Parser;
    let arguments = Arguments::try_parse_from([
      "ctl",
      "--host",
      "work",
      "--method",
      "vpn",
      "components",
      "update",
      "--hosts",
      "jump-a,jump-b",
      "--local",
      "--package",
      "ctl-agent",
      "--from",
      "build",
      "--local-build",
      "--ctld-package",
      "package",
      "--json",
    ])
    .unwrap();
    assert!(validate_local_command_target(&arguments).is_ok());
    let Command::Components {
      command:
        crate::components::Command::Update {
          hosts,
          local,
          package,
          from,
          local_build,
          ctld_package,
          json,
          ..
        },
    } = arguments.command
    else {
      panic!("expected a component update")
    };
    assert_eq!(hosts, ["jump-a", "jump-b"]);
    assert!(local && local_build && json);
    assert!(matches!(
      package,
      crate::components::UpdatePackage::CtlAgent
    ));
    assert_eq!(from, Some(PathBuf::from("build")));
    assert_eq!(ctld_package, Some(PathBuf::from("package")));
    for flags in [
      vec!["--package", "ctmuxd"],
      vec!["--local-build"],
      vec!["--from", "build", "--ctld-package", "package"],
    ] {
      assert!(
        Arguments::try_parse_from([vec!["ctl", "components", "update"], flags].concat()).is_err()
      );
    }
  }

  #[test]
  fn component_channel_checks_are_portable_and_reject_remote_targets() {
    use clap::Parser;
    for channel in ["nightly", "stable"] {
      let check =
        Arguments::try_parse_from(["ctl", "components", "check", "--channel", channel, "--json"])
          .unwrap();
      assert!(validate_arguments(&check).is_ok());
      assert!(matches!(
        check.command,
        Command::Components {
          command: crate::components::Command::Check {
            channel: Some(_),
            json: true
          }
        }
      ));
    }
    assert!(
      Arguments::try_parse_from(["ctl", "components", "check", "--channel", "latest"]).is_err()
    );
    for flags in [
      &["--host", "server"][..],
      &["--destination", "server"][..],
      &["--method", "route"][..],
      &["--remote-platform", "windows"][..],
    ] {
      let check = Arguments::try_parse_from(
        [vec!["ctl"], flags.to_vec(), vec!["components", "check"]].concat(),
      )
      .unwrap();
      assert!(matches!(
        validate_arguments(&check),
        Err(CliError::ComponentsTarget)
      ));
    }
  }

  #[cfg(unix)]
  #[test]
  fn component_update_sources_are_explicit_and_conflict_checked() {
    use clap::Parser;
    for channel in ["nightly", "stable"] {
      let update =
        Arguments::try_parse_from(["ctl", "components", "update", "--channel", channel]).unwrap();
      assert!(matches!(
        update.command,
        Command::Components {
          command: crate::components::Command::Update {
            channel: Some(_),
            selected: false,
            ..
          }
        }
      ));
    }
    for flags in [
      vec!["--channel", "nightly", "--selected"],
      vec!["--channel", "stable", "--from", "build"],
      vec!["--selected", "--from", "build"],
      vec!["--channel", "latest"],
    ] {
      assert!(
        Arguments::try_parse_from([vec!["ctl", "components", "update"], flags].concat()).is_err()
      );
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn component_store_commands_reject_connection_targets_before_io() {
    use clap::Parser;
    for flags in [
      &["--host", "remote"][..],
      &["--destination", "remote"][..],
      &["--method", "route"][..],
      &["--host", "remote", "--remote-platform", "unix"][..],
    ] {
      let mut args = vec!["ctl"];
      args.extend_from_slice(flags);
      args.extend(["components", "list"]);
      let arguments = Arguments::try_parse_from(args).unwrap();
      assert!(matches!(
        run(arguments).await,
        Err(CliError::ComponentsTarget)
      ));
    }
    assert!(
      Arguments::try_parse_from([
        "ctl",
        "components",
        "sync",
        "--from",
        "build",
        "--ctld-package",
        "package"
      ])
      .is_err()
    );
    assert!(
      Arguments::try_parse_from([
        "ctl",
        "components",
        "sync",
        "--from",
        "build",
        "--local-build",
        "--source",
        "ci"
      ])
      .is_err()
    );
  }

  #[tokio::test]
  async fn passwords_reject_remote_flags_before_preparing_helpers_or_connecting() {
    use clap::Parser;
    for flags in [
      vec!["--host", "work"],
      vec!["--destination", "work"],
      vec!["--method", "ssh"],
      vec!["--host", "work", "--remote-platform", "windows"],
    ] {
      for action in ["list", "remove", "clear"] {
        let arguments = Arguments::try_parse_from(
          [vec!["ctl"], flags.clone(), vec!["passwords", action]].concat(),
        )
        .unwrap();
        assert!(matches!(
          run(arguments).await,
          Err(CliError::PasswordsTarget)
        ));
      }
    }
  }

  #[tokio::test]
  async fn setup_rejects_remote_routing_before_download_or_connection() {
    use clap::Parser;
    for options in [
      vec!["--host", "work"],
      vec!["--destination", "work"],
      vec!["--host", "work", "--method", "ssh"],
      vec!["--host", "work", "--remote-platform", "windows"],
    ] {
      let arguments =
        Arguments::try_parse_from([vec!["ctl"], options, vec!["setup"]].concat()).unwrap();
      assert!(matches!(run(arguments).await, Err(CliError::SetupTarget)));
    }
  }

  #[tokio::test]
  async fn remote_vpn_profile_mutations_are_rejected_before_connecting() {
    use clap::Parser;

    for selector in ["--host", "--destination"] {
      for action in ["create", "remove"] {
        let arguments =
          Arguments::try_parse_from(["ctl", selector, "vpn-server", "vpn", action]).unwrap();
        assert!(matches!(
          run(arguments).await,
          Err(CliError::Vpn(crate::vpn::Error::LocalProfilesOnly))
        ));
      }
    }
  }

  #[tokio::test]
  async fn remote_daemon_restart_is_rejected_before_connecting() {
    use clap::Parser;
    for selector in ["--host", "--destination"] {
      let arguments =
        Arguments::try_parse_from(["ctl", selector, "task-server", "taskd", "restart"]).unwrap();
      assert!(matches!(
        run(arguments).await,
        Err(CliError::RemoteTaskDaemonRestartUnsupported)
      ));
    }
  }

  #[tokio::test]
  async fn temporary_targets_are_rejected_by_local_and_compatibility_commands() {
    use clap::Parser;
    for command in [
      &["logs"][..],
      &["audit"][..],
      &["skill"][..],
      &["host", "list"][..],
      &["ssh", "work"][..],
      &["scp", "work:file", "."][..],
    ] {
      let arguments = Arguments::try_parse_from(
        ["ctl", "--destination", "work"]
          .into_iter()
          .chain(command.iter().copied()),
      )
      .unwrap();
      assert!(matches!(
        run(arguments).await,
        Err(
          CliError::HistoryTarget
            | CliError::SkillTarget
            | CliError::HostManagementTarget
            | CliError::CompatibilityHost
        )
      ));
    }
  }

  #[tokio::test]
  async fn remote_platform_requires_an_explicit_target_before_connecting() {
    use clap::Parser;
    let arguments =
      Arguments::try_parse_from(["ctl", "--remote-platform", "windows", "ctmux", "list"]).unwrap();
    assert!(matches!(
      run(arguments).await,
      Err(CliError::RemotePlatformTarget)
    ));
  }

  #[tokio::test]
  async fn temporary_target_rejects_saved_options_after_the_subcommand() {
    use clap::Parser;
    for selector in ["--host", "--method"] {
      let arguments =
        Arguments::try_parse_from(["ctl", "--destination", "work", "shell", selector, "saved"])
          .unwrap();
      assert!(matches!(
        run(arguments).await,
        Err(CliError::ConflictingTargets)
      ));
    }
  }

  #[test]
  fn saved_windows_routes_keep_the_alias_and_allow_an_explicit_unix_override() {
    use ctl_client::hosts::ConnectionTargetDto;
    for (selection, platform) in [
      (None, ctl_client::RemotePlatform::Windows),
      (Some(RemotePlatform::Unix), ctl_client::RemotePlatform::Unix),
    ] {
      let mut settings = ConnectionTargetDto::ssh("user@configured");
      if let ConnectionTargetDto::Ssh {
        ssh_config_alias,
        remote_platform,
        ..
      } = &mut settings
      {
        *ssh_config_alias = Some("user@configured".into());
        *remote_platform = Some(ctl_client::RemotePlatform::Windows);
      }
      crate::target::apply_remote_platform(&mut settings, selection);
      let connector = CtlConnector::new(settings.to_core(), settings);
      let ConnectionTarget::Ssh { options, .. } = &connector.target else {
        panic!("expected SSH transport");
      };
      assert_eq!(options.remote_platform, platform);
      let target = connector.settings.to_ssh_target().unwrap();
      assert_eq!(target.destination, "user@configured");
      assert_eq!(target.ssh_config_alias.as_deref(), Some("user@configured"));
      assert_eq!(
        target.uses_ssh_config_master(),
        platform == ctl_client::RemotePlatform::Unix
      );
      assert!(target.hostname.is_none() && target.user.is_none() && target.port.is_none());
    }
  }

  #[tokio::test]
  async fn caller_host_confirmation_is_quiet_in_tui_and_restored_for_explicit_reconnect() {
    use ctl_client::caller_auth::{Authentication, Credential};
    use ctl_client::hosts::ConnectionTargetDto;
    use std::ffi::OsStr;

    for credential in [
      Credential::Key(PathBuf::from("caller-key")),
      Credential::Password {
        endpoint: PathBuf::from("caller-password-endpoint"),
        token: "caller-password-token".into(),
      },
    ] {
      for caller_has_terminal in [true, false] {
        let authentication = Authentication {
          credential: credential.clone(),
          host_options: vec!["-o".into(), "StrictHostKeyChecking=ask".into()],
          prompt_program: PathBuf::from("caller-helper"),
          allow_host_key_confirmation: caller_has_terminal,
        };
        let caller = Arc::new(crate::caller_auth::CallerAuth::for_test(authentication));
        let settings = ConnectionTargetDto::ssh("caller-target");
        let mut connector = CtlConnector::new(settings.to_core(), settings);
        connector.caller_auth = Some(Arc::clone(&caller));
        let attachment = connector.for_interactive_session(PathBuf::from("ctmux.sock"));
        let mut original = std::process::Command::new("ssh");
        caller.authentication.configure(&mut original);

        for terminal_ui_active in [false, true, false] {
          // Interactive attachments share ownership of the host terminal.
          attachment.set_terminal_ui_active(terminal_ui_active);
          let ctl_client::SshInteraction::CallerSupplied(interaction) =
            connector.interaction().await.unwrap()
          else {
            panic!("caller credentials must remain the authentication mode");
          };
          let mut configured = std::process::Command::new("ssh");
          interaction.configure(&mut configured);
          assert_eq!(
            configured
              .get_envs()
              .find_map(|(key, value)| (key == "CTL_CALLER_CONFIRM_TTY").then_some(value)),
            Some(Some(OsStr::new(
              if caller_has_terminal && !terminal_ui_active {
                "1"
              } else {
                "0"
              }
            )))
          );
          assert_eq!(
            configured.get_args().collect::<Vec<_>>(),
            original.get_args().collect::<Vec<_>>()
          );
          let credential_environment = |command: &std::process::Command| {
            command
              .get_envs()
              .filter(|(key, _)| *key != "CTL_CALLER_CONFIRM_TTY")
              .map(|(key, value)| (key.to_owned(), value.map(OsStr::to_owned)))
              .collect::<Vec<_>>()
          };
          assert_eq!(
            credential_environment(&configured),
            credential_environment(&original)
          );
          assert_eq!(
            caller.authentication.allow_host_key_confirmation,
            caller_has_terminal
          );
        }
      }
    }
  }

  #[test]
  fn remote_interactive_sessions_keep_the_task_host_and_connection_options() {
    let target = ConnectionTarget::ssh_with_options(
      "task-server",
      ctl_client::SshConnectionOptions {
        remote_platform: ctl_client::RemotePlatform::Windows,
        hostname: Some("server.example".into()),
        user: Some("task-user".into()),
        port: Some(2222),
        identity_file: Some(PathBuf::from("task-key")),
        gateways: Vec::new(),
      },
    );
    let connector = CtlConnector {
      caller_auth: None,
      target: target.clone(),
      settings: ctl_client::hosts::ConnectionTargetDto::ssh("task-server"),
      update_command: Some("ctlup install --host='task-server'".into()),
      terminal_ui_active: Arc::default(),
      #[cfg(unix)]
      recovery_watch: Arc::default(),
      #[cfg(unix)]
      broker: Arc::default(),
    };
    let attachment = connector.for_interactive_session(PathBuf::from("/remote/ctmux.sock"));
    assert_eq!(attachment.target, target);
    assert_eq!(attachment.update_command, connector.update_command);
    #[cfg(unix)]
    assert!(Arc::ptr_eq(
      &attachment.recovery_watch,
      &connector.recovery_watch
    ));
    #[cfg(unix)]
    assert!(Arc::ptr_eq(&attachment.broker, &connector.broker));
  }

  #[test]
  fn local_interactive_sessions_use_the_backend_socket() {
    let connector = CtlConnector {
      caller_auth: None,
      settings: ctl_client::hosts::ConnectionTargetDto::Local,
      update_command: None,
      terminal_ui_active: Arc::default(),
      #[cfg(unix)]
      recovery_watch: Arc::default(),
      #[cfg(unix)]
      broker: Arc::default(),
      target: ConnectionTarget::Local {
        socket_path: PathBuf::from("/default/ctmux.sock"),
      },
    };
    let attachment = connector.for_interactive_session(PathBuf::from("/backend/ctmux.sock"));
    assert_eq!(
      attachment.target,
      ConnectionTarget::Local {
        socket_path: PathBuf::from("/backend/ctmux.sock"),
      }
    );
  }
}
