//! Only an explicitly configured worker or the companion shipped with this
//! daemon may receive credentials. Never search PATH or the current directory.

use std::io;
use std::path::PathBuf;

use ctl_core::process::background_command;
use ctl_ipc::VpnProvider;
use tokio::process::Command;

#[cfg(any(ctld_embedded_vpnd, all(windows, ctld_embedded_wsl), test))]
mod cache;

pub(super) async fn command(provider: VpnProvider) -> io::Result<Command> {
  tokio::task::spawn_blocking(move || resolve(provider))
    .await
    .map_err(|_| io::Error::other("Cannot locate vpnd"))?
}

fn resolve(provider: VpnProvider) -> io::Result<Command> {
  #[cfg(windows)]
  if provider == VpnProvider::Openconnect {
    return wsl();
  }
  #[cfg(not(windows))]
  let _ = provider;
  let path = match std::env::var_os("CTL_VPND_BIN") {
    Some(path) => PathBuf::from(path),
    #[cfg(ctld_embedded_vpnd)]
    None => cache::worker(
      &ctl_core::paths::directory()?,
      &format!("vpnd{}", std::env::consts::EXE_SUFFIX),
      include_bytes!(env!("CTL_BUNDLE_VPND")),
    )?,
    #[cfg(not(ctld_embedded_vpnd))]
    None => {
      std::env::current_exe()?.with_file_name(format!("vpnd{}", std::env::consts::EXE_SUFFIX))
    }
  };
  if !path.is_absolute() || !path.is_file() {
    return Err(io::Error::other(
      "vpnd is missing. Install it alongside ctld or set CTL_VPND_BIN to its absolute path on the VPN host.",
    ));
  }
  Ok(background_command(path))
}

#[cfg(windows)]
fn wsl() -> io::Result<Command> {
  let launcher =
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
      .join("System32")
      .join("wsl.exe");
  let mut command = background_command(launcher);
  command.env_remove("PATH");
  if let Ok(program) = std::env::var("CTL_VPND_WSL_BIN") {
    if !program.starts_with('/') {
      return Err(io::Error::other(
        "CTL_VPND_WSL_BIN must be an absolute Linux path",
      ));
    }
    command.args(["--cd", "~", "--exec", &program]);
  } else {
    #[cfg(ctld_embedded_wsl)]
    let path = cache::worker(
      &ctl_core::paths::directory()?,
      "vpnd-wsl",
      include_bytes!(env!("CTL_BUNDLE_VPND_WSL")),
    )?;
    #[cfg(not(ctld_embedded_wsl))]
    let path = std::env::current_exe()?.with_file_name("vpnd-wsl");
    if !path.is_file() {
      return Err(io::Error::other(
        "OpenConnect needs Linux vpnd. Install vpnd-wsl alongside ctld.exe or set CTL_VPND_WSL_BIN to its absolute path in WSL.",
      ));
    }
    command
      .arg("--cd")
      .arg(path.parent().expect("companion directory"))
      // Windows-created files on a WSL share (or a metadata-enabled
      // DrvFs mount) can lack the execute bit. Only adjust our fixed,
      // verified worker. The path and launch arguments stay out of shell text.
      .args([
        "--exec",
        "/bin/sh",
        "-c",
        r#"[ -x ./vpnd-wsl ] || /bin/chmod u+x ./vpnd-wsl || exit 126
exec ./vpnd-wsl "$@""#,
        "vpnd-wsl",
      ]);
  }
  Ok(command)
}
