//! Fixed Linux agent operations for the default WSL distribution.

use tokio::process::Command;

pub const AGENT_REQUIRED: &str = "This operation needs ctl-agent and its Linux components in the default WSL distribution. Install them inside WSL and try again.";

/// The command is constant. Service arguments are passed positionally, and
/// paths, credentials and task definitions only travel on the negotiated stream.
#[must_use]
pub fn agent_command(arguments: &[&str]) -> Command {
  let mut command = Command::new("wsl.exe");
  command
    .args([
      "--cd",
      "~",
      "--exec",
      "/bin/sh",
      "-c",
      concat!(
        r#"PATH="$HOME/.tokn/ctl/bin:$HOME/.tokn/ctl/current:$PATH"; export PATH; "#,
        r#"command -v ctl-agent >/dev/null 2>&1 || { printf 'ctl-ssh-nf\n'; exit 127; }; "#,
        r#"exec ctl-agent "$@""#,
      ),
      "ctl-agent",
    ])
    .args(arguments);
  #[cfg(windows)]
  command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
  command
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn services_use_linux_argv_without_an_ssh_target() {
    let command = agent_command(&["connect", "--service", "task", "--identity"]);
    let command = command.as_std();
    assert_eq!(command.get_program(), "wsl.exe");
    let args = command
      .get_args()
      .map(|arg| arg.to_str().unwrap())
      .collect::<Vec<_>>();
    assert_eq!(args[..5], ["--cd", "~", "--exec", "/bin/sh", "-c"]);
    assert!(args[5].ends_with(r#"exec ctl-agent "$@""#));
    assert_eq!(
      args[6..],
      ["ctl-agent", "connect", "--service", "task", "--identity"]
    );
  }
}
