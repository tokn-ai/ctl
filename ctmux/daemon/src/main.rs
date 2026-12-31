use clap::Parser;
use ctmuxd::{DaemonConfig, run_with_workspace};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
  version = ctl_core::version_with_build_date!(),
  about = "Persistent local terminal session daemon"
)]
#[cfg_attr(
  any(target_os = "linux", target_os = "macos", windows),
  expect(
    clippy::struct_excessive_bools,
    reason = "clap parses independent command-line flags"
  )
)]
struct Arguments {
  /// Print component version/build/protocol metadata without starting the daemon.
  #[arg(long)]
  component_info: bool,
  /// Print the running daemon's cumulative wire-frame statistics as JSON.
  #[arg(long, conflicts_with_all = ["component_info", "detach_from_terminal"])]
  frame_statistics: bool,
  /// Override the local endpoint (Unix socket or Windows named pipe).
  #[arg(long)]
  socket: Option<PathBuf>,

  /// Maximum number of raw output bytes retained per session.
  #[arg(long, default_value_t = 4 * 1024 * 1024)]
  journal_bytes: usize,

  /// Maximum output bytes between terminal-state checkpoints.
  #[arg(long, default_value_t = 256 * 1024)]
  checkpoint_bytes: usize,

  /// Exit after this many idle seconds if no session was created.
  #[arg(long, default_value_t = 10)]
  startup_idle_seconds: u64,

  /// Release an attached client's leases after this many silent seconds.
  #[arg(long, default_value_t = 30)]
  attachment_liveness_seconds: u64,

  /// Detach from the invoking terminal. Used by ctmux auto-start.
  #[arg(long, hide = true)]
  detach_from_terminal: bool,

  #[cfg(windows)]
  #[arg(long, hide = true, conflicts_with_all = ["component_info", "frame_statistics", "internal_handoff"])]
  internal_pty_host: bool,

  #[cfg(windows)]
  #[arg(long, hide = true, conflicts_with_all = ["component_info", "frame_statistics"])]
  internal_handoff: bool,

  #[cfg(any(target_os = "linux", target_os = "macos"))]
  #[arg(long, hide = true, conflicts_with = "frame_statistics", value_parser = clap::value_parser!(i32).range(3..))]
  internal_handoff_fd: Option<i32>,

  #[cfg(any(target_os = "linux", target_os = "macos"))]
  #[arg(long, hide = true, conflicts_with_all = ["component_info", "frame_statistics", "detach_from_terminal", "internal_handoff_fd"])]
  internal_handoff_format: bool,
}

fn main() {
  let arguments = Arguments::parse();
  #[cfg(any(target_os = "linux", target_os = "macos"))]
  if arguments.internal_handoff_format {
    print!("{}", ctmuxd::COMPACT_HANDOFF_MARKER);
    return;
  }
  if arguments.component_info {
    let info = ctl_core::embedded_component_info!("ctmuxd", &ctmux_ipc::COMPONENT_CONTRACTS);
    println!(
      "{}",
      serde_json::to_string(&info.with_build_date(env!("CTL_BUILT_AT")))
        .expect("component metadata serializes")
    );
    return;
  }
  if arguments.frame_statistics {
    let socket_path = arguments.socket.unwrap_or_else(ctmux_ipc::socket_path);
    if let Err(error) = print_frame_statistics(&socket_path) {
      eprintln!("ctmuxd: {error}");
      std::process::exit(1);
    }
    return;
  }
  serve(arguments);
}

fn serve(arguments: Arguments) {
  let _installation = ctl_core::installations::lease_current_executable().unwrap_or_else(|error| {
    eprintln!("ctmuxd: could not retain its installation: {error}");
    std::process::exit(1);
  });
  #[cfg(windows)]
  if arguments.internal_pty_host {
    if ctmux_pty_host::serve().is_err() {
      std::process::exit(1);
    }
    return;
  }
  ctl_core::observability::initialize_daemon(
    ctl_core::observability::Component::Ctmuxd,
    arguments.detach_from_terminal,
  );
  let lifecycle = ctl_core::observability::Operation::diagnostic(
    "53150eae-6ffe-4ee8-b043-e5cec8ab5b83",
    ctl_core::observability::Event::DaemonLifecycle,
  );
  #[cfg(unix)]
  let should_detach = {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
      arguments.detach_from_terminal && arguments.internal_handoff_fd.is_none()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
      arguments.detach_from_terminal
    }
  };
  #[cfg(unix)]
  if should_detach && let Err(error) = detach_from_terminal() {
    lifecycle.finish(
      ctl_core::observability::Outcome::Failed,
      Some("daemon_detach_failed"),
      error.raw_os_error(),
    );
    std::process::exit(1);
  }

  let config = DaemonConfig {
    socket_path: arguments.socket.unwrap_or_else(ctmux_ipc::socket_path),
    journal_capacity_bytes: arguments.journal_bytes,
    checkpoint_interval_bytes: arguments.checkpoint_bytes,
    startup_idle_timeout: Duration::from_secs(arguments.startup_idle_seconds),
    attachment_liveness_timeout: Duration::from_secs(arguments.attachment_liveness_seconds),
  };

  let runtime = match tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .build()
  {
    Ok(runtime) => runtime,
    Err(error) => {
      lifecycle.finish(
        ctl_core::observability::Outcome::Failed,
        Some("daemon_runtime_failed"),
        error.raw_os_error(),
      );
      std::process::exit(1);
    }
  };

  let result = runtime.block_on(async {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(fd) = arguments.internal_handoff_fd {
      return ctmuxd::run_inherited(fd).await;
    }
    #[cfg(windows)]
    if arguments.internal_handoff {
      return ctmuxd::run_inherited().await;
    }
    run_with_workspace(config).await
  });
  lifecycle.finish(
    if result.is_ok() {
      ctl_core::observability::Outcome::Succeeded
    } else {
      ctl_core::observability::Outcome::Failed
    },
    result.as_ref().err().map(|error| error.diagnostic().0),
    result.as_ref().err().and_then(|error| error.diagnostic().1),
  );
  if let Err(error) = result {
    eprintln!("ctmuxd: {error}");
    std::process::exit(1);
  }
}

fn print_frame_statistics(socket_path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
  let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()?;
  let statistics = runtime.block_on(ctmux_ipc::request_frame_statistics(socket_path))?;
  println!("{}", serde_json::to_string(&statistics)?);
  Ok(())
}

#[cfg(unix)]
fn detach_from_terminal() -> std::io::Result<()> {
  rustix::process::setsid()?;
  std::env::set_current_dir("/")
}
