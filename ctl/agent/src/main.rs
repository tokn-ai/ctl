use clap::{Parser, Subcommand};
use ctl_agent::{ConnectConfig, Service, connect_stdio};
use std::env;
use std::path::PathBuf;
use thiserror::Error;
use tokio::io::AsyncReadExt as _;

#[derive(Debug, Parser)]
#[command(
  version = ctl_core::version_with_build_date!(),
  arg_required_else_help = true,
  args_conflicts_with_subcommands = true,
  about = "SSH remote-command gateway for ctl services"
)]
struct Arguments {
  /// Print version/build/protocol metadata without connecting to a service.
  #[arg(long, exclusive = true)]
  component_info: bool,
  #[command(subcommand)]
  command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
  /// Relay this SSH channel's standard streams to a fixed local service.
  Connect {
    #[arg(long, value_enum, default_value_t = Service::Ctmux)]
    service: Service,
    /// Send stable environment identity and installed version before relaying.
    #[arg(long)]
    identity: bool,
  },
  /// Share this SSH channel among fixed local services and UDP forwards.
  Multiplex,
  /// Perform one read-only file or Git operation supplied on stdin.
  Files,
  /// List TCP/UDP listeners without exposing process arguments or environment.
  Listeners {
    #[arg(long, value_enum, default_value_t = ctl_agent::listeners::Protocol::Tcp)]
    protocol: ctl_agent::listeners::Protocol,
  },
  /// Relay framed datagrams to a destination supplied on stdin.
  ForwardUdp,
  /// Print installed agent identity without opening or starting a service.
  Inspect,
  /// Inspect installed companions and existing owners without opening a service.
  InspectComponents,
  /// Manage this account's VPNs or open a TCP stream through a selected VPN.
  Vpn,
  /// End all ctmux sessions and start the installed daemon after explicit confirmation.
  RestartCtmux,
  /// Inspect the existing ctmux owner and wait for a separate confirmation frame.
  PrepareCtmuxRestart,
  /// Inspect and stop the existing ctmux owner after a separate confirmation frame.
  PrepareCtmuxStop,
}

#[tokio::main]
async fn main() {
  if let Err(error) = run(Arguments::parse()).await {
    eprintln!("ctl-agent: {error}");
    std::process::exit(1);
  }
}

async fn run(arguments: Arguments) -> Result<(), MainError> {
  if arguments.component_info {
    return print_component_info();
  }
  let _installation = ctl_core::installations::lease_current_executable()?;
  match arguments
    .command
    .expect("a subcommand is required unless component info was requested")
  {
    Command::Connect { service, identity } => {
      let mut config = ConnectConfig::new(ctmux_ipc::socket_path());
      config.service = service;
      config.record_presence = true;
      if identity {
        config.identity = Some(
          tokio::task::spawn_blocking(ctl_agent::identity::discover)
            .await
            .map_err(std::io::Error::other)??,
        );
      }
      config.ctmuxd_bin = companion_binary("ctmuxd");
      config.taskd_bin = companion_binary("ctl-taskd");
      connect_stdio(&config).await?;
    }
    Command::Multiplex => {
      let mut config = ConnectConfig::new(ctmux_ipc::socket_path());
      config.record_presence = true;
      config.identity = Some(
        tokio::task::spawn_blocking(ctl_agent::identity::discover)
          .await
          .map_err(std::io::Error::other)??,
      );
      config.ctmuxd_bin = companion_binary("ctmuxd");
      config.taskd_bin = companion_binary("ctl-taskd");
      ctl_agent::transport::serve_stdio(&config).await?;
    }
    Command::Files => run_files().await?,
    command @ (Command::PrepareCtmuxRestart | Command::PrepareCtmuxStop) => {
      run_ctmux_maintenance(command).await?;
    }
    Command::RestartCtmux => {
      let mut input = Vec::new();
      tokio::io::stdin()
        .take(8193)
        .read_to_end(&mut input)
        .await?;
      if input.len() > 8192 {
        return Err(std::io::Error::other("Restart request is too large.").into());
      }
      let request: ctl_proto::RemoteCtmuxRestartRequest = serde_json::from_slice(&input)?;
      let identity = tokio::task::spawn_blocking(ctl_agent::identity::discover)
        .await
        .map_err(std::io::Error::other)??;
      let mut config = ConnectConfig::new(ctmux_ipc::socket_path());
      config.ctmuxd_bin = companion_binary("ctmuxd");
      let result = ctl_agent::restart::restart_ctmux(
        &config,
        &request.expected_remote_id,
        &identity.remote_id,
      )
      .await?;
      println!("{}", serde_json::to_string(&result)?);
    }
    Command::InspectComponents => {
      let identity = tokio::task::spawn_blocking(ctl_agent::identity::inspect)
        .await
        .map_err(std::io::Error::other)??;
      let directory = env::current_exe()?
        .canonicalize()?
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing agent directory"))?
        .to_path_buf();
      ctl_agent::components::serve(
        &mut tokio::io::stdin(),
        &mut tokio::io::stdout(),
        &directory,
        &identity.remote_id,
      )
      .await?;
    }
    Command::Inspect => {
      let identity = tokio::task::spawn_blocking(ctl_agent::identity::inspect)
        .await
        .map_err(std::io::Error::other)??;
      println!("{}", serde_json::to_string(&identity)?);
    }
    Command::Vpn => run_vpn().await?,
    Command::ForwardUdp => ctl_agent::forwarding::serve_stdio().await?,
    Command::Listeners { protocol } => {
      let catalog =
        tokio::task::spawn_blocking(move || ctl_agent::listeners::discover_for(protocol))
          .await
          .map_err(std::io::Error::other)?;
      println!("{}", serde_json::to_string(&catalog)?);
    }
  }
  Ok(())
}

fn print_component_info() -> Result<(), MainError> {
  let info = ctl_core::embedded_component_info!("ctl-agent", &ctl_agent::COMPONENT_CONTRACTS);
  println!(
    "{}",
    serde_json::to_string(&info.with_build_date(env!("CTL_BUILT_AT")))?
  );
  Ok(())
}

async fn run_files() -> Result<(), MainError> {
  let identity = tokio::task::spawn_blocking(ctl_agent::identity::discover)
    .await
    .map_err(std::io::Error::other)??;
  ctl_agent::transport::serve_files_stdio(&identity).await?;
  Ok(())
}

async fn run_ctmux_maintenance(command: Command) -> Result<(), MainError> {
  let identity = tokio::task::spawn_blocking(ctl_agent::identity::inspect)
    .await
    .map_err(std::io::Error::other)??;
  let mut config = ConnectConfig::new(ctmux_ipc::socket_path());
  config.ctmuxd_bin = companion_binary("ctmuxd");
  if matches!(command, Command::PrepareCtmuxStop) {
    ctl_agent::maintenance::prepare_ctmux_stop(
      &mut tokio::io::stdin(),
      &mut tokio::io::stdout(),
      &config,
      &identity.remote_id,
    )
    .await?;
  } else {
    ctl_agent::maintenance::prepare_ctmux_restart(
      &mut tokio::io::stdin(),
      &mut tokio::io::stdout(),
      &config,
      &identity.remote_id,
    )
    .await?;
  }
  Ok(())
}

fn companion_binary(name: &str) -> Option<PathBuf> {
  let current = env::current_exe().ok()?;
  if name == "ctld" {
    let app = current.parent()?.join("ctld.app/Contents/MacOS/ctld");
    if app.is_file() {
      return Some(app);
    }
  }
  let sibling = current.with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX));
  (sibling.is_absolute() && sibling.is_file()).then_some(sibling)
}

async fn run_vpn() -> Result<(), MainError> {
  let identity = tokio::task::spawn_blocking(ctl_agent::identity::discover)
    .await
    .map_err(std::io::Error::other)??;
  let mut client = ctl_ipc::vpn::Client::new(ctl_ipc::default_socket_path());
  if let Some(executable) = companion_binary("ctld") {
    client = client.with_daemon_executable(executable);
  }
  ctl_agent::vpn::serve_stdio(&client, &identity).await?;
  Ok(())
}

#[derive(Debug, Error)]
enum MainError {
  #[error(transparent)]
  Agent(#[from] ctl_agent::AgentError),
  #[error("remote operation failed: {0}")]
  Identity(#[from] std::io::Error),
  #[error("invalid remote operation JSON: {0}")]
  Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn component_metadata_never_requires_a_remote_service_command() {
    let request = Arguments::try_parse_from(["ctl-agent", "--component-info"]).unwrap();
    assert!(request.component_info);
    assert!(request.command.is_none());
    assert!(Arguments::try_parse_from(["ctl-agent", "--component-info", "connect"]).is_err());
  }

  #[test]
  fn connect_defaults_to_ctmux_and_accepts_task_service() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "connect"])
        .unwrap()
        .command
        .unwrap(),
      Command::Connect {
        service: Service::Ctmux,
        identity: false
      }
    ));
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "connect", "--service", "task"])
        .unwrap()
        .command
        .unwrap(),
      Command::Connect {
        service: Service::Task,
        identity: false
      }
    ));
  }

  #[test]
  fn connect_accepts_identity_for_each_service() {
    for (args, expected) in [
      (vec!["ctl-agent", "connect", "--identity"], Service::Ctmux),
      (
        vec!["ctl-agent", "connect", "--identity", "--service", "task"],
        Service::Task,
      ),
    ] {
      let Command::Connect { service, identity } =
        Arguments::try_parse_from(args).unwrap().command.unwrap()
      else {
        panic!("expected connect command")
      };
      assert_eq!(service, expected);
      assert!(identity);
    }
  }

  #[test]
  fn connect_rejects_arbitrary_endpoints_and_commands() {
    for arguments in [
      vec!["connect", "--service", "control"],
      vec!["connect", "--service", "ctl-taskd"],
      vec!["connect", "--service", "/tmp/ctl-taskd.sock"],
      vec!["connect", "--socket", "/tmp/ctl-taskd.sock"],
      vec![
        "connect",
        "--service",
        "task",
        "--taskd-bin",
        "/tmp/ctl-taskd",
      ],
      vec!["connect", "--service", "task", "sh"],
      vec!["connect", "--service", "task; sh"],
      vec!["exec", "sh"],
    ] {
      assert!(
        Arguments::try_parse_from(std::iter::once("ctl-agent").chain(arguments.clone())).is_err(),
        "must reject {arguments:?}"
      );
    }
  }

  #[test]
  fn multiplex_exposes_only_fixed_logical_services() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "multiplex"])
        .unwrap()
        .command,
      Some(Command::Multiplex)
    ));
    for argument in ["--socket", "--ctld-bin", "--command", "--service"] {
      assert!(Arguments::try_parse_from(["ctl-agent", "multiplex", argument, "value"]).is_err());
    }
  }

  #[test]
  fn files_accepts_no_path_or_command_arguments() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "files"])
        .unwrap()
        .command,
      Some(Command::Files)
    ));
    for argument in ["--path", "--socket", "--command", "file.txt"] {
      assert!(Arguments::try_parse_from(["ctl-agent", "files", argument]).is_err());
    }
  }

  #[test]
  fn vpn_exposes_only_the_fixed_request_endpoint() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "vpn"])
        .unwrap()
        .command,
      Some(Command::Vpn)
    ));
    for argument in ["--socket", "--ctld-bin", "--env-file", "sh"] {
      assert!(Arguments::try_parse_from(["ctl-agent", "vpn", argument, "/tmp/untrusted"]).is_err());
    }
  }

  #[test]
  fn restart_is_a_fixed_operation_without_arbitrary_targets() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "restart-ctmux"])
        .unwrap()
        .command
        .unwrap(),
      Command::RestartCtmux
    ));
    for operation in [
      "restart-ctmux",
      "prepare-ctmux-restart",
      "prepare-ctmux-stop",
      "inspect",
      "inspect-components",
    ] {
      assert!(Arguments::try_parse_from(["ctl-agent", operation]).is_ok());
      for argument in ["--socket", "--pid", "--command", "--service"] {
        assert!(Arguments::try_parse_from(["ctl-agent", operation, argument, "anything"]).is_err());
      }
    }
  }

  #[test]
  fn listeners_is_a_fixed_argument_free_operation() {
    assert!(matches!(
      Arguments::try_parse_from(["ctl-agent", "listeners"])
        .unwrap()
        .command
        .unwrap(),
      Command::Listeners {
        protocol: ctl_agent::listeners::Protocol::Tcp
      }
    ));
    assert!(Arguments::try_parse_from(["ctl-agent", "listeners", "--command", "sh"]).is_err());
    for protocol in ["tcp", "udp", "any"] {
      assert!(
        Arguments::try_parse_from(["ctl-agent", "listeners", "--protocol", protocol]).is_ok()
      );
    }
    assert!(Arguments::try_parse_from(["ctl-agent", "listeners", "--protocol", "raw"]).is_err());
    assert!(Arguments::try_parse_from(["ctl-agent", "forward-udp"]).is_ok());
    for argument in ["--host", "--port", "--command"] {
      assert!(Arguments::try_parse_from(["ctl-agent", "forward-udp", argument, "value"]).is_err());
    }
  }
}
