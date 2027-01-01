use std::fs;

use serde_json::{Value, json};

use super::{Profile, success};

impl Profile {
  // Fixture vault references support a profile which has never run mesh init.
  pub(super) fn fresh() -> Self {
    let profile = Self::new();
    for dir in ["data", "data/mesh"] {
      ctl_core::private_fs::create_directory(&profile.0.join(dir)).unwrap();
    }
    profile.provision();
    profile
  }

  pub(super) fn status(&self) -> Value {
    serde_json::from_str(&self.ok(&["mesh", "status", "--no-probe", "--json"])).unwrap()
  }
}

#[test]
fn create_starts_a_named_mesh_using_the_local_device_without_an_unsigned_step() {
  let owner = Profile::fresh();
  let state = owner.0.join("data/mesh/state.json");
  owner.fails(
    &["mesh", "create", "home", "--name", "desk"],
    "--recovery-key",
  );
  owner.fails(
    &["mesh", "create", "bad name", "--recovery-key", "recovery"],
    "group name",
  );
  assert!(!state.exists() && !owner.0.join("recovery").exists());
  let create = ["mesh", "create", "home", "--recovery-key", "recovery"];
  fs::write(owner.0.join("recovery"), b"existing").unwrap();
  owner.fails(&[&create[..], &["--name", "desktop"]].concat(), "Mesh I/O");
  assert_eq!(fs::read(owner.0.join("recovery")).unwrap(), b"existing");
  assert!(!state.exists());
  fs::remove_file(owner.0.join("recovery")).unwrap();
  let result = success(
    owner
      .ctl(&create)
      .env("CTL_DEVICE_NAME", "desktop")
      .output()
      .unwrap(),
  );
  assert!(result.contains("home") && result.contains("desktop"));
  let status = owner.status();
  let group = &status["groups"][0];
  assert_eq!(group["group"], "home");
  assert_eq!(group["revision"], 1);
  let member = &group["members"][0];
  assert_eq!(member["name"], "desktop");
  assert_eq!(member["status"], "local");
  assert_eq!(member["roles"], json!(["owner", "control", "approve"]));
  assert_eq!(member["machine_id"], owner.list()["local"]["machine_id"]);
  let saved = fs::read(&state).unwrap();
  owner.fails(
    &["mesh", "create", "second", "--recovery-key", "next"],
    "already belongs",
  );
  assert!(!owner.0.join("next").exists());
  assert_eq!(fs::read(state).unwrap(), saved);
  owner.fails(
    &["mesh", "status", "--group", "other"],
    "Unknown mesh group",
  );
  owner.fails(&["mesh", "add", "prod"], "--yes");
  owner.fails(
    &["mesh", "add", "prod", "--yes", "-H", "other"],
    "Omit --host",
  );
}

#[test]
fn only_automatic_names_fall_back_when_the_device_label_is_not_a_mesh_name() {
  let create = ["mesh", "create", "home", "--recovery-key", "offline"];
  for label in [
    "",
    "Taylor’s MacBook",
    "00000000-0000-4000-8000-000000000001",
    &"a".repeat(65),
  ] {
    let owner = Profile::fresh();
    owner.fails(&[&create[..], &["--name", label]].concat(), "machine name");
    assert!(!owner.0.join("offline").exists());
    success(
      owner
        .ctl(&create)
        .env("CTL_DEVICE_NAME", label)
        .output()
        .unwrap(),
    );
    assert_eq!(owner.status()["local"]["name"], "owner");
  }
}

#[test]
fn create_preserves_an_existing_machine_and_requires_explicit_legacy_replacement() {
  let owner = Profile::fresh();
  let peer = Profile::new();
  let id = owner.init("desk");
  peer.init("other");
  fs::write(owner.0.join("old"), peer.ok(&["mesh", "export"])).unwrap();
  owner.ok(&["mesh", "import", "old"]);
  let before = owner.list();
  let create = ["mesh", "create", "home", "--recovery-key", "offline"];
  owner.fails(&create, "--replace-unsigned");
  owner.fails(&[&create[..], &["--name", "new"]].concat(), "rename");
  assert!(!owner.0.join("offline").exists());
  assert_eq!(owner.list(), before);
  owner.ok(&[&create[..], &["--replace-unsigned", "--role", "replicate"]].concat());
  assert_eq!(owner.list()["local"]["machine_id"], id);
  assert_eq!(owner.list()["peers"], json!([]));
  assert_eq!(
    owner.status()["groups"][0]["members"][0]["roles"],
    json!(["owner", "replicate"])
  );
}

#[test]
fn names_are_scoped_to_the_signed_group_and_never_guess_between_duplicates() {
  let owner = Profile::fresh();
  owner.ok(&[
    "mesh",
    "create",
    "home",
    "--name",
    "desk",
    "--recovery-key",
    "offline",
  ]);
  let a = Profile::fresh();
  let b = Profile::fresh();
  let id = a.init("prod");
  b.init("prod");
  owner.grant("home", &a, "target");
  owner.grant("work", &b, "target");
  assert_eq!(owner.export("home", "prod"), owner.export("home", &id));
  owner.fails(&["mesh", "remove", "prod"], "--group");
  owner.grant("home", &b, "target");
  let before = owner.groups();
  owner.fails(&["mesh", "remove", "home", "prod"], "Ambiguous");
  owner.fails(
    &["mesh", "export", "--group", "home", "--for", "prod"],
    "Ambiguous",
  );
  assert_eq!(owner.groups(), before);
  owner.ok(&["mesh", "remove", "prod", "--group", "work"]);
  owner.ok(&["mesh", "remove", "home", &id]);
  owner.ok(&["mesh", "remove", "home", "prod"]);
  let status: Value =
    serde_json::from_str(&owner.ok(&["mesh", "status", "--no-probe", "--group", "home", "--json"]))
      .unwrap();
  assert_eq!(status["groups"].as_array().unwrap().len(), 1);
  assert_eq!(status["groups"][0]["members"].as_array().unwrap().len(), 1);
}
