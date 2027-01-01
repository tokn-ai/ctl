use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use uuid::Uuid;

#[cfg(unix)]
#[path = "mesh/ssh.rs"]
mod ssh;

#[path = "mesh/policy.rs"]
mod policy;

#[path = "mesh/setup.rs"]
mod setup;

#[path = "mesh/invite.rs"]
mod invite;

struct Profile(PathBuf);

impl Profile {
  fn new() -> Self {
    let path = std::env::temp_dir().join(format!("ctl-mesh-{}", Uuid::new_v4()));
    ctl_core::private_fs::create_directory(&path).unwrap();
    Self(path)
  }

  fn ctl(&self, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ctl"));
    command
      .current_dir(&self.0)
      .args(args)
      .env("HOME", &self.0)
      .env("USERPROFILE", &self.0)
      .env("TOKIO_WORKER_THREADS", "2")
      .env("CTL_DATA_DIR", self.0.join("data"))
      .env("CTL_CONFIG_DIR", self.0.join("data"))
      .env("CTL_HOSTS_PATH", self.0.join("hosts.json"))
      .env("CTLD_SOCKET_PATH", self.0.join("daemon.sock"))
      .env("CTLD_VPN_SOCKET_PATH", self.0.join("vpn.sock"))
      .env("CTLD_BIN", self.0.join("no-broker"))
      .env_remove("SSH_AUTH_SOCK");
    command
  }

  fn output(&self, args: &[&str]) -> Output {
    self.ctl(args).output().unwrap()
  }

  fn ok(&self, args: &[&str]) -> String {
    success(self.output(args))
  }

  fn fails(&self, args: &[&str], expected: &str) {
    let output = self.output(args);
    assert!(!output.status.success(), "{args:?} unexpectedly succeeded");
    assert!(
      String::from_utf8_lossy(&output.stderr).contains(expected),
      "{output:?}"
    );
  }

  fn init(&self, name: &str) -> String {
    self.ok(&["mesh", "init", name]).trim().to_owned()
  }

  fn list(&self) -> Value {
    serde_json::from_str(&self.ok(&["mesh", "list", "--json"])).unwrap()
  }

  fn public_key(&self) -> String {
    let mut blob = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
    blob.extend(1..=32);
    let key = format!("ssh-ed25519 {}", STANDARD.encode(blob));
    fs::write(
      self.0.join("device.pub"),
      format!("{key} private@comment\r\n"),
    )
    .unwrap();
    key
  }
}

fn success(output: Output) -> String {
  assert!(output.status.success(), "{output:?}");
  String::from_utf8(output.stdout).unwrap()
}

impl Drop for Profile {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

#[test]
fn explicit_enable_stable_identity_and_local_only_commands() {
  let a = Profile::new();
  a.fails(&["mesh", "list"], "disabled");
  a.fails(
    &["-H", "production", "mesh", "init", "ignored"],
    "Omit --host",
  );
  a.fails(
    &["mesh", "init", "ignored", "--method", "ssh"],
    "Omit --host",
  );
  a.fails(&["mesh", "init", "name\nwith control"], "machine name");
  assert!(!a.0.join("data/mesh").exists());
  let id = a.init("first");
  assert_eq!(id, a.init("first"));
  a.fails(&["mesh", "init", "other"], "rename");
  a.ok(&["mesh", "rename", "renamed"]);
  assert_eq!(a.list()["local"], json!({"machine_id":id,"name":"renamed"}));
  a.ok(&["mesh", "disable"]);
  a.fails(&["mesh", "export"], "disabled");
  a.fails(
    &["mesh", "peer", "--protocol", "1.0.1", "--expect", &id],
    "disabled",
  );
  assert_eq!(a.init("renamed"), id);
  assert!(!a.0.join("hosts.json").exists());
  let path = a.0.join("data/mesh/state.json");
  fs::write(&path, b"invalid").unwrap();
  a.fails(&["mesh", "init", "renamed"], "Invalid mesh JSON");
  assert_eq!(fs::read(path).unwrap(), b"invalid");
}

#[test]
fn offline_exchange_cannot_supply_routes_change_self_or_resolve_ambiguous_names() {
  let a = Profile::new();
  let b = Profile::new();
  let id = a.init("work");
  let peer = b.init("office");
  let file = a.0.join("machines.json");
  let mut exported: Value = serde_json::from_str(&b.ok(&["mesh", "export"])).unwrap();
  let other = Uuid::new_v4().to_string();
  exported["machines"] = json!([
    {"machine_id": id, "name":"replacement"},
    {"machine_id": other, "name":"office"},
  ]);
  fs::write(&file, exported.to_string()).unwrap();
  for _ in 0..2 {
    a.ok(&["mesh", "import", "machines.json"]);
  }
  let before = a.list();
  assert_eq!(before["local"]["name"], "work");
  let peers = before["peers"].as_array().unwrap();
  assert_eq!(peers.len(), 2);
  assert!(peers.iter().all(|item| item["binding"].is_null()));
  a.fails(&["mesh", "ssh", "office"], "Ambiguous");
  a.fails(&["mesh", "route", &peer], "no local route");
  let mut malformed = exported.clone();
  malformed["source"]["destination"] = json!("attacker.invalid");
  fs::write(&file, malformed.to_string()).unwrap();
  a.fails(&["mesh", "import", "machines.json"], "Invalid mesh JSON");
  exported["machines"][0]["machine_id"] = json!(peer);
  fs::write(&file, exported.to_string()).unwrap();
  a.fails(&["mesh", "import", "machines.json"], "Duplicate");
  assert_eq!(a.list(), before);
  a.ok(&["mesh", "forget", &peer]);
  a.ok(&["mesh", "forget", "office"]);
  assert_eq!(a.list()["peers"], json!([]));
}

#[test]
fn key_requests_are_explicit_bounded_canonical_and_destination_scoped() {
  let a = Profile::new();
  let local = a.init("laptop");
  let target = Uuid::new_v4().to_string();
  let args = ["mesh", "request", &target, "--public-key", "device.pub"];
  let public = a.public_key();
  let request: Value = serde_json::from_str(&a.ok(&args)).unwrap();
  assert_eq!(
    request,
    json!({
      "protocol_version":"1.0.1",
      "requester":{"machine_id":local, "name":"laptop"},
      "target_id":target,
      "public_key": public,
    })
  );
  a.fails(
    &["mesh", "request", &local, "--public-key", "device.pub"],
    "identity",
  );
  a.fails(
    &["mesh", "request", &target, "--public-key", "device"],
    ".pub",
  );
  for input in [
    "-----BEGIN OPENSSH PRIVATE KEY-----".to_owned(),
    format!("no-pty {public}"),
    format!("{public}\n{public}"),
    "ssh-ed25519 ZmFrZQ==".into(),
    format!("ssh-ed25519 {}", STANDARD.encode([1; 51])),
  ] {
    fs::write(a.0.join("device.pub"), input).unwrap();
    a.fails(&args, "public key");
  }
  fs::write(a.0.join("device.pub"), vec![1; 8193]).unwrap();
  a.fails(&args, "too large");
}
