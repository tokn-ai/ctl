use super::arguments::{HotreloadArguments, HotreloadComponent};
use ctl_core::installations::Installations;
use ctmux_ipc::lifecycle::{Client, HotreloadFailure};
use std::{
  io::{self, BufRead, IsTerminal as _, Write},
  path::Path,
};

pub(super) async fn run(home: &Path, arguments: HotreloadArguments) -> io::Result<()> {
  let HotreloadArguments {
    component: HotreloadComponent::Ctmuxd,
    socket,
    #[cfg(windows)]
    local_wsl,
    json,
  } = arguments;
  let installations = Installations::new(home);
  let (bundle, _lease) = tokio::task::spawn_blocking(move || installations.active_and_lease())
    .await
    .map_err(io::Error::other)??
    .ok_or_else(|| io::Error::other("select an installed runtime before hotreloading ctmuxd"))?;
  let executable = bundle
    .executable("ctmuxd")
    .ok_or_else(|| io::Error::other("the selected runtime omits ctmuxd"))?;
  let component = bundle
    .manifest
    .components
    .get("ctmuxd")
    .ok_or_else(|| io::Error::other("the selected runtime omits ctmuxd metadata"))?;
  let filename = executable
    .file_name()
    .and_then(std::ffi::OsStr::to_str)
    .ok_or_else(|| io::Error::other("invalid ctmuxd executable name"))?;
  let file = bundle
    .manifest
    .files
    .get(filename)
    .filter(|file| file.executable)
    .ok_or_else(|| io::Error::other("the selected runtime omits the ctmuxd executable"))?;
  #[cfg(windows)]
  let socket = if local_wsl {
    Some(ctmux_ipc::wsl_socket_path())
  } else {
    socket
  };
  let client = Client::new(socket.unwrap_or_else(ctmux_ipc::socket_path));
  let prepared = client
    .prepare_hotreload(executable, component, &file.sha256)
    .await
    .map_err(io::Error::other)?;
  let receipt = if !json && io::stdin().is_terminal() && io::stderr().is_terminal() {
    match prepared.activate_with_recovery().await {
      Ok(receipt) => receipt,
      Err(failure) => return recover(failure).await,
    }
  } else {
    prepared.activate().await.map_err(io::Error::other)?
  };
  if json {
    println!(
      "{}",
      serde_json::to_string(&receipt).map_err(io::Error::other)?
    );
  } else {
    println!(
      "Reloaded ctmuxd {} on PID {} (generation {}, reload {})",
      receipt.after.build.version, receipt.pid, receipt.generation, receipt.reload_id,
    );
  }
  Ok(())
}

async fn recover(failure: HotreloadFailure) -> io::Result<()> {
  let Some(prepared) = failure.recovery else {
    return Err(io::Error::other(failure.error));
  };
  let confirmed = confirm_restart(
    &mut io::stdin().lock(),
    &mut io::stderr().lock(),
    &failure.error,
  )?;
  if !confirmed {
    return Err(io::Error::other("ctmuxd recovery restart cancelled"));
  }
  let outcome = prepared.restart().await.map_err(io::Error::other)?;
  println!(
    "Restarted ctmuxd {} for workspace recovery ({} panes stopped)",
    outcome.after.build.version, outcome.terminated_sessions,
  );
  Ok(())
}

fn confirm_restart(
  input: &mut impl BufRead,
  output: &mut impl Write,
  failure: &impl std::fmt::Display,
) -> io::Result<bool> {
  writeln!(output, "ctlup: {failure}")?;
  writeln!(
    output,
    "A recovery restart stops the existing shells and their jobs. Saved panes reopen with fresh shells."
  )?;
  write!(output, "Type restart to confirm: ")?;
  output.flush()?;
  let mut confirmation = String::new();
  input.read_line(&mut confirmation)?;
  Ok(matches!(confirmation.as_str(), "restart\n" | "restart\r\n"))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn restart_requires_the_exact_confirmation_line() {
    for (input, expected) in [
      ("restart\n", true),
      ("restart\r\n", true),
      ("", false),
      ("\n", false),
      ("yes\n", false),
      ("restart", false),
      (" restart\n", false),
    ] {
      let mut output = Vec::new();
      assert_eq!(
        confirm_restart(&mut input.as_bytes(), &mut output, &"failure").unwrap(),
        expected
      );
      assert!(
        String::from_utf8(output)
          .unwrap()
          .contains("stops the existing shells and their jobs")
      );
    }
  }
}
