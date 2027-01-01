use serde_json::{Value, json};
use std::fs;

use super::{Profile, success};

impl Profile {
  pub(super) fn provision(&self) {
    for name in ["device", "issuer"] {
      ctl_core::vpn_vault::fixture_key(&self.0.join("data/mesh").join(name)).unwrap();
    }
  }

  pub(super) fn create(&self) -> String {
    self.ok(&["mesh", "create", "--recovery-key", "offline"]);
    self.groups()["fingerprint"].as_str().unwrap().to_owned()
  }

  pub(super) fn groups(&self) -> Value {
    serde_json::from_str(&self.ok(&["mesh", "groups", "--json"])).unwrap()
  }

  pub(super) fn card(&self, owner: &Self) -> String {
    let output = self.output(&["mesh", "identity"]);
    let fingerprint = String::from_utf8_lossy(&output.stderr)
      .split_whitespace()
      .last()
      .unwrap()
      .to_owned();
    let card = success(output);
    fs::write(owner.0.join("identity"), card).unwrap();
    fingerprint
  }

  pub(super) fn grant(&self, group: &str, device: &Self, roles: &str) {
    let pin = device.card(self);
    self.ok(&[
      "mesh",
      "grant",
      group,
      "identity",
      "--fingerprint",
      &pin,
      "--role",
      roles,
      "--tag",
      "linux,lab",
    ]);
  }

  pub(super) fn export(&self, group: &str, id: &str) -> String {
    self.ok(&["mesh", "export", "--group", group, "--for", id])
  }

  pub(super) fn import(&self, view: &str, pin: &str) {
    fs::write(self.0.join("view"), view).unwrap();
    self.ok(&["mesh", "import", "view", "--trust", pin]);
  }
}

fn device(name: &str) -> (Profile, String) {
  let p = Profile::new();
  let id = p.init(name);
  p.provision();
  (p, id)
}

#[test]
fn enrollment_pins_both_sides_and_scopes_replication_by_group() {
  let (owner, owner_id) = device("owner");
  let (controller, id) = device("laptop");
  let (server, target) = device("prod");
  let (other, _) = device("unrelated");
  let pin = owner.create();
  let identity = controller.card(&owner);
  owner.fails(
    &[
      "mesh",
      "grant",
      "work",
      "identity",
      "--role",
      "control",
      "--fingerprint",
      "wrong",
    ],
    "signature",
  );
  let mut card: Value =
    serde_json::from_slice(&fs::read(owner.0.join("identity")).unwrap()).unwrap();
  card["data"]["machine"]["name"] = json!("renamed");
  fs::write(owner.0.join("identity"), card.to_string()).unwrap();
  owner.fails(
    &[
      "mesh",
      "grant",
      "work",
      "identity",
      "--role",
      "control",
      "--fingerprint",
      &identity,
    ],
    "signature",
  );
  owner.grant("work", &controller, "control,replicate");
  owner.grant("work", &server, "target");
  owner.grant("personal", &other, "target");
  let view = owner.export("work", &id);
  assert!(!view.contains("unrelated") && !view.contains("personal") && !view.contains("fixture:"));
  let limited = owner.export("work", &target);
  assert!(!limited.contains("laptop") && !limited.contains(&id));
  fs::write(controller.0.join("view"), &view).unwrap();
  controller.fails(&["mesh", "import", "view", "--trust", "wrong"], "signature");
  controller.import(&view, &pin);
  assert_eq!(controller.export("work", &target), limited);
  server.import(&limited, &pin);
  assert_eq!(
    server.groups()["groups"][0]["members"]
      .as_array()
      .unwrap()
      .len(),
    1
  );
  assert!(!server.list().to_string().contains("laptop"));
  server.fails(
    &["mesh", "export", "--group", "work", "--for", &id],
    "policy",
  );
  server.fails(
    &["mesh", "grant", "work", "self", "--role", "control"],
    "policy",
  );
  server.fails(
    &["mesh", "peer", "--expect", &target, "--protocol", "1.0.1"],
    "incompatible",
  );
  server.fails(
    &["mesh", "enter", "--expect", &target, "--protocol", "1.0.1"],
    "incompatible",
  );
  owner.fails(&["mesh", "export"], "--group");
  controller.fails(&["mesh", "remove", "work", &target], "policy");
  assert_eq!(controller.groups()["owner"]["machine_id"], owner_id);
  assert_eq!(
    controller.groups()["groups"][0]["members"]
      .as_array()
      .unwrap()
      .len(),
    2
  );
  let mut bad: Value = serde_json::from_str(&view).unwrap();
  bad["view"]["head"]["data"]["number"] = json!(99);
  fs::write(controller.0.join("view"), bad.to_string()).unwrap();
  controller.fails(&["mesh", "import", "view"], "signature");
  owner.ok(&["mesh", "remove", "work", &id]);
  let updated = owner.export("work", &id);
  controller.import(&updated, &pin);
  controller.import(&updated, &pin);
  assert!(!controller.list().to_string().contains(&target));
  let removed = controller.status();
  assert_eq!(removed["groups"][0]["members"][0]["status"], "removed");
  assert!(!removed.to_string().contains(&target));
  fs::write(controller.0.join("view"), view).unwrap();
  controller.fails(&["mesh", "import", "view"], "Stale");
  controller.fails(
    &["mesh", "export", "--group", "work", "--for", &target],
    "policy",
  );
}

#[test]
fn recovery_changes_owner_and_discards_stale_authority() {
  let (owner, _) = device("old");
  let (backup, backup_id) = device("backup");
  let (server, target) = device("server");
  let pin = owner.create();
  owner.grant("home", &backup, "replicate");
  owner.grant("home", &server, "target");
  let old = owner.export("home", &target);
  server.import(&old, &pin);
  backup.import(&owner.export("home", &backup_id), &pin);
  fs::copy(owner.0.join("offline"), backup.0.join("recovery")).unwrap();
  backup.ok(&[
    "mesh",
    "recover",
    "--recovery-key",
    "recovery",
    "--epoch",
    "2",
  ]);
  backup.fails(
    &[
      "mesh",
      "recover",
      "--recovery-key",
      "recovery",
      "--epoch",
      "2",
    ],
    "Stale",
  );
  let reset = backup.export("home", &target);
  server.import(&reset, &pin);
  assert_eq!(server.groups()["owner"]["machine_id"], backup_id);
  assert_eq!(server.groups()["groups"][0]["members"], json!([]));
  fs::write(server.0.join("old"), &old).unwrap();
  server.fails(&["mesh", "import", "old"], "Stale");
  backup.grant("home", &server, "target");
  server.import(&backup.export("home", &target), &pin);
  assert_eq!(
    server.groups()["groups"][0]["members"][0]["device"]["machine"]["machine_id"],
    target
  );
}

#[test]
fn overlapping_groups_do_not_combine_roles_and_partial_views_are_rejected() {
  let (owner, _) = device("owner");
  let (laptop, id) = device("laptop");
  let (other, _) = device("peer");
  let (server, _) = device("db");
  let pin = owner.create();
  owner.grant("home", &laptop, "control");
  owner.grant("home", &other, "target");
  owner.grant("work", &laptop, "target");
  owner.grant("work", &server, "target");
  owner.grant("work", &other, "approve,target");
  let home = owner.export("home", &id);
  let mut incomplete: Value = serde_json::from_str(&home).unwrap();
  incomplete["view"]["members"]
    .as_array_mut()
    .unwrap()
    .retain(|m| m["device"]["machine"]["machine_id"] == id);
  fs::write(laptop.0.join("unsigned"), incomplete.to_string()).unwrap();
  laptop.fails(&["mesh", "import", "unsigned", "--trust", &pin], "identity");
  laptop.import(&home, &pin);
  laptop.import(&owner.export("work", &id), &pin);
  laptop.public_key();
  let request = ["mesh", "request", "peer", "--public-key", "device.pub"];
  laptop.fails(&request, "--group");
  laptop.fails(
    &[request.as_slice(), &["--group", "work"]].concat(),
    "policy",
  );
  let permitted: Value =
    serde_json::from_str(&laptop.ok(&[request.as_slice(), &["--group", "home"]].concat())).unwrap();
  assert_eq!(permitted["proof"]["group"], "home");
  assert!(
    laptop.list()["peers"]
      .as_array()
      .unwrap()
      .iter()
      .all(|p| p["machine"]["name"] != "db")
  );
  laptop.ok(&["mesh", "forget", "peer"]);
  assert_eq!(laptop.list()["peers"].as_array().unwrap().len(), 2);
  laptop.fails(
    &["mesh", "approve", "peer", "unsigned"],
    "Invalid mesh JSON",
  );
}

#[test]
fn a_local_rename_is_visible_before_the_owner_updates_the_signed_name() {
  let (owner, _) = device("owner");
  let (laptop, id) = device("laptop");
  let pin = owner.create();
  owner.grant("work", &laptop, "control");
  laptop.import(&owner.export("work", &id), &pin);
  laptop.ok(&["mesh", "rename", "notebook"]);
  let before = laptop.groups();
  assert_eq!(before["local"], laptop.list()["local"]);
  let signed_name =
    |data: &Value| data["groups"][0]["members"][0]["device"]["machine"]["name"].clone();
  assert_eq!(signed_name(&before), "laptop");
  owner.grant("work", &laptop, "control");
  laptop.import(&owner.export("work", &id), &pin);
  assert_eq!(signed_name(&laptop.groups()), "notebook");
}

#[test]
fn ownership_material_is_local_and_missing_keys_are_not_silently_replaced() {
  let (owner, id) = device("owner");
  fs::write(owner.0.join("protected"), b"untouched").unwrap();
  owner.fails(
    &["mesh", "create", "--recovery-key", "protected"],
    "Mesh I/O",
  );
  assert_eq!(fs::read(owner.0.join("protected")).unwrap(), b"untouched");
  owner.create();
  owner.ok(&["mesh", "grant", "work", "self", "--role", "control,target"]);
  let rev = owner.export("work", &id);
  owner.ok(&["mesh", "grant", "work", "self", "--role", "target,control"]);
  assert_eq!(owner.export("work", &id), rev);
  let key = owner.0.join("data/mesh/device.key");
  let private = fs::read_to_string(&key).unwrap();
  assert!(!rev.contains(&private));
  fs::remove_file(&key).unwrap();
  owner.fails(&["mesh", "identity"], "signing key");
  owner.fails(&["mesh", "remove", "work", &id], "signing key");
  assert!(!key.exists());
  assert_eq!(owner.export("work", &id), rev);
}
