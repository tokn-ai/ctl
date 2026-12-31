//! Resolve launch policy in the current daemon. The long-lived host only
//! receives a native command line, directory and environment.
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::{
  ffi::{OsStr, OsString},
  io,
  os::windows::ffi::OsStrExt as _,
  path::Path,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
  pub exe: Vec<u16>,
  pub arguments: Vec<u16>,
  pub directory: Option<Vec<u16>>,
  pub environment: Vec<u16>,
}

impl Launch {
  pub fn from_command(command: &CommandBuilder) -> io::Result<Self> {
    let exe = command.get_argv().first().map_or_else(
      || OsString::from(command.get_shell()),
      |exe| resolve(command, exe),
    );
    let mut arguments = vec![];
    quote(&exe, &mut arguments);
    for arg in command.get_argv().iter().skip(1) {
      arguments.push(u16::from(b' '));
      quote(arg, &mut arguments);
    }
    let directory = command
      .get_cwd()
      .map(OsString::as_os_str)
      .filter(|cwd| Path::new(cwd).is_dir())
      .or_else(|| {
        command
          .get_env("USERPROFILE")
          .filter(|home| Path::new(home).is_dir())
      })
      .map(std::path::absolute)
      .transpose()?
      .map(|path| path.as_os_str().encode_wide().collect());
    let mut environment = Vec::new();
    for (key, value) in command.iter_full_env_as_str() {
      if key.contains('\0') || value.contains('\0') {
        return Err(io::Error::other("invalid environment variable"));
      }
      environment.extend(key.encode_utf16());
      environment.push(u16::from(b'='));
      environment.extend(value.encode_utf16());
      environment.push(0);
    }
    Ok(Self {
      exe: exe.encode_wide().collect(),
      arguments,
      directory,
      environment,
    })
  }
}

fn resolve(command: &CommandBuilder, program: &OsStr) -> OsString {
  // Follow the same PATH, PATHEXT and ComSpec policy as CommandBuilder.
  if Path::new(program).is_absolute() {
    return program.to_owned();
  }
  if let Some(path) = command.get_env("PATH") {
    let extensions = command.get_env("PATHEXT").unwrap_or(OsStr::new(".EXE"));
    for directory in std::env::split_paths(path) {
      let candidate = directory.join(program);
      if candidate.is_file() {
        return candidate.into_os_string();
      }
      for ext in std::env::split_paths(extensions) {
        if let Some(ext) = ext.to_str().and_then(|s| s.strip_prefix('.')) {
          let candidate = candidate.with_extension(ext);
          if candidate.is_file() {
            return candidate.into_os_string();
          }
        }
      }
    }
  }
  program.to_owned()
}

// Windows CRT argument quoting. A run of backslashes is doubled before a
// quote (including the closing quote) and is literal everywhere else.
fn quote(arg: &OsStr, out: &mut Vec<u16>) {
  const QUOTE: u16 = b'"' as u16;
  const SLASH: u16 = b'\\' as u16;
  if !arg.is_empty()
    && !arg
      .encode_wide()
      .any(|unit| matches!(unit, 9..=13 | 32 | QUOTE))
  {
    out.extend(arg.encode_wide());
    return;
  }
  out.push(QUOTE);
  let mut slashes = 0;
  for unit in arg.encode_wide() {
    if unit == SLASH {
      slashes += 1;
      continue;
    }
    let count = if unit == QUOTE {
      2 * slashes + 1
    } else {
      slashes
    };
    out.extend(std::iter::repeat_n(SLASH, count));
    slashes = 0;
    out.push(unit);
  }
  out.extend(std::iter::repeat_n(SLASH, 2 * slashes));
  out.push(QUOTE);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn quotes_empty_arguments_and_preserves_trailing_slashes_and_quotes() {
    for (arg, expected) in [
      ("", "\"\""),
      ("hello", "hello"),
      ("C:\\a b\\", "\"C:\\a b\\\\\""),
      ("say \"hi\"", "\"say \\\"hi\\\"\""),
      ("汉字", "汉字"),
    ] {
      let mut out = vec![];
      quote(OsStr::new(arg), &mut out);
      assert_eq!(String::from_utf16(&out).unwrap(), expected);
    }
  }
}
