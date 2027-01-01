//! Exercise both CLI processes and the real framing without live SSH accounts.
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Output;

use ctl_core::test_fixtures::shell_command;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Profile, success};

#[path = "managed.rs"]
mod managed;

#[path = "add.rs"]
mod add;

impl Profile {
  fn machine(name: &str) -> (Self, String) {
    let profile = Self::new();
    let home = &profile.0;
    fs::create_dir(home.join(".ssh")).unwrap();
    // The passive check must not open a direct socket for a configured proxy.
    fs::write(home.join(".ssh/config"), "Host *\n  ProxyCommand false\n").unwrap();
    symlink(env!("CARGO_BIN_EXE_ctl"), home.join("ctl")).unwrap();
    shell_command(
      home.join("ssh"),
      r#"
      set -eu
      echo "$*" >> "$HOME/ssh-log"
      test ! -e "$HOME/refuse" || exit 255
      for last do :; done
      export HOME="$REMOTE" CTL_DATA_DIR="$REMOTE/data" CTL_CONFIG_DIR="$REMOTE/data"
      export CTL_HOSTS_PATH="$REMOTE/hosts.json" SHELL=/bin/sh
      cd "$REMOTE"
      if test -e "$REMOTE/disconnect-after"; then
        /bin/sh -c "$last"
        exit 255
      fi
      exec /bin/sh -c "$last"
    "#,
    )
    .unwrap();
    shell_command(
      home.join("tailscale"),
      r#"echo checked >> "$HOME/discovery-log"
      cat "$HOME/devices""#,
    )
    .unwrap();
    let id = profile.init(name);
    (profile, id)
  }

  fn remote(&self, peer: &Self, args: &[&str]) -> Output {
    self
      .ctl(args)
      .env(
        "PATH",
        std::env::join_paths([self.0.as_path(), "/bin".as_ref()]).unwrap(),
      )
      .env("REMOTE", &peer.0)
      .output()
      .unwrap()
  }

  fn log(&self) -> String {
    fs::read_to_string(self.0.join("ssh-log")).unwrap()
  }

  fn pair(&self, peer: &Self, id: &str) {
    self.ok(&[
      "host",
      "create",
      "saved",
      "device.test",
      "--user",
      "private-user",
      "--identity-file",
      "private-path",
    ]);
    success(self.remote(peer, &["mesh", "pair", "saved", "--expect", id]));
  }
}

#[test]
fn sync_pins_the_source_and_keeps_other_machines_unbound() {
  let (server, id) = Profile::machine("prod");
  let (router, router_id) = Profile::machine("router");
  let (laptop, laptop_id) = Profile::machine("laptop");
  router.pair(&server, &id);
  laptop.pair(&router, &router_id);
  assert_eq!(laptop.list()["peers"].as_array().unwrap().len(), 2);
  laptop.fails(&["mesh", "ssh", "prod"], "no local route");
  assert_eq!(router.list()["peers"].as_array().unwrap().len(), 1);
  success(laptop.remote(&router, &["mesh", "sync", "router", "--push"]));
  router.fails(&["mesh", "route", &laptop_id], "no local route");
  let export = router.ok(&["mesh", "export"]);
  for private in [
    "device.test",
    "private-user",
    "private-path",
    "binding",
    "host_id",
    "method_id",
  ] {
    assert!(!export.contains(private));
  }
  let before = router.list();
  let failed = router.remote(&laptop, &["mesh", "sync", "prod"]);
  assert!(!failed.status.success());
  assert_eq!(router.list(), before);
  server.ok(&["mesh", "rename", "production"]);
  success(router.remote(&server, &["mesh", "sync", "prod"]));
  success(router.remote(&server, &["mesh", "sync", "production"]));
  let log = router.log();
  for option in [
    "StrictHostKeyChecking=yes",
    "ControlPath=none",
    "ForwardAgent=no",
    "BatchMode=yes",
  ] {
    assert!(log.contains(option), "{log}");
  }
}

#[test]
fn rediscovery_and_fallback_use_only_local_ordered_methods() {
  let (client, _) = Profile::machine("laptop");
  let (server, id) = Profile::machine("prod");
  let hop: Value =
    serde_json::from_str(&client.ok(&["host", "create", "hop", "router.test", "--json"])).unwrap();
  let gateway = format!(
    "host:{}/{}",
    hop["host_id"].as_str().unwrap(),
    hop["preferred_method_id"].as_str().unwrap()
  );
  client.ok(&[
    "host",
    "create",
    "node",
    "stale.test",
    "--tailscale-node-id",
    "node_123",
    "--method-name",
    "tailnet",
  ]);
  client.ok(&[
    "host",
    "method",
    "add",
    "node",
    "via",
    "internal.test",
    "--gateway",
    &gateway,
  ]);
  fs::write(
    client.0.join("devices"),
    r#"{"BackendState":"Running","Peer":{}}"#,
  )
  .unwrap();
  let pair = [
    "mesh", "pair", "node", "--expect", &id, "--route", "tailnet", "--route", "via",
  ];
  success(client.remote(&server, &pair));
  let log = client.log();
  assert!(
    log.contains("ProxyJump=router.test") && log.contains("internal.test"),
    "{log}"
  );
  assert!(!log.contains("stale.test"));

  let offline = json!({"BackendState":"Running","Peer":{"test":{"ID":"node_123","Online":false,"TailscaleIPs":["100.64.0.10"]}}});
  fs::write(client.0.join("devices"), offline.to_string()).unwrap();
  success(client.remote(&server, &["mesh", "sync", "prod"]));
  assert!(
    client
      .log()
      .lines()
      .last()
      .unwrap()
      .contains("internal.test")
  );

  for address in ["100.64.0.12", "100.64.0.15"] {
    let devices = json!({"BackendState":"Running","Peer":{"test":{"ID":"node_123","Online":true,"TailscaleIPs":[address]}}});
    fs::write(client.0.join("devices"), devices.to_string()).unwrap();
    success(client.remote(&server, &["mesh", "sync", "prod"]));
    assert!(client.log().lines().last().unwrap().contains(address));
  }
  let export = client.ok(&["mesh", "export"]);
  for local in ["node_123", "100.64.", "internal.test", "router.test"] {
    assert!(!export.contains(local));
  }
  // An authentication failure must never retry via the other method.
  fs::write(client.0.join("refuse"), "").unwrap();
  assert!(
    !client
      .remote(&server, &["mesh", "sync", "prod"])
      .status
      .success()
  );
  assert_eq!(client.log().lines().count(), 5);
  client.ok(&["host", "method", "remove", "node", "via"]);
  client.ok(&["host", "method", "add", "node", "via", "changed.test"]);
  client.fails(&["mesh", "route", "prod"], "no longer exists");
}

#[test]
fn approved_queue_is_target_scoped_idempotent_and_reversible() {
  let (server, id) = Profile::machine("prod");
  let (router, router_id) = Profile::machine("router");
  let (laptop, laptop_id) = Profile::machine("laptop");
  router.pair(&server, &id);
  laptop.pair(&router, &router_id);
  let key = laptop.public_key();
  let path = server.0.join(".ssh/authorized_keys");
  let original = b"# untouched foreign bytes \xff\r\nother-key\n";
  fs::write(&path, original).unwrap();
  fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
  let submit = [
    "mesh",
    "request",
    "prod",
    "--public-key",
    "device.pub",
    "--via",
    "router",
  ];
  success(laptop.remote(&router, &submit));
  success(laptop.remote(&router, &submit));
  let pending = router.ok(&["mesh", "requests"]);
  assert_eq!(pending.matches("Requester").count(), 1);
  let fingerprint = pending
    .split_whitespace()
    .find(|word| word.starts_with("SHA256:"))
    .unwrap();
  assert!(!router.ok(&["mesh", "export"]).contains(&key));
  assert!(!router.list().to_string().contains(&key));
  router.ok(&["mesh", "reject", "prod", &laptop_id]);
  router.fails(
    &["mesh", "approve", "prod", "--from", &laptop_id],
    "No matching",
  );
  success(laptop.remote(&router, &submit));
  router.ok(&["mesh", "approve", "prod", "--from", &laptop_id]);
  router.fails(
    &[
      "mesh",
      "approve",
      "prod",
      "--from",
      &laptop_id,
      "--fingerprint",
      "SHA256:wrong",
    ],
    "fingerprint",
  );
  assert_eq!(router.log().lines().count(), 1);
  assert_eq!(fs::read(&path).unwrap(), original);
  let approve = [
    "mesh",
    "approve",
    "prod",
    "--from",
    &laptop_id,
    "--fingerprint",
    fingerprint,
  ];
  success(router.remote(&server, &approve));
  success(laptop.remote(&router, &submit));
  success(router.remote(&server, &approve));
  assert_eq!(
    fs::read(&path).unwrap(),
    [
      original.as_slice(),
      format!("{key} ctl-mesh:{laptop_id}\n").as_bytes()
    ]
    .concat()
  );
  assert!(router.ok(&["mesh", "requests"]).contains("No pending"));
  let revoke = [
    "mesh",
    "revoke",
    "prod",
    &laptop_id,
    "--fingerprint",
    fingerprint,
  ];
  success(router.remote(&server, &revoke));
  assert_eq!(fs::read(&path).unwrap(), original);
  let restricted = format!("restrict,command=\"echo hi\" {key} owner\n");
  fs::write(&path, &restricted).unwrap();
  success(laptop.remote(&router, &submit));
  assert!(!router.remote(&server, &approve).status.success());
  assert!(!router.remote(&server, &revoke).status.success());
  assert_eq!(fs::read_to_string(&path).unwrap(), restricted);
  assert!(router.ok(&["mesh", "requests"]).contains(fingerprint));
}

#[test]
fn a_paired_account_pin_must_survive_both_local_and_remote_changes() {
  let (server, id) = Profile::machine("prod");
  let (client, _) = Profile::machine("laptop");
  let account = Uuid::new_v4().to_string();
  let remote_id = server.0.join("data/remote-id");
  fs::write(&remote_id, format!("{account}\r\n")).unwrap();
  client.ok(&["host", "create", "saved", "prod.test"]);
  let path = client.0.join("hosts.json");
  let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
  snapshot["document"]["hosts"][0]["remote_info"] =
    json!({"remote_id": account, "agent_version":"1.0.0"});
  fs::write(&path, snapshot.to_string()).unwrap();
  success(client.remote(&server, &["mesh", "pair", "saved", "--expect", &id]));
  assert!(!client.ok(&["mesh", "export"]).contains(&account));
  fs::write(&remote_id, Uuid::new_v4().to_string()).unwrap();
  assert!(
    !client
      .remote(&server, &["mesh", "sync", "prod"])
      .status
      .success()
  );
  snapshot["document"]["hosts"][0]["remote_info"] = Value::Null;
  fs::write(&path, snapshot.to_string()).unwrap();
  client.fails(&["mesh", "route", "prod"], "identity");
  assert_eq!(client.log().lines().count(), 2);
}

#[test]
fn file_approval_checks_the_target_and_refuses_links_and_embedded_options() {
  let (server, id) = Profile::machine("prod");
  let (router, _) = Profile::machine("router");
  let (laptop, _) = Profile::machine("laptop");
  router.pair(&server, &id);
  let key = laptop.public_key();
  let output = laptop.output(&["mesh", "request", &id, "--public-key", "device.pub"]);
  let fingerprint = String::from_utf8(output.stderr)
    .unwrap()
    .split_whitespace()
    .last()
    .unwrap()
    .to_owned();
  let request: Value = serde_json::from_slice(&output.stdout).unwrap();
  let file = router.0.join("request");
  let args = [
    "mesh",
    "approve",
    "prod",
    "request",
    "--fingerprint",
    &fingerprint,
  ];
  let mut invalid = request.clone();
  invalid["target_id"] = json!(Uuid::new_v4());
  fs::write(&file, invalid.to_string()).unwrap();
  router.fails(&args, "identity");
  for bad in [
    format!("restrict {key}"),
    format!("{key}\n{key}"),
    format!("{key} injected-comment"),
  ] {
    let mut invalid = request.clone();
    invalid["public_key"] = json!(bad);
    fs::write(&file, invalid.to_string()).unwrap();
    router.fails(&args, "public key");
  }
  assert_eq!(router.log().lines().count(), 1);
  fs::write(&file, request.to_string()).unwrap();
  let victim = server.0.join("other");
  let path = server.0.join(".ssh/authorized_keys");
  fs::write(&victim, "protected").unwrap();
  symlink(&victim, &path).unwrap();
  assert!(!router.remote(&server, &args).status.success());
  fs::remove_file(&path).unwrap();
  fs::hard_link(&victim, &path).unwrap();
  assert!(!router.remote(&server, &args).status.success());
  assert_eq!(fs::read_to_string(victim).unwrap(), "protected");
}

#[test]
fn peer_selection_and_private_store_fail_closed() {
  let (server, id) = Profile::machine("prod");
  let expect = Uuid::new_v4().to_string();
  let args = [
    "mesh",
    "peer",
    "--protocol",
    "1.0.1",
    "--expect",
    &id,
    "--account",
    &expect,
  ];
  server.fails(
    &["mesh", "peer", "--protocol", "1.0.3", "--expect", &id],
    "incompatible",
  );
  server.fails(&args, "identity");
  fs::write(server.0.join("data/remote-id"), Uuid::new_v4().to_string()).unwrap();
  server.fails(&args, "identity");
  let store = server.0.join("data/mesh/state.json");
  assert_eq!(
    fs::metadata(&store).unwrap().permissions().mode() & 0o777,
    0o600
  );
  let saved = server.0.join("saved");
  fs::rename(&store, &saved).unwrap();
  symlink(&saved, &store).unwrap();
  server.fails(&["mesh", "list"], "Mesh I/O");
}
