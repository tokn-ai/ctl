//! Windows terminal profiles shared by the CLI, desktop and local PTY owner.

use std::path::{Path, PathBuf};
use std::str::FromStr;

/// An interactive program, independent of the OpenSSH server's login shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowsShell {
  Cmd,
  PowerShell,
  Pwsh,
  Wsl,
  Mingw,
}

impl FromStr for WindowsShell {
  type Err = &'static str;

  fn from_str(value: &str) -> Result<Self, Self::Err> {
    match value.to_ascii_lowercase().as_str() {
      "cmd" => Ok(Self::Cmd),
      "powershell" => Ok(Self::PowerShell),
      "pwsh" => Ok(Self::Pwsh),
      "wsl" => Ok(Self::Wsl),
      "mingw" => Ok(Self::Mingw),
      _ => Err("Choose cmd, powershell, pwsh, wsl, or mingw."),
    }
  }
}

impl WindowsShell {
  /// Resolve a profile on the Windows machine that will launch it.
  /// An empty command leaves the daemon's default shell unchanged.
  ///
  /// # Errors
  /// Rejects incompatible hosts and missing optional shell installations.
  pub fn local_command(
    selection: Option<Self>,
    local_windows: bool,
    wsl_host: bool,
    cwd: &mut Option<String>,
  ) -> Result<Vec<String>, &'static str> {
    let Some(shell) = selection else {
      return Ok(Vec::new());
    };
    if wsl_host {
      return if shell == Self::Wsl {
        // The WSL endpoint wraps every new pane, including splits and recovery.
        Ok(Vec::new())
      } else {
        Err("local-wsl runs the default WSL distribution. Choose Local for a Windows shell.")
      };
    }
    if !local_windows {
      return Err("Windows shell profiles require a local Windows host.");
    }
    Ok(match shell {
      Self::Cmd => vec!["cmd.exe".into()],
      Self::PowerShell => vec!["powershell.exe".into(), "-NoLogo".into()],
      Self::Pwsh => pwsh_command(pwsh_directories(), Path::exists)?,
      Self::Wsl => wsl_command(cwd.take(), std::iter::empty()),
      Self::Mingw => mingw_command(mingw_directories(), Path::is_file)?,
    })
  }
}

fn pwsh_directories() -> Vec<PathBuf> {
  // ConPTY rebuilds PATH from the registry in the daemon. Resolve the client's
  // installation first, including Store aliases and session-only PATH entries.
  let path = std::env::var_os("PATH").unwrap_or_default();
  std::env::split_paths(&path)
    .chain(std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("PowerShell/7")))
    .chain(
      std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Microsoft/WindowsApps")),
    )
    .collect()
}

fn pwsh_command(
  directories: impl IntoIterator<Item = PathBuf>,
  exists: impl Fn(&Path) -> bool,
) -> Result<Vec<String>, &'static str> {
  let exe = directories
    .into_iter()
    .filter(|dir| dir.is_absolute())
    .map(|dir| dir.join("pwsh.exe"))
    .find(|program| exists(program))
    .ok_or("PowerShell (pwsh.exe) was not found. Install PowerShell or add it to PATH.")?
    .into_os_string()
    .into_string()
    .map_err(|_| "The PowerShell path must be Unicode.")?;
  Ok(vec![exe, "-NoLogo".into()])
}

/// WSL interprets Linux paths and translates absolute Windows paths. Keep the
/// destination directory and every argument out of any shell command string.
#[must_use]
pub fn wsl_command(cwd: Option<String>, command: impl IntoIterator<Item = String>) -> Vec<String> {
  let mut argv = vec![
    "wsl.exe".into(),
    "--cd".into(),
    cwd.unwrap_or_else(|| "~".into()),
  ];
  let mut command = command.into_iter().peekable();
  if command.peek().is_some() {
    argv.push("--exec".into());
    argv.extend(command);
  }
  argv
}

fn mingw_directories() -> impl Iterator<Item = PathBuf> {
  let variable = |name| std::env::var_os(name).map(PathBuf::from);
  let roots = [
    variable("MSYS2_ROOT"),
    std::env::var_os("SystemDrive").map(|mut drive| {
      drive.push(r"\msys64");
      PathBuf::from(drive)
    }),
    variable("ProgramFiles").map(|root| root.join("Git")),
    variable("LOCALAPPDATA").map(|root| root.join("Programs/Git")),
    variable("ProgramFiles(x86)").map(|root| root.join("Git")),
  ];
  let path = std::env::var_os("PATH").unwrap_or_default();
  let mut directories = roots
    .into_iter()
    .flatten()
    .filter(|root| root.is_absolute())
    .collect::<Vec<_>>();
  for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
    let root = if dir.ends_with("usr/bin") || dir.ends_with("mingw64/bin") {
      dir.parent().and_then(Path::parent)
    } else {
      dir
        .parent()
        .filter(|_| dir.ends_with("bin") || dir.ends_with("cmd"))
    };
    if let Some(root) = root {
      directories.push(root.to_owned());
    }
  }
  directories.into_iter().map(|root| root.join("usr/bin"))
}

fn mingw_command(
  directories: impl IntoIterator<Item = PathBuf>,
  exists: impl Fn(&Path) -> bool,
) -> Result<Vec<String>, &'static str> {
  // Never use a bare bash.exe, which can resolve to Windows' WSL launcher.
  // MSYS env sets up an interactive login without mintty opening another window.
  for dir in directories {
    let env = dir.join("env.exe");
    if exists(&env) && exists(&dir.join("bash.exe")) && exists(&dir.join("msys-2.0.dll")) {
      return Ok(vec![
        env
          .into_os_string()
          .into_string()
          .map_err(|_| "The MinGW path must be Unicode.")?,
        "MSYSTEM=MINGW64".into(),
        "CHERE_INVOKING=1".into(),
        "/usr/bin/bash".into(),
        "--login".into(),
        "-i".into(),
      ]);
    }
  }
  Err("MinGW Bash was not found. Install MSYS2 or Git for Windows, or set MSYS2_ROOT.")
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn explicit_windows_programs_leave_default_and_directory_intact() {
    let mut cwd = Some("work".to_owned());
    for (name, expected) in [
      ("cmd", &["cmd.exe"][..]),
      ("PowerShell", &["powershell.exe", "-NoLogo"]),
    ] {
      let shell = Some(name.parse().unwrap());
      assert_eq!(
        WindowsShell::local_command(shell, true, false, &mut cwd).unwrap(),
        expected
      );
      assert!(WindowsShell::local_command(shell, false, false, &mut cwd).is_err());
      assert!(WindowsShell::local_command(shell, true, true, &mut cwd).is_err());
    }
    assert_eq!(
      WindowsShell::local_command(None, true, false, &mut cwd).unwrap(),
      Vec::<String>::new()
    );
    assert_eq!(cwd.as_deref(), Some("work"));
    assert!("powershell -Command echo".parse::<WindowsShell>().is_err());
  }

  #[test]
  fn pwsh_uses_the_clients_absolute_path_including_store_aliases() {
    let store = std::env::temp_dir().join("Microsoft/WindowsApps");
    let dirs = [PathBuf::from("."), store.clone()];
    assert!(pwsh_command(dirs.clone(), |_| false).is_err());
    let argv = pwsh_command(dirs, |_| true).unwrap();
    assert_eq!(Path::new(&argv[0]), store.join("pwsh.exe"));
    assert_eq!(argv[1..], ["-NoLogo"]);
  }

  #[test]
  fn wsl_owns_its_cwd_and_preserves_exact_exec_arguments() {
    let mut cwd = Some("/home/user/my dir".to_owned());
    let wsl = Some(WindowsShell::Wsl);
    assert_eq!(
      WindowsShell::local_command(wsl, true, true, &mut cwd).unwrap(),
      Vec::<String>::new()
    );
    assert_eq!(
      WindowsShell::local_command(wsl, true, false, &mut cwd).unwrap(),
      ["wsl.exe", "--cd", "/home/user/my dir"]
    );
    assert_eq!(cwd, None);
    assert_eq!(
      wsl_command(None, ["printf".into(), "$x & y".into(), String::new()]),
      ["wsl.exe", "--cd", "~", "--exec", "printf", "$x & y", ""]
    );
  }

  #[test]
  fn mingw_uses_the_msys_runtime_and_does_not_fall_back_to_wsl() {
    let dirs = [
      PathBuf::from("System32"),
      PathBuf::from("Program Files/Git/usr/bin"),
    ];
    assert!(mingw_command(dirs.clone(), |path| path.ends_with("bash.exe")).is_err());
    let argv = mingw_command(dirs.clone(), |path| path.starts_with(&dirs[1])).unwrap();
    assert_eq!(Path::new(&argv[0]), dirs[1].join("env.exe"));
    assert_eq!(
      argv[1..],
      [
        "MSYSTEM=MINGW64",
        "CHERE_INVOKING=1",
        "/usr/bin/bash",
        "--login",
        "-i"
      ]
    );
  }
}
