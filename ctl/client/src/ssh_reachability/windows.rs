//! Win32 OpenSSH has its own Include and system path semantics. This is
//! deliberately separate from passive status checks.

use super::{SshReachability, config, unsupported};

#[cfg(windows)]
pub(super) async fn resolve(
  target: &ctl_ipc::SshTarget,
) -> Result<config::Endpoint, SshReachability> {
  use std::process::Stdio;

  use ctl_core::process;
  use tokio::io::AsyncReadExt as _;

  const LIMIT: u64 = 256 * 1024;
  let failed = || super::check_failed("OpenSSH could not resolve this SSH route.");
  let destination = target
    .ssh_config_alias
    .as_deref()
    .or(target.hostname.as_deref())
    .unwrap_or(&target.destination);
  let arguments = crate::cli::connection::inspected_target_arguments(target)
    .await
    .map_err(|_| failed())?;
  let mut command = process::background_command("ssh");
  command
    .args(["-G", "-o", "BatchMode=yes", "-o", "PermitLocalCommand=no"])
    .args(arguments)
    .arg("--")
    .arg(destination)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
  let mut job = process::spawn_background_job(command).map_err(|_| failed())?;
  let mut output = Vec::new();
  job
    .stdout()
    .take()
    .ok_or_else(failed)?
    .take(LIMIT + 1)
    .read_to_end(&mut output)
    .await
    .map_err(|_| failed())?;
  if output.len() as u64 > LIMIT
    || !job
      .inner_mut()
      .wait()
      .await
      .map_err(|_| failed())?
      .success()
  {
    return Err(failed());
  }
  endpoint(
    std::str::from_utf8(&output).map_err(|_| failed())?,
    !target.gateways.is_empty(),
  )
}

fn endpoint(text: &str, explicit_proxy: bool) -> Result<config::Endpoint, SshReachability> {
  let invalid = || unsupported("The effective SSH route cannot be checked safely.");
  let mut host = None;
  let mut port = None;
  for line in text.lines() {
    let (key, value) = line.split_once(' ').ok_or_else(invalid)?;
    match key {
      "hostname" if host.is_none() => host = Some(config::validate_host(value)?),
      "port" if port.is_none() => {
        port = Some(
          value
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(invalid)?,
        );
      }
      "hostname" | "port" | "bindaddress" | "bindinterface" => return Err(invalid()),
      "addressfamily" if value != "any" => return Err(invalid()),
      "canonicalizehostname" | "refuseconnection" if !matches!(value, "false" | "no") => {
        return Err(invalid());
      }
      // A saved proxy is already in the route passed to probe_endpoint.
      // Never probe directly through a proxy defined only by SSH config.
      "proxycommand" | "proxyjump" if !explicit_proxy => return Err(invalid()),
      _ => {}
    }
  }
  Ok(config::Endpoint {
    host: host.ok_or_else(invalid)?,
    port: port.ok_or_else(invalid)?,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn windows_route_uses_effective_endpoint_and_never_bypasses_ssh_config() {
    let direct =
      "hostname 127.0.0.1\r\nport 2222\r\naddressfamily any\r\ncanonicalizehostname false\r\n";
    assert_eq!(
      endpoint(direct, false).unwrap(),
      config::Endpoint {
        host: "127.0.0.1".into(),
        port: 2222
      }
    );
    for directive in [
      "proxyjump bastion",
      "proxycommand program %h",
      "bindinterface eth0",
      "hostname other",
      "port 443",
      "addressfamily inet6",
    ] {
      assert!(endpoint(&format!("{direct}{directive}\n"), false).is_err());
    }
    assert!(endpoint(&format!("{direct}proxycommand managed\n"), true).is_ok());
    assert!(endpoint("port 22\n", false).is_err());
    assert!(endpoint("hostname 10.0.0.2\nport 0\n", false).is_err());
  }
}
