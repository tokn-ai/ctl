use clap::Parser;
use ctmux_cli::{Command, LocalConnector};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
  name = "ctmux",
  version = ctl_core::version_with_build_date!(),
  about = "Persistent terminal sessions and multi-host workspaces"
)]
struct Arguments {
  /// Print build and supported protocol metadata without connecting to a daemon.
  #[arg(long)]
  component_info: bool,
  /// Override the local endpoint (Unix socket or Windows named pipe).
  #[arg(long, short = 'S', global = true)]
  socket: Option<PathBuf>,

  /// TUI command prefix: Ctrl+letter or Alt+letter.
  #[arg(long, global = true, default_value = "Ctrl+b", value_parser = ctmux_tui::validate_prefix)]
  prefix: String,

  #[command(subcommand)]
  command: Option<Command>,
}

#[tokio::main]
async fn main() {
  let arguments = Arguments::parse();
  let _installation = if arguments.component_info {
    None
  } else {
    ctl_core::installations::lease_current_executable().unwrap_or_else(|error| {
      eprintln!("ctmux: could not retain its installation: {error}");
      std::process::exit(1);
    })
  };
  if let Err(error) = run(arguments).await {
    eprintln!("ctmux: {error}");
    std::process::exit(1);
  }
}

async fn workspace(socket: Option<PathBuf>, prefix: &str) -> ctmux_tui::Result<()> {
  ctmux_tui::ensure_terminal()?;
  if socket.is_none() {
    // Installed bundles keep the saved-host catalog and SSH policy in ctl.
    // Delegate this invocation once, never individual keystrokes or requests.
    let companion =
      std::env::current_exe()?.with_file_name(format!("ctl{}", std::env::consts::EXE_SUFFIX));
    if companion.is_file() {
      let mut command = std::process::Command::new(companion);
      command.args(["workspace", "--prefix", prefix]);
      #[cfg(unix)]
      {
        use std::os::unix::process::CommandExt;
        return Err(command.exec().into());
      }
      #[cfg(not(unix))]
      std::process::exit(command.status()?.code().unwrap_or(1));
    }
  }
  let connector = LocalConnector::new(socket.unwrap_or_else(ctmux_ipc::socket_path));
  ctmux_cli::run_workspace(&connector, prefix, Vec::new()).await?;
  Ok(())
}

fn print_component_info() -> ctmux_tui::Result<()> {
  let info = ctl_core::embedded_component_info!("ctmux", &ctmux_ipc::COMPONENT_CONTRACTS);
  println!(
    "{}",
    serde_json::to_string(&info.with_build_date(env!("CTL_BUILT_AT")))?
  );
  Ok(())
}

async fn run(arguments: Arguments) -> ctmux_tui::Result<()> {
  if arguments.component_info {
    return print_component_info();
  }
  if matches!(arguments.command, Some(Command::Workspace)) {
    return workspace(arguments.socket, &arguments.prefix).await;
  }
  let socket = arguments.socket.unwrap_or_else(ctmux_ipc::socket_path);
  let connector = LocalConnector::new(socket.clone());
  let command = arguments.command.unwrap_or(Command::New {
    name: None,
    cwd: None,
    shell: None,
    command: Vec::new(),
    detached: false,
    attach_if_exists: false,
  });
  if matches!(command, Command::Resume) {
    return ctmux_tui::run_with_startup(
      ctmux_tui::Options {
        socket,
        archive: None,
        session: None,
        read_only: false,
        prefix: arguments.prefix,
      },
      ctmux_tui::StartupMode::Resume,
    )
    .await;
  }
  if let Command::Archive { session_id } = command {
    return ctmux_tui::run(ctmux_tui::Options {
      socket,
      archive: Some(session_id),
      session: None,
      read_only: true,
      prefix: arguments.prefix,
    })
    .await;
  }
  let (session, read_only, settings) = match command {
    Command::New {
      name,
      cwd,
      shell,
      command,
      detached,
      attach_if_exists,
    } => {
      let settings = if detached {
        None
      } else {
        ctmux_tui::ensure_terminal()?;
        Some(ctmux_tui::Settings::load()?)
      };
      let session =
        ctmux_cli::new_session_with_shell(&connector, name, command, cwd, attach_if_exists, shell)
          .await?;
      let Some(settings) = settings else {
        println!("{}\t{}", session.session_id, session.name);
        return Ok(());
      };
      (session.session_id, false, settings)
    }
    Command::Attach {
      session,
      target,
      raw: false,
      resume_from: None,
      read_only,
      ..
    } => {
      ctmux_tui::ensure_terminal()?;
      let settings = ctmux_tui::Settings::load()?;
      (
        ctmux_cli::resolve_session(&connector, target.or(session)).await?,
        read_only,
        settings,
      )
    }
    command => {
      ctmux_cli::run(command, &connector).await?;
      return Ok(());
    }
  };
  ctmux_tui::run_with_startup_and_settings(
    ctmux_tui::Options {
      archive: None,
      socket,
      session: None,
      read_only,
      prefix: arguments.prefix,
    },
    ctmux_tui::StartupMode::Standard(Some(session)),
    settings,
  )
  .await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn workspace_preserves_endpoint_and_prefix_and_excludes_other_launch_modes() {
    for option in ["workspace", "--workspace"] {
      let args =
        Arguments::try_parse_from(["ctmux", option, "-S", "custom", "--prefix", "Alt+a"]).unwrap();
      assert!(matches!(args.command, Some(Command::Workspace)));
      assert_eq!(args.socket, Some(PathBuf::from("custom")));
      assert_eq!(args.prefix, "Alt+a");
      assert!(Arguments::try_parse_from(["ctmux", option, "--resume"]).is_err());
      assert!(Arguments::try_parse_from(["ctmux", option, "new"]).is_err());
    }
  }

  #[test]
  fn tmux_new_forms_and_legacy_name_flags_parse() {
    for command in ["new", "new-session"] {
      let args =
        Arguments::try_parse_from(["ctmux", command, "-Ads", "work", "-c", "/tmp"]).unwrap();
      assert!(matches!(args.command, Some(Command::New {
        name: Some(name), detached: true, attach_if_exists: true, cwd: Some(cwd), ..
      }) if name == "work" && cwd == "/tmp"));
    }
    assert!(Arguments::try_parse_from(["ctmux", "new", "-A"]).is_err());
    assert!(Arguments::try_parse_from(["ctmux", "new", "-n", "legacy"]).is_ok());
    assert!(Arguments::try_parse_from(["ctmux", "new", "--prefix", "bad"]).is_err());
    assert!(
      Arguments::try_parse_from(["ctmux"])
        .unwrap()
        .command
        .is_none()
    );
  }

  #[test]
  fn attach_list_and_kill_aliases_accept_tmux_targets() {
    for command in ["attach", "attach-session", "a"] {
      let args = Arguments::try_parse_from(["ctmux", command, "-rt", "work"]).unwrap();
      assert!(
        matches!(args.command, Some(Command::Attach { target: Some(target), read_only: true, .. }) if target == "work")
      );
    }
    for command in ["ls", "list", "list-sessions"] {
      assert!(matches!(
        Arguments::try_parse_from(["ctmux", command])
          .unwrap()
          .command,
        Some(Command::List {
          unused: false,
          json: false
        })
      ));
    }
    assert!(Arguments::try_parse_from(["ctmux", "attach", "work", "-t", "other"]).is_err());
    assert!(Arguments::try_parse_from(["ctmux", "kill-session"]).is_err());
    assert!(
      matches!(Arguments::try_parse_from(["ctmux", "kill-session", "-t", "work"]).unwrap().command,
      Some(Command::Kill { target: Some(target), .. }) if target == "work")
    );
    assert!(
      matches!(Arguments::try_parse_from(["ctmux", "attach", "work", "--raw"]).unwrap().command,
      Some(Command::Attach { session: Some(session), raw: true, .. }) if session == "work")
    );
  }

  #[test]
  fn rename_requires_an_explicit_target_and_a_new_name() {
    for command in ["rename", "rename-session"] {
      let arguments =
        Arguments::try_parse_from(["ctmux", command, "-t", "work", "review"]).unwrap();
      assert!(
        matches!(arguments.command, Some(Command::Rename { target, name }) if target == "work" && name == "review")
      );
      assert!(Arguments::try_parse_from(["ctmux", command, "review"]).is_err());
      assert!(Arguments::try_parse_from(["ctmux", command, "-t", "work"]).is_err());
    }
  }

  #[test]
  fn resume_preserves_global_options_and_rejects_additional_commands() {
    for arguments in [
      &[
        "ctmux",
        "-S",
        "/tmp/work.sock",
        "--prefix",
        "Alt+a",
        "--resume",
      ][..],
      &[
        "ctmux",
        "--resume",
        "--prefix",
        "Alt+a",
        "-S",
        "/tmp/work.sock",
      ][..],
    ] {
      let parsed = Arguments::try_parse_from(arguments).unwrap();
      assert_eq!(parsed.socket, Some(PathBuf::from("/tmp/work.sock")));
      assert_eq!(parsed.prefix, "Alt+a");
      assert!(matches!(parsed.command, Some(Command::Resume)));
    }
    for arguments in [
      &["ctmux", "--resume", "list"][..],
      &["ctmux", "--resume", "new", "-d"][..],
      &["ctmux", "new", "--resume"][..],
      &["ctmux", "--resume", "--resume"][..],
    ] {
      assert!(Arguments::try_parse_from(arguments).is_err());
    }
  }
}
