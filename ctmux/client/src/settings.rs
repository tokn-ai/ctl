//! The client configuration shared by terminal UI launchers and the desktop app.

use serde::de::DeserializeOwned;
use std::{
  fs::{self, File},
  io::{self, Read as _},
  path::{Path, PathBuf},
};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// Read the requested settings from `~/.tokn/ctl/ctmux/config.json` or
/// `CTMUX_CONFIG_FILE`. A missing default file uses defaults.
///
/// # Errors
/// Returns an error for an unreadable, oversized or invalid configuration.
pub fn load<T: DeserializeOwned + Default>() -> io::Result<T> {
  let file = match SettingsFile::explicit() {
    Some(file) => file,
    None => SettingsFile::in_directory(&ctl_core::paths::config_directory()?),
  };
  file.read()
}

#[derive(Clone, Debug)]
pub(crate) struct SettingsFile {
  path: PathBuf,
  optional: bool,
}

impl SettingsFile {
  pub(crate) fn for_profile(data_directory: &Path) -> Self {
    Self::explicit().unwrap_or_else(|| {
      let config = ctl_core::paths::config_override().unwrap_or_else(|| data_directory.to_owned());
      Self::in_directory(&config)
    })
  }

  pub(crate) fn in_directory(directory: &Path) -> Self {
    Self {
      path: directory.join("ctmux").join("config.json"),
      optional: true,
    }
  }

  fn explicit() -> Option<Self> {
    std::env::var_os("CTMUX_CONFIG_FILE").map(|path| Self {
      path: path.into(),
      optional: false,
    })
  }

  pub(crate) fn read<T: DeserializeOwned + Default>(&self) -> io::Result<T> {
    if self.path.as_os_str().is_empty() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "CTMUX_CONFIG_FILE must name a file",
      ));
    }
    self.read_inner().map_err(|error| {
      io::Error::new(
        error.kind(),
        format!(
          "could not load ctmux settings {}: {error}",
          self.path.display()
        ),
      )
    })
  }

  fn read_inner<T: DeserializeOwned + Default>(&self) -> io::Result<T> {
    let metadata = match fs::metadata(&self.path) {
      Ok(metadata) => metadata,
      Err(error) if self.optional && error.kind() == io::ErrorKind::NotFound => {
        return Ok(T::default());
      }
      Err(error) => return Err(error),
    };
    if !metadata.is_file() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "settings must be a regular file",
      ));
    }
    if metadata.len() > MAX_CONFIG_BYTES {
      return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(&self.path)?
      .take(MAX_CONFIG_BYTES + 1)
      .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
      return Err(too_large());
    }
    serde_json::from_slice(&bytes).map_err(Into::into)
  }
}

fn too_large() -> io::Error {
  io::Error::new(
    io::ErrorKind::InvalidData,
    "settings exceed the 64 KiB size limit",
  )
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde::Deserialize;

  #[derive(Debug, Default, Deserialize)]
  struct Settings {
    enabled: bool,
  }

  struct Fixture(PathBuf);

  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn defaults_and_validation_use_the_ctmux_configuration_path() -> io::Result<()> {
    let fixture = Fixture(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ctmux-settings-tests")
        .join(uuid::Uuid::new_v4().to_string()),
    );
    let directory = fixture.0.join("ctmux");
    fs::create_dir_all(&directory)?;
    fs::write(fixture.0.join("ctmux.json"), r#"{"enabled":true}"#)?;
    let file = SettingsFile::in_directory(&fixture.0);
    assert!(!file.read::<Settings>()?.enabled);

    let explicit = SettingsFile {
      path: directory.join("config.json"),
      optional: false,
    };
    assert_eq!(
      explicit.read::<Settings>().unwrap_err().kind(),
      io::ErrorKind::NotFound
    );

    fs::write(&explicit.path, r#"{"enabled":true,"future_setting":42}"#)?;
    assert!(file.read::<Settings>()?.enabled);
    assert!(explicit.read::<Settings>()?.enabled);
    for invalid in [
      b"invalid json".to_vec(),
      vec![b' '; usize::try_from(MAX_CONFIG_BYTES).unwrap() + 1],
    ] {
      fs::write(&explicit.path, &invalid)?;
      assert!(file.read::<Settings>().is_err());
      assert_eq!(fs::read(&explicit.path)?, invalid);
    }
    Ok(())
  }
}
