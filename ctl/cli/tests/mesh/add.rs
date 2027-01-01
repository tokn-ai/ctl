use std::fs;

use serde_json::{Value, json};
use uuid::Uuid;

use super::{Profile, success};

fn owner() -> Profile {
  let (p, _) = Profile::machine("desk");
  p.provision();
  p.ok(&["mesh", "create", "home", "--recovery-key", "offline"]);
  p.ok(&[
    "host",
    "create",
    "prod",
    "private.test",
    "--user",
    "private-user",
  ]);
  p
}

const ADD: &[&str] = &["mesh", "add", "prod", "--yes"];

#[test]
fn status_resolves_tailscale_and_ordered_fallback_without_logging_in() {
  let desk = owner();
  let server = Profile::fresh();
  desk.ok(&[
    "host",
    "create",
    "node",
    "stale.test",
    "--tailscale-node-id",
    "node_123",
    "--method-name",
    "tailnet",
  ]);
  desk.ok(&["host", "method", "add", "node", "backup", "backup.test"]);
  let devices = desk.0.join("devices");
  fs::write(&devices, r#"{"BackendState":"Running","Peer":{}}"#).unwrap();
  success(desk.remote(
    &server,
    &[
      "mesh", "add", "node", "--route", "tailnet", "--route", "backup", "--yes",
    ],
  ));
  let log = desk.log();
  assert!(log.contains("backup.test") && !log.contains("stale.test"));
  let discover = desk.0.join("discovery-log");
  fs::remove_file(&discover).unwrap();
  let report = |extra: &[&str]| {
    let args = [&["mesh", "status", "--json"][..], extra].concat();
    let status: Value = serde_json::from_str(&success(desk.remote(&server, &args))).unwrap();
    status["groups"][0]["members"][1].clone()
  };
  let local = report(&["--no-probe"]);
  assert_eq!(local["route"], "tailnet");
  assert_eq!(local["status"], "paired");
  assert!(!discover.exists());
  let fallback = report(&[]);
  assert_eq!(fallback["route"], "backup");
  assert_eq!(fallback["status"], "unknown");
  assert!(discover.exists());
  let online = json!({"BackendState":"Running","Peer":{"test":{"ID":"node_123","Online":true,"TailscaleIPs":["100.64.0.12"]}}});
  fs::write(devices, online.to_string()).unwrap();
  assert_eq!(report(&[])["route"], "tailnet");
  assert_eq!(desk.log(), log);
  let policy = desk.export("home", "node");
  for private in [
    "node_123",
    "100.64.",
    "stale.test",
    "backup.test",
    "tailnet",
  ] {
    assert!(!policy.contains(private));
  }
}

#[test]
fn a_failed_bootstrap_does_not_retry_an_older_or_unsigned_operation() {
  let desk = owner();
  let target = Profile::fresh();
  let before = desk.status();
  fs::write(desk.0.join("refuse"), b"").unwrap();
  let output = desk.remote(&target, ADD);
  assert!(!output.status.success());
  assert!(String::from_utf8_lossy(&output.stderr).contains("ctl_mesh 1.0.3"));
  assert_eq!(desk.log().lines().count(), 1);
  assert_eq!(desk.status(), before);
  assert!(!target.0.join("data/mesh/state.json").exists());
}

#[test]
fn one_saved_ssh_login_enrolls_pairs_and_confirms_a_new_target() {
  let desk = owner();
  let server = Profile::fresh();
  let args = [ADD, &["--role", "target", "--tag", "vultr,linux"]].concat();
  success(desk.remote(&server, &args));
  let log = desk.log();
  assert_eq!(log.lines().count(), 1);
  assert!(log.contains("mesh bootstrap --protocol 1.0.3"));
  assert!(log.contains("StrictHostKeyChecking=yes") && log.contains("BatchMode=yes"));
  assert!(!log.contains("vultr") && !log.contains("prod"));
  let status = desk.status();
  let group = &status["groups"][0];
  assert_eq!(group["revision"], 2);
  let member = &group["members"][1];
  assert_eq!(member["name"], "prod");
  assert_eq!(member["roles"], json!(["target"]));
  assert_eq!(member["tags"], json!(["linux", "vultr"]));
  assert_eq!(member["status"], "paired");
  assert_eq!(member["delivery"], "confirmed");
  assert_eq!(member["route"], "SSH");
  let target = server.status();
  assert_eq!(target["local"]["machine_id"], member["machine_id"]);
  assert_eq!(target["groups"][0]["members"][1]["status"], "unbound");
  let remote = fs::read_to_string(server.0.join("data/mesh/state.json")).unwrap();
  for local in [
    "private.test",
    "private-user",
    "offline",
    "fixture:",
    "method_ids",
  ] {
    assert!(!remote.contains(local));
  }
  assert!(!server.0.join(".ssh/authorized_keys").exists());
  assert_eq!(desk.log(), log);
  success(desk.remote(&server, &args));
  assert_eq!(desk.status(), status);
  assert!(!desk.remote(&server, ADD).status.success());
  assert_eq!(desk.status(), status);
  success(desk.remote(&server, &["mesh", "ssh", "prod"]));
  desk.ok(&["mesh", "forget", "prod"]);
  success(desk.remote(&server, &["mesh", "pair", "prod", "--expect", "prod"]));
  assert_eq!(desk.status(), status);
  server.fails(ADD, "policy");
  desk.ok(&["mesh", "remove", "prod"]);
  assert_eq!(desk.list()["peers"], json!([]));
}

#[test]
fn the_selected_group_disambiguates_names_for_routes_pairing_and_ssh() {
  let desk = owner();
  let home = Profile::fresh();
  let work = Profile::fresh();
  success(desk.remote(&home, ADD));
  desk.ok(&["mesh", "grant", "work", "self", "--role", "control"]);
  desk.ok(&["host", "create", "office", "office.test"]);
  let add = [
    "mesh", "add", "office", "--name", "prod", "--yes", "--group",
  ];
  let before = desk.groups();
  assert!(
    !desk
      .remote(&work, &[&add[..], &["home"]].concat())
      .status
      .success()
  );
  assert_eq!(before, desk.groups());
  success(desk.remote(&work, &[&add[..], &["work"]].concat()));
  desk.fails(&["mesh", "ssh", "prod"], "--group");
  for (group, host, account) in [("home", "prod", &home), ("work", "office", &work)] {
    let route = desk.ok(&["mesh", "route", "prod", "--group", group]);
    assert!(route.contains(host));
    success(desk.remote(
      account,
      &["mesh", "pair", host, "--expect", "prod", "--group", group],
    ));
    success(desk.remote(account, &["mesh", "ssh", "prod", "--group", group]));
    let id = account.list()["local"]["machine_id"]
      .as_str()
      .unwrap()
      .to_owned();
    assert!(desk.log().lines().last().unwrap().contains(&id));
  }
}

#[test]
fn interrupted_first_delivery_is_retryable_without_enabling_unsigned_access() {
  let desk = owner();
  let server = Profile::fresh();
  let lock = ctl_core::private_fs::options()
    .read(true)
    .write(true)
    .create_new(true)
    .open(server.0.join("data/mesh/state.lock"))
    .unwrap();
  lock.try_lock().unwrap();
  let failed = desk.remote(&server, ADD);
  assert!(!failed.status.success());
  assert!(String::from_utf8_lossy(&failed.stderr).contains("Delivery unconfirmed"));
  assert!(!server.0.join("data/mesh/state.json").exists());
  let before = desk.status();
  let pending = &before["groups"][0]["members"][1];
  assert_eq!(pending["delivery"], "unconfirmed");
  drop(lock);
  success(desk.remote(&server, ADD));
  let after = desk.status();
  assert_eq!(
    after["groups"][0]["revision"],
    before["groups"][0]["revision"]
  );
  assert_eq!(server.list()["local"]["machine_id"], pending["machine_id"]);
  assert_eq!(after["groups"][0]["members"][1]["delivery"], "confirmed");
}

#[test]
fn an_unclean_ssh_exit_after_target_commit_needs_a_clean_retry() {
  let desk = owner();
  let server = Profile::fresh();
  let disconnect = server.0.join("disconnect-after");
  fs::write(&disconnect, b"").unwrap();
  let failed = desk.remote(&server, ADD);
  assert!(!failed.status.success());
  assert!(String::from_utf8_lossy(&failed.stderr).contains("Delivery unconfirmed"));
  let remote = server.status();
  let pending = desk.status();
  let member = &pending["groups"][0]["members"][1];
  assert_eq!(member["machine_id"], remote["local"]["machine_id"]);
  assert_eq!(member["delivery"], "unconfirmed");
  fs::remove_file(disconnect).unwrap();
  success(desk.remote(&server, ADD));
  assert_eq!(server.status(), remote);
  let confirmed = desk.status();
  assert_eq!(
    confirmed["groups"][0]["revision"],
    pending["groups"][0]["revision"]
  );
  assert_eq!(
    confirmed["groups"][0]["members"][1]["delivery"],
    "confirmed"
  );
}

#[test]
fn add_preserves_existing_names_and_checks_signing_keys_and_account_pins() {
  let desk = owner();
  let server = Profile::fresh();
  let id = server.init("server");
  let identity = server.card(&desk);
  let before = desk.status();
  let bad_pin = [ADD, &["--fingerprint", "SHA256:wrong"]].concat();
  assert!(!desk.remote(&server, &bad_pin).status.success());
  let wrong_name = [ADD, &["--name", "different"]].concat();
  assert!(!desk.remote(&server, &wrong_name).status.success());
  let account = Uuid::new_v4().to_string();
  let path = desk.0.join("hosts.json");
  let mut catalog: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
  catalog["document"]["hosts"][0]["remote_info"] =
    json!({"remote_id":account,"agent_version":"1.0.0"});
  fs::write(&path, catalog.to_string()).unwrap();
  assert!(!desk.remote(&server, ADD).status.success());
  assert_eq!(desk.status(), before);
  assert_eq!(server.list()["local"]["machine_id"], id);
  server.fails(&["mesh", "groups"], "requires a signed mesh");
  fs::write(server.0.join("data/remote-id"), &account).unwrap();
  success(desk.remote(&server, &[ADD, &["--fingerprint", &identity]].concat()));
  assert_eq!(desk.status()["groups"][0]["members"][1]["name"], "server");
  let verified = desk.groups();
  let different = Profile::fresh();
  fs::write(different.0.join("data/remote-id"), &account).unwrap();
  assert!(!desk.remote(&different, ADD).status.success());
  assert!(!different.0.join("data/mesh/state.json").exists());
  let log = desk.log();
  catalog["document"]["hosts"][0]["remote_info"] = Value::Null;
  fs::write(&path, catalog.to_string()).unwrap();
  desk.fails(ADD, "identity");
  assert_eq!(desk.log(), log);
  assert_eq!(desk.groups(), verified);
}

#[test]
fn setup_refuses_disabled_accounts_other_meshes_and_unsigned_directories() {
  let desk = owner();
  let before = desk.status();
  let other = Profile::fresh();
  other.ok(&[
    "mesh",
    "create",
    "home",
    "--name",
    "other",
    "--recovery-key",
    "offline",
  ]);
  let legacy = Profile::fresh();
  legacy.init("legacy");
  let existing = Profile::new();
  existing.init("existing");
  fs::write(legacy.0.join("view"), existing.ok(&["mesh", "export"])).unwrap();
  legacy.ok(&["mesh", "import", "view"]);
  let disabled = Profile::fresh();
  disabled.init("disabled");
  disabled.ok(&["mesh", "disable"]);
  for peer in [&desk, &other, &disabled, &legacy] {
    let file = peer.0.join("data/mesh/state.json");
    let previous = fs::read(&file).unwrap();
    assert!(!desk.remote(peer, ADD).status.success());
    assert_eq!(fs::read(file).unwrap(), previous);
  }
  assert_eq!(desk.status(), before);
  let unknown = Profile::new();
  unknown.fails(
    &["mesh", "bootstrap", "--protocol", "1.0.2"],
    "incompatible",
  );
  assert!(!unknown.0.join("data").exists());
}

#[test]
fn each_push_retries_only_pending_bindings_and_keeps_ssh_status_separate() {
  let desk = owner();
  let server = Profile::fresh();
  let other = Profile::fresh();
  success(desk.remote(&server, ADD));
  desk.ok(&["host", "create", "nas", "nas.test"]);
  success(desk.remote(
    &other,
    &["mesh", "add", "nas", "--role", "route,approve", "--yes"],
  ));
  let before = desk.log();
  let shown = desk.ok(&["mesh", "status"]);
  assert!(shown.contains("unconfirmed") && shown.contains("sync --push"));
  assert!(shown.contains("unknown"));
  assert_eq!(before, desk.log());
  let push = ["mesh", "sync", "--push"];
  fs::write(desk.0.join("refuse"), b"").unwrap();
  assert!(!desk.remote(&server, &push).status.success());
  fs::remove_file(desk.0.join("refuse")).unwrap();
  assert_eq!(
    desk.status()["groups"][0]["members"][2]["delivery"],
    "unconfirmed"
  );
  success(desk.remote(&server, &push));
  assert_eq!(
    desk.status()["groups"][0]["members"][2]["delivery"],
    "confirmed"
  );
  let delivered = desk.log();
  assert_eq!(delivered.lines().count(), before.lines().count() + 2);
  success(desk.remote(&server, &push));
  assert_eq!(delivered, desk.log());
  assert_eq!(server.status()["groups"][0]["revision"], 3);
  server.fails(&push, "policy");
  success(desk.remote(&server, &["mesh", "ssh", "prod"]));
}
