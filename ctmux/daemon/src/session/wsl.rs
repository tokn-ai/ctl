//! A Windows PTY owns wsl.exe, whose Windows cwd says nothing about the
//! process inside the distribution. Sample that process on the Linux side.
//! The private snapshot stays outside `ConPTY`, scrollback and the shell environment.

use ctmux_proto::CommandSpec;
#[cfg(windows)]
use std::{fs::File, os::windows::fs::OpenOptionsExt as _, sync::Arc};

const WATCH: &str = include_str!("wsl_cwd.sh");
// Start the observer from a subshell so the user's program never has to
// reap it. POSIX $$ still names the launcher, whose PID exec preserves.
const LAUNCH: &str = r#"
( /bin/sh -c "$1" ctmux-cwd "$$" "$2" </dev/null >/dev/null 2>&1 & )
shift 2
if [ "$#" -eq 0 ]; then set -- "${SHELL:-/bin/sh}" -l; fi
exec "$@"
"#;

#[cfg(windows)]
#[derive(Clone)]
pub(crate) struct Inspector(Arc<File>);

#[cfg(windows)]
impl Inspector {
  pub(super) fn checkpoint(&self) -> usize {
    use std::os::windows::io::AsRawHandle as _;
    self.0.as_raw_handle() as usize
  }

  pub(super) fn restore(file: File) -> Self {
    Self(Arc::new(file))
  }

  pub(super) fn attach(command: &mut CommandSpec) -> Option<Self> {
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
    // Keep a single handle to the file we created. Windows also removes it
    // if the daemon dies before the monitor drops its last reference.
    let path = std::env::temp_dir().join(format!("ctmux-cwd-{}", uuid::Uuid::new_v4()));
    let file = File::options()
      .create_new(true)
      .read(true)
      .write(true)
      .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_TEMPORARY)
      .open(&path)
      .ok()?;
    wrap(command, path.to_str()?);
    Some(Self(Arc::new(file)))
  }

  pub(crate) fn inspect(&self) -> std::io::Result<Folder> {
    use std::os::windows::fs::FileExt as _;
    let mut bytes = [0; MAX_REPORT_BYTES + 1];
    let len = self.0.seek_read(&mut bytes, 0)?;
    parse(&bytes[..len]).ok_or_else(|| std::io::ErrorKind::InvalidData.into())
  }
}

// Only recognize the exact argv produced by WindowsShell::Wsl on Local.
// An arbitrary wsl.exe invocation may select another user or distribution.
pub(super) fn profile_directory(command: &CommandSpec) -> Option<&str> {
  match &command.arguments[..] {
    [cd, cwd] if cd == "--cd" && command.program.eq_ignore_ascii_case("wsl.exe") => Some(cwd),
    _ => None,
  }
}

fn wrap(command: &mut CommandSpec, report: &str) {
  // Both ctl launch paths use --cd DIR [--exec PROGRAM ARG ...].
  if command.arguments.len() == 2 {
    command.arguments.push("--exec".into());
  }
  let watch = WATCH.replace("\r\n", "\n");
  command.arguments.splice(
    3..3,
    ["/bin/sh", "-c", LAUNCH, "ctmux", &watch, report]
      .into_iter()
      .map(str::to_owned),
  );
}

const MAX_REPORT_BYTES: usize = 2 * (4096 + 1);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Folder {
  cwd: Option<String>,
  display: Option<String>,
}

// A read can race the writer's truncate. Keep the previous sample until both
// NUL terminators arrive. A complete unavailable sample clears a stale path.
fn parse(bytes: &[u8]) -> Option<Folder> {
  if bytes.len() > MAX_REPORT_BYTES {
    return None;
  }
  let mut fields = bytes.strip_suffix(&[0])?.split(|byte| *byte == 0);
  let home = fields.next()?;
  let path = fields.next()?;
  if fields.next().is_some() {
    return None;
  }
  let cwd = linux_path(path).filter(|path| !path.ends_with(" (deleted)"));
  let display = cwd.map(|cwd| {
    // Windows Path treats backslashes as separators, Linux does not.
    if let Some(home) = linux_path(home)
      && let Some(rest) = cwd.strip_prefix(home.trim_end_matches('/'))
      && (rest.is_empty() || rest.starts_with('/'))
    {
      if cwd == "/" {
        return "~".into();
      }
      return format!("~{rest}");
    }
    cwd.to_owned()
  });
  Some(Folder {
    cwd: cwd.map(str::to_owned),
    display,
  })
}

fn linux_path(bytes: &[u8]) -> Option<&str> {
  let path = std::str::from_utf8(bytes).ok()?;
  (path.starts_with('/')
    && !path.starts_with("//")
    && path.len() <= 4096
    && !path.chars().any(char::is_control))
  .then_some(path)
}

#[cfg(windows)]
impl super::Terminal {
  pub(crate) fn apply_wsl_cwd(&self, folder: Folder) {
    self.publish_observation(|terminal| {
      super::apply_native_observation(terminal, folder.cwd, None, folder.display)
    });
  }
}

#[cfg(test)]
mod tests;
