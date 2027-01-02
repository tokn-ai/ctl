//! Two actual ctl processes, using disposable vault keys and loopback only.
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Output, Stdio};
use std::time::Duration;

use serde_json::json;

use super::{Profile, success};

fn owner() -> Profile {
  let p = Profile::fresh();
  p.ok(&[
    "mesh",
    "create",
    "home",
    "--name",
    "desk",
    "--recovery-key",
    "offline",
  ]);
  p
}

struct Invite {
  child: Option<Child>,
  ticket: String,
}

impl Drop for Invite {
  fn drop(&mut self) {
    if let Some(child) = &mut self.child {
      let _ = child.kill();
      child.wait().unwrap();
    }
  }
}

impl Invite {
  fn start(owner: &Profile, extra: &[&str]) -> Self {
    let mut command = owner.ctl(&["mesh", "invite", "--yes", "--bind", "127.0.0.1"]);
    if !extra.contains(&"--ttl") {
      command.args(["--ttl", "20"]);
    }
    let child = command
      .args(extra)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()
      .unwrap();
    let mut invitation = Self {
      child: Some(child),
      ticket: String::new(),
    };
    let output = invitation.child.as_mut().unwrap().stdout.as_mut().unwrap();
    BufReader::new(output)
      .read_line(&mut invitation.ticket)
      .unwrap();
    assert!(
      !invitation.ticket.is_empty(),
      "invite did not start: {:?}",
      invitation.wait(false)
    );
    assert!(invitation.ticket.starts_with("ctl-mesh/1.0.4/127.0.0.1:"));
    invitation
  }

  fn address(&self) -> SocketAddr {
    self.ticket.split('/').nth(2).unwrap().parse().unwrap()
  }

  fn digits(&self) -> &str {
    self.ticket.trim_end().rsplit_once('/').unwrap().1
  }

  fn wait(mut self, ok: bool) -> String {
    let output = self.child.take().unwrap().wait_with_output().unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.success(), ok, "{errors}");
    assert_eq!(output.stdout, [] as [u8; 0]);
    if !self.ticket.is_empty() {
      assert!(!errors.contains(self.digits()));
    }
    errors
  }
}

fn join(profile: &Profile, code: &str, args: &[&str]) -> Output {
  let mut child = profile
    .ctl(&["mesh", "join", "--yes", "--code-stdin"])
    .args(args)
    .env("CTL_DEVICE_NAME", "laptop")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  child
    .stdin
    .take()
    .unwrap()
    .write_all(code.as_bytes())
    .unwrap();
  child.wait_with_output().unwrap()
}

fn failed(output: &Output, expected: &str) {
  assert!(!output.status.success());
  let message = String::from_utf8_lossy(&output.stderr);
  assert!(message.contains(expected), "{message}");
}

#[test]
fn private_invitation_enrolls_only_the_named_group_and_never_copies_routes() {
  let desk = owner();
  let laptop = Profile::fresh();
  // Enrollment must work without opening the host catalog for writing,
  // even on a share that cannot supply a catalog lock.
  let catalog = json!({
    "revision": "test",
    "document": {"schema_version": 1, "ssh_gateways": [], "hosts": [{
      "host_id": "private", "name": "Private", "preferred_method_id": "ssh",
      "connection_methods": [{"method_id": "ssh", "name": "SSH", "target": {
        "kind": "ssh", "destination": "private.test", "user": "private-user", "port": 2200
      }}]
    }]}
  })
  .to_string();
  fs::write(desk.0.join("hosts.json"), &catalog).unwrap();
  desk.ok(&["mesh", "grant", "work", "self", "--role", "control"]);
  let work = Profile::fresh();
  work.init("unrelated");
  desk.grant("work", &work, "target");
  desk.fails(
    &["mesh", "invite", "--yes", "--bind", "127.0.0.1"],
    "--group",
  );
  let settings = [
    "--group",
    "home",
    "--role",
    "control,replicate",
    "--tag",
    "workstation,linux",
  ];
  let invite = Invite::start(&desk, &settings);
  let address = invite.address();
  let ticket = invite.ticket.clone();
  let output = success(join(&laptop, &ticket, &[]));
  assert!(output.contains("Joined home as laptop"));
  assert!(invite.wait(true).contains("Delivery confirmed"));
  let status = desk.status();
  let group = status["groups"]
    .as_array()
    .unwrap()
    .iter()
    .find(|g| g["group"] == "home")
    .unwrap();
  let member = &group["members"][1];
  assert_eq!(member["status"], "unbound");
  assert_eq!(member["delivery"], "confirmed");
  assert_eq!(member["roles"], json!(["control", "replicate"]));
  assert_eq!(member["tags"], json!(["linux", "workstation"]));
  let target = laptop.status();
  assert_eq!(target["groups"].as_array().unwrap().len(), 1);
  assert_eq!(target["local"]["machine_id"], member["machine_id"]);
  assert_eq!(target["groups"][0]["revision"], 2);
  let stored = fs::read_to_string(laptop.0.join("data/mesh/state.json")).unwrap();
  for private in [
    "127.0.0.1",
    "private.test",
    "unrelated",
    "offline",
    "fixture:",
    "method_ids",
    ticket.trim(),
  ] {
    assert!(!stored.contains(private));
  }
  assert!(!laptop.0.join("hosts.json").exists());
  assert_eq!(
    fs::read_to_string(desk.0.join("hosts.json")).unwrap(),
    catalog
  );
  assert!(!laptop.0.join(".ssh").exists());
  assert!(TcpStream::connect_timeout(&address, Duration::from_millis(250)).is_err());
  laptop.fails(
    &["mesh", "invite", "--yes", "--bind", "127.0.0.1"],
    "policy",
  );
  let again = Invite::start(&desk, &settings);
  success(join(&laptop, &again.ticket, &[]));
  again.wait(true);
  assert_eq!(desk.status(), status);
  assert_eq!(laptop.status(), target);
}

#[test]
fn an_unpaired_controller_can_refresh_its_view_without_granting_another_revision() {
  let desk = owner();
  let laptop = Profile::fresh();
  let server = Profile::fresh();
  let first = Invite::start(&desk, &["--role", "control"]);
  success(join(&laptop, &first.ticket, &[]));
  first.wait(true);
  let before = laptop.status();
  let second = Invite::start(&desk, &[]);
  let message = success(join(&server, &second.ticket, &["--name", "prod"]));
  assert!(!message.contains("mesh pair"));
  assert!(second.wait(true).contains("unpaired members"));
  assert_eq!(laptop.status(), before);
  let refresh = Invite::start(&desk, &["--role", "control"]);
  success(join(&laptop, &refresh.ticket, &[]));
  assert!(!refresh.wait(true).contains("unpaired members"));
  let updated = laptop.status();
  assert_eq!(updated["local"], before["local"]);
  assert_eq!(updated["groups"][0]["revision"], 3);
  assert_eq!(desk.status()["groups"][0]["revision"], 3);
  assert!(
    updated["groups"][0]["members"]
      .as_array()
      .unwrap()
      .iter()
      .any(|m| {
        m["name"] == "prod" && m["roles"] == json!(["target"]) && m["status"] == "unbound"
      })
  );
}

#[test]
fn wrong_code_reveals_no_identity_then_typed_code_and_pins_work() {
  let desk = owner();
  let laptop = Profile::fresh();
  let id = laptop.init("already-named");
  let fingerprint = laptop.card(&desk);
  let mesh = desk.groups()["fingerprint"].as_str().unwrap().to_owned();
  let before = desk.status();
  let invite = Invite::start(&desk, &["--fingerprint", &fingerprint, "--qr"]);
  let at = invite.address().to_string();
  let digits = invite.digits().replace('-', "");
  assert_eq!(digits.len(), 12);
  let mut wrong = digits.clone();
  wrong.replace_range(..1, if digits.starts_with('1') { "2" } else { "1" });
  let error = join(&laptop, &wrong, &["--at", &at]);
  failed(&error, "authentication failed");
  let message = String::from_utf8_lossy(&error.stderr);
  for private in [&digits, &wrong, &fingerprint, &mesh, "desk", "home"] {
    assert!(!message.contains(private));
  }
  assert_eq!(desk.status(), before);
  success(join(&laptop, &digits, &["--at", &at, "--trust", &mesh]));
  let notes = invite.wait(true);
  assert!(notes.contains('█'));
  assert_eq!(laptop.status()["local"]["machine_id"], id);
  assert_eq!(
    desk.status()["groups"][0]["members"][1]["name"],
    "already-named"
  );
}

#[test]
fn code_is_consumed_on_rejection_and_a_foreign_owner_cannot_replace_trust() {
  let desk = owner();
  let laptop = Profile::fresh();
  let before = desk.status();
  let first = Invite::start(&desk, &[]);
  failed(
    &join(&laptop, &first.ticket, &["--trust", "SHA256:wrong"]),
    "signature",
  );
  first.wait(false);
  let second = Invite::start(&desk, &["--fingerprint", "SHA256:wrong"]);
  assert!(!join(&laptop, &second.ticket, &[]).status.success());
  assert!(second.wait(false).contains("signature"));
  assert_eq!(desk.status(), before);
  assert!(!laptop.0.join("data/mesh/state.json").exists());

  let good = Invite::start(&desk, &[]);
  success(join(&laptop, &good.ticket, &[]));
  good.wait(true);
  let existing = laptop.groups();
  let stranger = owner();
  let other = Invite::start(&stranger, &[]);
  failed(
    &join(&laptop, &other.ticket, &[]),
    "different mesh authority",
  );
  other.wait(false);
  assert_eq!(laptop.groups(), existing);
  assert_eq!(stranger.status()["groups"][0]["revision"], 1);
  let conflict = Invite::start(&desk, &["--role", "approve"]);
  assert!(!join(&laptop, &conflict.ticket, &[]).status.success());
  assert!(conflict.wait(false).contains("different settings"));
  assert_eq!(laptop.groups(), existing);
  assert_eq!(desk.status()["groups"][0]["revision"], 2);
}

#[test]
fn a_fresh_invite_recovers_a_failed_target_save_without_a_new_id_or_revision() {
  let desk = owner();
  let laptop = Profile::fresh();
  let mut file = ctl_core::private_fs::options();
  #[cfg(windows)]
  {
    use std::os::windows::fs::OpenOptionsExt as _;
    file.share_mode(0);
  }
  let lock = file
    .read(true)
    .write(true)
    .create_new(true)
    .open(laptop.0.join("data/mesh/state.lock"))
    .unwrap();
  #[cfg(unix)]
  lock.try_lock().unwrap();
  let invite = Invite::start(&desk, &[]);
  failed(&join(&laptop, &invite.ticket, &[]), "busy");
  assert!(invite.wait(false).contains("Delivery unconfirmed"));
  assert!(!laptop.0.join("data/mesh/state.json").exists());
  let before = desk.status();
  let pending = &before["groups"][0]["members"][1];
  assert_eq!(pending["delivery"], "unconfirmed");
  drop(lock);

  // A different account choosing the same name cannot take over the pending ID.
  let wrong = Profile::fresh();
  let different = Invite::start(&desk, &[]);
  failed(&join(&wrong, &different.ticket, &[]), "another name");
  different.wait(false);
  assert_eq!(desk.status(), before);
  assert!(!wrong.0.join("data/mesh/state.json").exists());
  let retry = Invite::start(&desk, &[]);
  success(join(&laptop, &retry.ticket, &[]));
  retry.wait(true);
  assert_eq!(
    laptop.status()["local"]["machine_id"],
    pending["machine_id"]
  );
  let after = desk.status();
  assert_eq!(
    after["groups"][0]["revision"],
    before["groups"][0]["revision"]
  );
  assert_eq!(after["groups"][0]["members"][1]["delivery"], "confirmed");
}

#[test]
fn a_local_policy_change_while_waiting_cannot_be_overwritten_by_the_joiner() {
  let desk = owner();
  let laptop = Profile::fresh();
  let invite = Invite::start(&desk, &[]);
  desk.ok(&["mesh", "grant", "home", "self", "--role", "replicate"]);
  let before = desk.groups();
  assert!(!join(&laptop, &invite.ticket, &[]).status.success());
  assert!(invite.wait(false).contains("changed or are busy"));
  assert!(!laptop.0.join("data/mesh/state.json").exists());
  assert_eq!(desk.groups(), before);
}

#[test]
fn lifetime_and_attempt_limit_apply_even_when_a_connection_stalls() {
  let desk = owner();
  let before = desk.status();
  let invite = Invite::start(&desk, &["--ttl", "2"]);
  let mut stalled = TcpStream::connect(invite.address()).unwrap();
  stalled.write_all(b"ctl_").unwrap();
  assert!(invite.wait(false).contains("expired"));
  drop(stalled);
  let invite = Invite::start(&desk, &[]);
  for _ in 0..3 {
    let mut socket = TcpStream::connect(invite.address()).unwrap();
    socket.write_all(b"An incompatible greeting\n").unwrap();
  }
  assert!(invite.wait(false).contains("Three connections failed"));
  assert_eq!(desk.status(), before);
}

#[test]
fn invalid_invites_and_ineligible_profiles_fail_before_opt_in() {
  let desk = owner();
  desk.fails(&["mesh", "invite"], "--yes");
  desk.fails(&["mesh", "invite", "--yes"], "--bind");
  for ip in ["0.0.0.0", "::", "255.255.255.255", "ff02::1"] {
    desk.fails(&["mesh", "invite", "--yes", "--bind", ip], "unicast");
  }
  desk.fails(&["mesh", "invite", "--tag", "bad tag"], "short tags");
  desk.fails(&["mesh", "join"], "owns a signed mesh");
  let new = Profile::new();
  new.fails(&["mesh", "join"], "--yes");
  new.fails(&["mesh", "join", "--yes"], "--code-stdin");
  new.fails(&["mesh", "join", "-H", "prod"], "Omit --host");
  let malformed = [
    "ctl-mesh/1.0.3/127.0.0.1:2222/1111-2222-3333".to_owned(),
    "ctl-mesh/1.0.4/0.0.0.0:2222/1111-2222-3333".to_owned(),
    "ctl-mesh/1.0.4/127.0.0.1:0/1111-2222-3333".to_owned(),
    "ctl-mesh/1.0.4/example.test:1/1111-2222-3333".to_owned(),
    "1111-2222-3333".to_owned(),
    "a".repeat(256),
  ];
  for text in malformed {
    let rejected = join(&new, &text, &[]);
    assert!(!rejected.status.success());
    assert!(!String::from_utf8_lossy(&rejected.stderr).contains(&text));
  }
  failed(
    &join(
      &new,
      "ctl-mesh/1.0.4/127.0.0.1:1234/1111-2222-3333",
      &["--at", "127.0.0.1:9999"],
    ),
    "differs",
  );
  assert!(!new.0.join("data").exists());
  let legacy = Profile::new();
  legacy.init("legacy");
  new.init("new");
  fs::write(legacy.0.join("directory"), new.ok(&["mesh", "export"])).unwrap();
  legacy.ok(&["mesh", "import", "directory"]);
  legacy.fails(&["mesh", "join"], "unsigned peers");
  new.ok(&["mesh", "disable"]);
  new.fails(&["mesh", "join"], "disabled");
}
