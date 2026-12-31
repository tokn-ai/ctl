use std::io::Write;
use std::process::{Output, Stdio};

use serde_json::{Value, json};

fn check(input: &Value) -> Output {
  let mut child = ctl_core::process::background_std_command(env!("CARGO_BIN_EXE_vpnd"))
    .arg("--check")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  let data = input.to_string();
  let result = child.stdin.take().unwrap().write_all(data.as_bytes());
  // Oversized input is rejected without waiting for the writer to finish.
  if let Err(error) = result {
    assert!(data.len() > 256 * 1024 && error.kind() == std::io::ErrorKind::BrokenPipe);
  }
  child.wait_with_output().unwrap()
}

fn valid(input: &Value) {
  let result = check(input);
  assert!(
    result.status.success(),
    "{}",
    String::from_utf8_lossy(&result.stderr)
  );
  assert!(
    result.stdout.is_empty(),
    "checking must never advertise readiness"
  );
  assert_eq!(result.stderr, b"");
}

fn rejected(input: &Value) {
  let result = check(input);
  assert!(!result.status.success());
  assert_eq!(result.stdout, b"");
  let error = String::from_utf8(result.stderr).unwrap();
  assert_ne!(error, "");
  assert!(!error.contains("private-marker"));
}

#[test]
fn managed_rejects_invalid_launch_frames_without_echoing_credentials() {
  let mut oversized = b"private-marker".to_vec();
  oversized.resize(ctl_ipc::vpnd::MAX_LAUNCH_BYTES + 1, b' ');
  for bytes in [
    b"private-marker\n".to_vec(),
    br#"{"settings":{"provider":"tailscale","hostname":"private-marker"}}"#.to_vec(),
    b"{\"settings\":{\"provider\":\"tailscale\",\"hostname\":\"private-marker\"},\"identity\":null}\n".to_vec(),
    oversized,
  ] {
    let mut child = ctl_core::process::background_std_command(env!("CARGO_BIN_EXE_vpnd"))
      .arg("--managed")
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()
      .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert_eq!(
      serde_json::from_slice::<Value>(&result.stdout).unwrap(),
      json!({"event":"failed","reason":"invalid_profile"})
    );
    assert!(!String::from_utf8_lossy(&result.stderr).contains("private-marker"));
  }
}

#[test]
fn requires_loopback_even_in_validation_mode() {
  for address in ["0.0.0.0:1080", "[::]:1080", "192.0.2.2:1080"] {
    let output = ctl_core::process::background_std_command(env!("CARGO_BIN_EXE_vpnd"))
      .args(["--check", "--listen", address])
      .output()
      .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("loopback"));
  }
}

#[test]
fn wireguard_checks_keys_peers_and_routes_without_resolving_the_gateway() {
  use base64::prelude::{BASE64_STANDARD, Engine as _};
  let config = format!(
    "[Interface]\nAddress = 10.0.0.1/24\nPrivateKey = {}\n\
     [Peer]\nPublicKey = {}\nAllowedIPs = 10.0.0.0/8\nEndpoint = vpn.invalid:51820\n",
    BASE64_STANDARD.encode([1; 32]),
    BASE64_STANDARD.encode([2; 32]),
  );
  valid(&json!({"provider":"wireguard","config":config}));
  for invalid in [
    config.replace("10.0.0.0/8", "10.0.0.0/33"),
    config.replace("vpn.invalid:51820", "vpn.invalid:0"),
    config.replace("AllowedIPs = 10.0.0.0/8\n", ""),
    format!("{config}[Peer]\n"),
  ] {
    rejected(&json!({"provider":"wireguard","config":invalid}));
  }
}

#[test]
fn rejects_unsupported_or_unsafe_profiles_without_echoing_them() {
  rejected(&json!({"provider":"private-marker"}));
  rejected(&json!({"provider":"wireguard","config":42,"private-marker":false}));
  rejected(&json!({"provider":"wireguard","config":"[Interface]\nPostUp=private-marker"}));
  rejected(&json!({"provider":"wireguard","config":"[Interface]\nPrivateKey=private-marker"}));
  rejected(&json!({"provider":"wireguard","config":"private-marker".repeat(25_000)}));
}

#[cfg(feature = "openvpn")]
#[test]
fn validates_openvpn_credentials_and_rejects_external_instructions() {
  let config = "client\nremote vpn.invalid 1194 udp\nauth-user-pass\n<ca>\nfixture\n</ca>\n";
  let mut profile =
    json!({"provider":"openvpn","config":config,"username":"fixture","password":"private-marker"});
  valid(&profile);
  profile["config"] = format!("{config}up /bin/something\n").into();
  rejected(&profile);
  profile["config"] = config.into();
  profile["username"] = Value::Null;
  rejected(&profile);
}

#[cfg(all(unix, feature = "openconnect"))]
#[test]
fn validates_openconnect_protocols_and_https_gateways() {
  let mut profile = json!({"provider":"openconnect","url":"gateway.invalid/group","username":"test","password":"private-marker"});
  valid(&profile);
  profile["protocol"] = "anyconnect".into();
  valid(&profile);
  for url in [
    "http://gateway.invalid",
    "https://user:private-marker@gateway.invalid",
    "https://",
    "invalid host",
  ] {
    profile["url"] = url.into();
    rejected(&profile);
  }
}

#[cfg(feature = "tailscale")]
#[test]
fn checks_tsnet_profiles_offline_and_accepts_the_old_opt_in_field() {
  let mut profile =
    json!({"provider":"tailscale","hostname":"test-node","auth_key":"private-marker"});
  valid(&profile);
  profile["experimental"] = true.into();
  valid(&profile);
  profile["exit_node"] = "auto:any".into();
  valid(&profile);
  profile["exit_node"] = "https://private-marker".into();
  rejected(&profile);
  profile["exit_node"] = Value::Null;
  profile["control_url"] = "https://control.example.net".into();
  valid(&profile);
  for bad_url in [
    "http://control.example.net",
    "https://user:private-marker@control.example.net",
    "file:///tmp/ctl",
    "https://example.net/?token=private-marker",
  ] {
    profile["control_url"] = bad_url.into();
    rejected(&profile);
  }
  profile["control_url"] = Value::Null;
  profile["state_file"] = "relative.json".into();
  rejected(&profile);
  profile["state_file"] = Value::Null;
  profile["state_key"] = "private-marker".into();
  rejected(&profile);
  profile.as_object_mut().unwrap().remove("state_key");
  profile["hostname"] = "-bad-name".into();
  rejected(&profile);
}
