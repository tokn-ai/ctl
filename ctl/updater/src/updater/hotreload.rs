use super::arguments::{HotreloadArguments, HotreloadComponent};
use ctl_core::installations::Installations;
use ctmux_ipc::lifecycle::Client;
use std::{io, path::Path};

pub(super) async fn run(home: &Path, arguments: HotreloadArguments) -> io::Result<()> {
  let HotreloadArguments {
    component: HotreloadComponent::Ctmuxd,
    socket,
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
  let file = bundle
    .manifest
    .files
    .get("ctmuxd")
    .filter(|file| file.executable)
    .ok_or_else(|| io::Error::other("the selected runtime omits the ctmuxd executable"))?;
  let client = Client::new(socket.unwrap_or_else(ctmux_ipc::socket_path));
  let receipt = client
    .prepare_hotreload(executable, component, &file.sha256)
    .await
    .map_err(io::Error::other)?
    .activate()
    .await
    .map_err(io::Error::other)?;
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
