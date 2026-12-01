#[cfg(target_os = "macos")]
use super::sign::SigningMode;
use super::{
  arguments::{InstallArguments, PackageSelection, SigningArguments},
  run_install,
};
use ctl_client::cli::Channel;
use ctl_core::{component_update::BundleChannel, installations::Installations, paths};
use std::io::{self, BufRead, IsTerminal as _, Write};
use std::path::{Path, PathBuf};

const DESKTOP_ONLY: bool = cfg!(all(windows, target_arch = "aarch64"));
const PRODUCT: &str = if DESKTOP_ONLY {
  "ctl desktop app"
} else {
  "ctl runtime"
};

fn interactive() -> bool {
  io::stdin().is_terminal() && io::stderr().is_terminal()
}

pub(super) fn first_interactive_run() -> io::Result<bool> {
  if !interactive() {
    return Ok(false);
  }
  let Some(home) = dirs::home_dir() else {
    return Ok(false);
  };
  let installations = Installations::new(&home);
  let defaults = installations.default_selection()?;
  Ok(
    defaults.runtime.is_none()
      && defaults.desktop.is_none()
      && installations.catalog_index()?.is_empty(),
  )
}

pub(super) async fn run(home: &Path) -> io::Result<()> {
  if !interactive() {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "ctlup init requires an interactive terminal. Use ctlup install for scripted setup.",
    ));
  }
  let alternate = paths::data_override();
  let preferred = paths::directory_for_account(home);
  let setup = {
    let mut input = io::stdin().lock();
    let mut output = io::stderr().lock();
    prompt(
      &mut input,
      &mut output,
      home,
      &preferred,
      BundleChannel::default(),
    )?
  };
  let Some(setup) = setup else {
    eprintln!("Setup cancelled.");
    return Ok(());
  };
  let changed_location = setup.location != preferred;
  if changed_location || alternate.is_some() {
    prepare_install_folder(&setup.location)?;
  }
  if changed_location {
    return install_at(&setup).await;
  }
  #[cfg(target_os = "macos")]
  let signing = SigningArguments::for_local_install(setup.signing);
  #[cfg(not(target_os = "macos"))]
  let signing = SigningArguments::default();
  let channel = match setup.channel {
    BundleChannel::Stable => Channel::Stable,
    BundleChannel::Nightly => Channel::Nightly,
  };
  run_install(
    home,
    &InstallArguments {
      package: if DESKTOP_ONLY {
        PackageSelection::App
      } else {
        PackageSelection::Runtime
      },
      channel: Some(channel),
      signing,
      ..InstallArguments::default()
    },
  )
  .await?;
  print_location(&setup.location, alternate.is_some());
  Ok(())
}

struct Setup {
  location: PathBuf,
  channel: BundleChannel,
  #[cfg(target_os = "macos")]
  signing: SigningMode,
}

fn prompt(
  input: &mut impl BufRead,
  output: &mut impl Write,
  home: &Path,
  preferred: &Path,
  default_channel: BundleChannel,
) -> io::Result<Option<Setup>> {
  writeln!(output, "Set up the {PRODUCT} on this computer.")?;
  let channel = loop {
    let Some(value) = answer(
      input,
      output,
      format_args!(
        "Release channel (stable or nightly) [{}] ",
        default_channel.name()
      ),
    )?
    else {
      return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
      "" => break default_channel,
      "stable" => break BundleChannel::Stable,
      "nightly" => break BundleChannel::Nightly,
      _ => writeln!(output, "Choose stable or nightly.")?,
    }
  };
  let location = loop {
    let Some(value) = answer(
      input,
      output,
      format_args!("Install folder [{}] ", preferred.display()),
    )?
    else {
      return Ok(None);
    };
    if value.is_empty() {
      break preferred.to_owned();
    }
    if let Some(path) = install_folder(home, &value) {
      break path;
    }
    writeln!(
      output,
      "Enter an absolute folder path or a path starting with ~/."
    )?;
  };
  #[cfg(target_os = "macos")]
  let signing = {
    writeln!(
      output,
      "For unsigned builds, provision uses an Xcode team. Ad hoc disables protected Keychain and Touch ID."
    )?;
    loop {
      let Some(value) = answer(
        input,
        output,
        format_args!("macOS signing (developer-id, provision or ad-hoc) [developer-id] "),
      )?
      else {
        return Ok(None);
      };
      match value.to_ascii_lowercase().as_str() {
        "" | "developer-id" => break SigningMode::DeveloperId,
        "provision" => break SigningMode::Provision,
        "ad-hoc" => break SigningMode::AdHoc,
        _ => writeln!(output, "Choose developer-id, provision or ad-hoc.")?,
      }
    }
  };
  writeln!(
    output,
    "Install the {} {PRODUCT} in {}.",
    channel.name(),
    location.display()
  )?;
  if location != home.join(".tokn/ctl") {
    writeln!(
      output,
      "Set CTL_DATA_DIR to this folder when using the installed commands."
    )?;
  }
  let confirmed = answer(input, output, format_args!("Continue? [y/N] "))?;
  Ok(
    confirmed
      .is_some_and(|value| value.eq_ignore_ascii_case("y") || value.eq_ignore_ascii_case("yes"))
      .then_some(Setup {
        location,
        channel,
        #[cfg(target_os = "macos")]
        signing,
      }),
  )
}

fn answer(
  input: &mut impl BufRead,
  output: &mut impl Write,
  prompt: std::fmt::Arguments<'_>,
) -> io::Result<Option<String>> {
  output.write_fmt(prompt)?;
  output.flush()?;
  let mut line = String::new();
  if input.read_line(&mut line)? == 0 {
    return Ok(None);
  }
  Ok(Some(line.trim().to_owned()))
}

fn install_folder(home: &Path, input: &str) -> Option<PathBuf> {
  if input.chars().any(char::is_control) {
    return None;
  }
  let path = if input == "~" {
    home.to_owned()
  } else if let Some(relative) = input.strip_prefix("~/") {
    let relative = Path::new(relative);
    if relative.has_root() {
      return None;
    }
    home.join(relative)
  } else {
    PathBuf::from(input)
  };
  (path.is_absolute()
    && !path
      .components()
      .any(|part| part == std::path::Component::ParentDir))
  .then_some(path)
}

fn prepare_install_folder(path: &Path) -> io::Result<()> {
  if !path.is_absolute() {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "the install folder must be absolute",
    ));
  }
  let mut missing = Vec::new();
  for directory in path.ancestors() {
    match std::fs::symlink_metadata(directory) {
      Ok(metadata) if ctl_core::private_fs::is_directory(&metadata) => break,
      Ok(_) => return Err(unsafe_install_folder()),
      Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(directory),
      Err(error) => return Err(error),
    }
  }
  for directory in missing.into_iter().rev() {
    match ctl_core::private_fs::create_directory(directory) {
      Ok(()) => (),
      Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
        if !ctl_core::private_fs::is_directory(&std::fs::symlink_metadata(directory)?) {
          return Err(unsafe_install_folder());
        }
      }
      Err(error) => return Err(error),
    }
  }
  Ok(())
}

fn unsafe_install_folder() -> io::Error {
  io::Error::new(
    io::ErrorKind::InvalidInput,
    "choose an install folder in a private directory for this account",
  )
}

async fn install_at(setup: &Setup) -> io::Result<()> {
  let path = &setup.location;
  let mut command = tokio::process::Command::new(std::env::current_exe()?);
  if DESKTOP_ONLY {
    command.args(["install", "app"]);
  } else {
    command.arg("install");
  }
  command
    .args(["--channel", setup.channel.name()])
    .env("CTL_DATA_DIR", path)
    .kill_on_drop(true);
  #[cfg(target_os = "macos")]
  match setup.signing {
    SigningMode::DeveloperId => (),
    SigningMode::Provision => {
      command.arg("--provision");
    }
    SigningMode::AdHoc => {
      command.arg("--ad-hoc");
    }
  }
  let status = command.status().await?;
  if !status.success() {
    return Err(io::Error::other(format!(
      "installation exited with {status}"
    )));
  }
  print_location(path, true);
  Ok(())
}

fn print_location(path: &Path, custom: bool) {
  if custom {
    println!(
      "Set CTL_DATA_DIR to {} when using this installation.",
      path.display()
    );
  }
  println!(
    "Add {} to PATH to use the installed commands.",
    path.join("bin").display()
  );
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn wizard_accepts_defaults_after_confirmation() {
    #[cfg(target_os = "macos")]
    let answers = "\n\n\ny\n";
    #[cfg(not(target_os = "macos"))]
    let answers = "\n\ny\n";
    let home = std::env::current_dir().unwrap();
    let preferred = home.join(".tokn/ctl");
    let setup = prompt(
      &mut answers.as_bytes(),
      &mut Vec::new(),
      &home,
      &preferred,
      BundleChannel::Stable,
    )
    .unwrap()
    .unwrap();
    assert_eq!(setup.channel, BundleChannel::Stable);
    assert_eq!(setup.location, preferred);
    #[cfg(target_os = "macos")]
    assert_eq!(setup.signing, SigningMode::DeveloperId);
  }

  #[test]
  fn wizard_reprompts_and_accepts_an_alternate_folder() {
    #[cfg(target_os = "macos")]
    let answers = "preview\nnightly\nrelative\n~/alternate profile\nprovision\nyes\n";
    #[cfg(not(target_os = "macos"))]
    let answers = "preview\nnightly\nrelative\n~/alternate profile\nyes\n";
    let home = std::env::current_dir().unwrap();
    let mut output = Vec::new();
    let setup = prompt(
      &mut answers.as_bytes(),
      &mut output,
      &home,
      &home.join(".tokn/ctl"),
      BundleChannel::Stable,
    )
    .unwrap()
    .unwrap();
    assert_eq!(setup.channel, BundleChannel::Nightly);
    assert_eq!(setup.location, home.join("alternate profile"));
    #[cfg(target_os = "macos")]
    assert_eq!(setup.signing, SigningMode::Provision);
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Choose stable or nightly."));
    assert!(output.contains("Enter an absolute folder path"));
  }

  #[test]
  fn wizard_cancels_on_eof_or_declining() {
    #[cfg(target_os = "macos")]
    let decline = "\n\n\nn\n";
    #[cfg(not(target_os = "macos"))]
    let decline = "\n\nn\n";
    let home = std::env::current_dir().unwrap();
    for answers in ["", decline] {
      assert!(
        prompt(
          &mut answers.as_bytes(),
          &mut Vec::new(),
          &home,
          &home.join(".tokn/ctl"),
          BundleChannel::Stable,
        )
        .unwrap()
        .is_none()
      );
    }
  }
}
