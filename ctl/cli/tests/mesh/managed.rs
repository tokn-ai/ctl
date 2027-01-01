use std::fs;

use serde_json::Value;
use ssh_key::{Certificate, PrivateKey, private::Ed25519Keypair};

use super::{Profile, success};

struct Mesh {
  owner: Profile,
  laptop: Profile,
  server: Profile,
  router: Profile,
  laptop_id: String,
  router_id: String,
  server_id: String,
  pin: String,
}

impl Mesh {
  fn new() -> Self {
    let (owner, _) = Profile::machine("owner");
    let (server, server_id) = Profile::machine("prod");
    let (router, router_id) = Profile::machine("router");
    let (laptop, laptop_id) = Profile::machine("laptop");
    for p in [&owner, &laptop, &server, &router] {
      p.provision();
    }
    let pin = owner.create();
    owner.grant("work", &laptop, "control");
    owner.grant("work", &server, "target");
    owner.grant("work", &router, "approve,route,replicate");
    for (p, id) in [
      (&server, &server_id),
      (&router, &router_id),
      (&laptop, &laptop_id),
    ] {
      p.import(&owner.export("work", id), &pin);
    }
    router.pair(&server, &server_id);
    laptop.pair(&router, &router_id);
    Self {
      owner,
      laptop,
      server,
      router,
      laptop_id,
      router_id,
      server_id,
      pin,
    }
  }

  fn queue(&self) -> String {
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&[17; 32]));
    fs::write(
      self.laptop.0.join("login.pub"),
      key.public_key().to_openssh().unwrap(),
    )
    .unwrap();
    success(self.laptop.remote(
      &self.router,
      &[
        "mesh",
        "request",
        "prod",
        "--public-key",
        "login.pub",
        "--via",
        "router",
      ],
    ));
    self
      .router
      .ok(&["mesh", "requests"])
      .split_whitespace()
      .last()
      .unwrap()
      .to_owned()
  }

  fn approve(&self, fingerprint: &str) {
    success(self.router.remote(
      &self.server,
      &[
        "mesh",
        "approve",
        "prod",
        "--from",
        &self.laptop_id,
        "--fingerprint",
        fingerprint,
        "--hours",
        "1",
      ],
    ));
  }

  fn update(&self) {
    self
      .router
      .import(&self.owner.export("work", &self.router_id), &self.pin);
    success(
      self
        .router
        .remote(&self.server, &["mesh", "sync", "prod", "--push"]),
    );
  }
}

#[test]
fn signed_sync_enforces_direction_and_one_use_shell_tickets() {
  let mesh = Mesh::new();
  let laptop = &mesh.laptop;
  let server = &mesh.server;
  // Route, replicate and approve do not imply control.
  mesh.router.fails(&["mesh", "ssh", "prod"], "policy");
  server.fails(&["mesh", "ssh", "router"], "policy");
  let denied = laptop.remote(&mesh.router, &["mesh", "sync", "router", "--push"]);
  assert!(!denied.status.success());
  assert!(!server.list().to_string().contains("laptop"));
  laptop.ok(&["host", "create", "direct", "server.test"]);
  success(laptop.remote(
    server,
    &["mesh", "pair", "direct", "--expect", &mesh.server_id],
  ));
  success(laptop.remote(server, &["mesh", "ssh", "prod"]));
  let log = laptop.log();
  let last = log.lines().last().unwrap();
  assert!(last.contains("mesh enter --protocol 1.0.2"));
  let ticket = last.split_once("--ticket ").unwrap().1;
  server.fails(
    &[
      "mesh",
      "enter",
      "--protocol",
      "1.0.2",
      "--expect",
      &mesh.server_id,
      "--ticket",
      ticket,
    ],
    "policy",
  );
  let (other, _) = Profile::machine("other");
  other.provision();
  mesh.owner.grant("work", &other, "target");
  mesh.update();
  assert!(!laptop.list().to_string().contains("other"));
  success(laptop.remote(&mesh.router, &["mesh", "sync", "router"]));
  assert!(laptop.list().to_string().contains("other"));
  assert!(!server.list().to_string().contains("other"));
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  mesh.update();
  assert!(
    !laptop
      .remote(server, &["mesh", "ssh", "prod"])
      .status
      .success()
  );
  assert!(
    !laptop
      .remote(&mesh.router, &["mesh", "sync", "router"])
      .status
      .success()
  );
}

#[test]
fn scoped_key_approval_and_revocation_preserve_other_entries() {
  let mesh = Mesh::new();
  let original = b"# original foreign bytes \xff\r\n";
  let path = mesh.server.0.join(".ssh/authorized_keys");
  fs::write(&path, original).unwrap();
  let fingerprint = mesh.queue();
  mesh.approve(&fingerprint);
  let bytes = fs::read(&path).unwrap();
  let line = std::str::from_utf8(bytes.strip_prefix(original).unwrap()).unwrap();
  assert!(line.starts_with("expiry-time=\"") && line.contains("Z\" ssh-ed25519 "));
  assert!(line.contains(" ctl-mesh-v2:"));
  success(mesh.router.remote(
    &mesh.server,
    &[
      "mesh",
      "revoke",
      "prod",
      &mesh.laptop_id,
      "--fingerprint",
      &fingerprint,
    ],
  ));
  assert_eq!(fs::read(&path).unwrap(), original);
  mesh.queue();
  mesh.approve(&fingerprint);
  let (other, _) = Profile::machine("other");
  other.provision();
  mesh.owner.grant("work", &other, "control");
  mesh.update();
  assert_ne!(fs::read(&path).unwrap(), original);
  success(
    mesh
      .laptop
      .remote(&mesh.router, &["mesh", "sync", "router"]),
  );
  mesh.queue();
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  assert_ne!(fs::read(&path).unwrap(), original);
  mesh.update();
  assert_eq!(fs::read(&path).unwrap(), original);
  assert!(mesh.router.ok(&["mesh", "requests"]).contains("No pending"));
  assert!(
    !mesh
      .laptop
      .remote(
        &mesh.router,
        &[
          "mesh",
          "request",
          "prod",
          "--public-key",
          "login.pub",
          "--via",
          "router"
        ]
      )
      .status
      .success()
  );
}

#[test]
fn certificates_bind_to_a_revision_and_require_local_target_consent() {
  let mesh = Mesh::new();
  let path = mesh.server.0.join(".ssh/authorized_keys");
  let fingerprint = mesh.queue();
  let cert = mesh.router.ok(&[
    "mesh",
    "approve",
    "prod",
    "--from",
    &mesh.laptop_id,
    "--fingerprint",
    &fingerprint,
    "--certificate",
    "--hours",
    "2",
  ]);
  assert!(!path.exists());
  let cert = Certificate::from_openssh(cert.trim()).unwrap();
  let now = u64::try_from(time::OffsetDateTime::now_utc().unix_timestamp()).unwrap();
  assert!(cert.valid_after() <= now && (7100..=7200).contains(&(cert.valid_before() - now)));
  assert_eq!(cert.valid_principals().len(), 1);
  assert_eq!(cert.extensions().len(), 1);
  assert!(cert.extensions().contains_key("permit-pty"));
  mesh
    .server
    .fails(&["mesh", "trust-issuer", "work", &mesh.laptop_id], "policy");
  let trust = [
    "mesh",
    "trust-issuer",
    "work",
    &mesh.router_id,
    "--hours",
    "6",
  ];
  mesh.server.ok(&trust);
  let content = fs::read_to_string(&path).unwrap();
  assert!(content.contains(&format!(
    "cert-authority,principals=\"{}\"",
    cert.valid_principals()[0]
  )));
  let key = content
    .split_once(' ')
    .unwrap()
    .1
    .split_once(" ctl-mesh")
    .unwrap()
    .0;
  let key = ssh_key::PublicKey::from_openssh(key).unwrap();
  cert
    .validate_at(now, &[key.fingerprint(ssh_key::HashAlg::Sha256)])
    .unwrap();
  mesh
    .server
    .ok(&["mesh", "untrust-issuer", "work", &mesh.router_id]);
  assert_eq!(fs::read(&path).unwrap(), b"");
  mesh.server.ok(&trust);
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  mesh.update();
  assert_eq!(fs::read(&path).unwrap(), b"");
}

#[test]
fn editing_or_replaying_an_offline_request_cannot_reinstall_access() {
  let mesh = Mesh::new();
  let pin = mesh.queue();
  let request = mesh
    .laptop
    .ok(&["mesh", "request", "prod", "--public-key", "login.pub"]);
  let mut changed: Value = serde_json::from_str(&request).unwrap();
  changed["requester"]["name"] = "unrelated".into();
  let file = mesh.router.0.join("request");
  fs::write(&file, changed.to_string()).unwrap();
  let approve = [
    "mesh",
    "approve",
    "prod",
    "request",
    "--fingerprint",
    &pin,
    "--certificate",
  ];
  mesh.router.fails(&approve, "signature");
  fs::write(&file, &request).unwrap();
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  mesh.update();
  mesh.router.fails(&approve, "Stale");
}

#[test]
fn an_offline_target_that_skips_removal_never_reuses_the_previous_admission() {
  let mesh = Mesh::new();
  let key = mesh.queue();
  mesh.approve(&key);
  let keys = mesh.server.0.join(".ssh/authorized_keys");
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  mesh.owner.grant("work", &mesh.laptop, "control");
  assert!(fs::read_to_string(&keys).unwrap().contains(" ctl-mesh-v2:"));
  assert_eq!(
    mesh.router.groups()["groups"][0]["confirmed"],
    serde_json::json!([])
  );
  mesh.update();
  assert_eq!(fs::read(&keys).unwrap(), b"");
  assert_eq!(
    mesh.router.groups()["groups"][0]["confirmed"],
    serde_json::json!([mesh.server_id])
  );
  assert!(
    !mesh
      .router
      .export("work", &mesh.server_id)
      .contains("confirmed")
  );
  mesh.owner.grant("work", &mesh.laptop, "control,route");
  mesh
    .router
    .import(&mesh.owner.export("work", &mesh.router_id), &mesh.pin);
  assert_eq!(
    mesh.router.groups()["groups"][0]["confirmed"],
    serde_json::json!([])
  );
}

#[test]
fn route_permission_is_checked_before_using_a_host_hop() {
  let mesh = Mesh::new();
  let laptop = &mesh.laptop;
  let gateway: Value =
    serde_json::from_str(&laptop.ok(&["host", "create", "gateway", "hop.test", "--json"])).unwrap();
  success(laptop.remote(
    &mesh.router,
    &["mesh", "pair", "gateway", "--expect", &mesh.router_id],
  ));
  let hop = format!(
    "host:{}/{}",
    gateway["host_id"].as_str().unwrap(),
    gateway["preferred_method_id"].as_str().unwrap()
  );
  laptop.ok(&[
    "host",
    "create",
    "service",
    "service.test",
    "--gateway",
    &hop,
  ]);
  success(laptop.remote(
    &mesh.server,
    &["mesh", "pair", "service", "--expect", &mesh.server_id],
  ));
  assert!(laptop.log().contains("ProxyJump=hop.test"));
  mesh.owner.grant("work", &mesh.router, "approve,replicate");
  laptop.import(&mesh.owner.export("work", &mesh.laptop_id), &mesh.pin);
  let before = laptop.log();
  laptop.fails(&["mesh", "route", "prod"], "route role");
  assert!(
    !laptop
      .remote(&mesh.server, &["mesh", "ssh", "prod"])
      .status
      .success()
  );
  assert_eq!(laptop.log(), before);
}

#[test]
fn restricted_keys_and_edited_grants_are_never_silently_replaced() {
  let mesh = Mesh::new();
  let key = mesh.queue();
  let path = mesh.server.0.join(".ssh/authorized_keys");
  let restricted = format!(
    "restrict {}",
    fs::read_to_string(mesh.laptop.0.join("login.pub")).unwrap()
  );
  fs::write(&path, &restricted).unwrap();
  assert!(
    !mesh
      .router
      .remote(
        &mesh.server,
        &[
          "mesh",
          "approve",
          "prod",
          "--from",
          &mesh.laptop_id,
          "--fingerprint",
          &key
        ]
      )
      .status
      .success()
  );
  assert_eq!(fs::read_to_string(&path).unwrap(), restricted);
  fs::write(&path, b"").unwrap();
  mesh.approve(&key);
  let original = fs::read_to_string(&path).unwrap();
  mesh.owner.ok(&["mesh", "remove", "work", &mesh.laptop_id]);
  mesh
    .router
    .import(&mesh.owner.export("work", &mesh.router_id), &mesh.pin);
  for edited in [
    format!("no-pty,{original}").into_bytes(),
    [original.trim_end().as_bytes(), b" comment \xff\n"].concat(),
    original
      .replace(" ctl-mesh-v2:", "\tctl-mesh-v2:")
      .into_bytes(),
  ] {
    fs::write(&path, &edited).unwrap();
    let result = mesh
      .router
      .remote(&mesh.server, &["mesh", "sync", "prod", "--push"]);
    assert!(!result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("was edited"));
    assert_eq!(fs::read(&path).unwrap(), edited);
    assert_eq!(
      mesh.router.groups()["groups"][0]["confirmed"],
      serde_json::json!([])
    );
  }
  fs::write(&path, original).unwrap();
  mesh.update();
  assert_eq!(fs::read(&path).unwrap(), b"");
}
