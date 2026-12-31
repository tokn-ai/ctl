//! Choose a container CLI for local VPNs and preserve its invocation for the
//! entire lifetime of each container, including heartbeat and cleanup.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ContainerEngine {
  Native(PathBuf),
  #[cfg(any(windows, test))]
  Wsl {
    launcher: PathBuf,
    program: &'static str,
  },
}

impl ContainerEngine {
  pub(super) fn is_wsl(&self) -> bool {
    match self {
      Self::Native(_) => false,
      #[cfg(any(windows, test))]
      Self::Wsl { .. } => true,
    }
  }

  pub(super) fn command(&self) -> Command {
    let mut command = match self {
      Self::Native(path) => ctl_core::process::background_command(path),
      #[cfg(any(windows, test))]
      Self::Wsl { launcher, program } => {
        // Keep labels and configuration out of shell syntax. The caller can
        // still pipe the TUN configuration directly into the container.
        let mut command = ctl_core::process::background_command(launcher);
        // WSL supplies a Linux PATH. Appending the Windows PATH makes the
        // engine search mounted Windows directories on every status probe,
        // which can exhaust the shared inventory deadline.
        command.env_remove("PATH");
        command.args(["--cd", "~", "--exec", program]);
        command
      }
    };
    command
      .stdin(Stdio::null())
      .stderr(Stdio::null())
      .kill_on_drop(true);
    command
  }
}

#[cfg(unix)]
pub(super) fn find_engine() -> std::future::Ready<io::Result<ContainerEngine>> {
  use std::os::unix::fs::PermissionsExt as _;
  let paths = engine_candidates(
    std::env::var_os("PATH").as_deref(),
    dirs::home_dir().as_deref(),
  );
  std::future::ready(
    paths
      .into_iter()
      .find(|path| {
        path
          .metadata()
          .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
      })
      .map(ContainerEngine::Native)
      .ok_or_else(|| {
        io::Error::new(
          io::ErrorKind::NotFound,
          "Docker or Podman was not found. Install and start a container engine on the VPN host.",
        )
      }),
  )
}

#[cfg(windows)]
pub(super) async fn find_engine() -> io::Result<ContainerEngine> {
  // Containers and identity volumes belong to one engine. Avoid switching
  // stores on a transient failure, or starting WSL for every status poll.
  static ENGINE: tokio::sync::OnceCell<ContainerEngine> = tokio::sync::OnceCell::const_new();
  ENGINE
    .get_or_try_init(|| async {
      let path = std::env::var_os("PATH").unwrap_or_default();
      let native = engine_candidates(Some(&path), None);
      let wsl = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("wsl.exe"))
        .find(|exe| exe.is_file());
      select_windows_engine(native, wsl).await
    })
    .await
    .cloned()
}

#[cfg(any(windows, test))]
async fn select_windows_engine(
  paths: Vec<PathBuf>,
  wsl: Option<PathBuf>,
) -> io::Result<ContainerEngine> {
  use std::time::Duration;
  use tokio::time::timeout;

  // A CLI may be installed even though its daemon or Podman machine is down.
  // Probe without credentials, before any stateful operation is attempted.
  let mut seen = HashSet::new();
  let native = paths
    .into_iter()
    .filter(|path| path.is_file() && seen.insert(path.file_name().map(OsStr::to_owned)))
    .map(ContainerEngine::Native);
  let linux = wsl.into_iter().flat_map(|launcher| {
    ["docker", "podman"].map(|program| ContainerEngine::Wsl {
      launcher: launcher.clone(),
      program,
    })
  });
  for engine in native.chain(linux) {
    let probe = match engine {
      ContainerEngine::Native(_) => Duration::from_millis(750),
      ContainerEngine::Wsl { .. } => Duration::from_millis(1500),
    };
    let status = timeout(
      probe,
      engine
        .command()
        .args(["ps", "--quiet"])
        .stdout(Stdio::null())
        .status(),
    )
    .await;
    if matches!(status, Ok(Ok(exit)) if exit.success()) {
      return Ok(engine);
    }
  }
  Err(io::Error::new(
    io::ErrorKind::NotFound,
    "No running Docker or Podman engine was found. Start Docker or Podman on Windows or in the default WSL distribution.",
  ))
}

fn engine_candidates(search_path: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
  let directories: Vec<PathBuf> = search_path
    .into_iter()
    .flat_map(std::env::split_paths)
    .filter(|path| path.is_absolute())
    .collect();
  #[cfg(unix)]
  let mut directories = directories;
  #[cfg(unix)]
  if let Some(home) = home.filter(|path| path.is_absolute()) {
    directories.push(home.join(".local/bin"));
  }
  #[cfg(unix)]
  directories
    .extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
  #[cfg(windows)]
  let _ = home;
  #[cfg(windows)]
  let names = ["docker.exe", "podman.exe"];
  #[cfg(unix)]
  let names = ["docker", "podman"];
  let mut candidates: Vec<_> = names
    .into_iter()
    .flat_map(|name| {
      directories
        .iter()
        .map(move |directory| directory.join(name))
    })
    .collect();
  #[cfg(target_os = "macos")]
  candidates.extend([
    PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker"),
    PathBuf::from("/opt/podman/bin/podman"),
  ]);
  let mut seen = HashSet::new();
  candidates.retain(|path| seen.insert(path.clone()));
  candidates
}

#[cfg(test)]
mod tests;
