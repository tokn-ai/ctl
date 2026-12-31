use std::fs;

use ctl_ipc::{VpnProvider, VpnSettings, VpnState};
use serde_json::json;
use zeroize::Zeroizing;

use super::models::VpnConnectionInput;
use super::*;

struct Fixture(PathBuf);

impl Fixture {
  fn new() -> Self {
    let root = std::env::temp_dir().join(format!("ctmux-vpns-{}", uuid::Uuid::new_v4()));
    ctl_core::private_fs::create_directory(&root).unwrap();
    ctl_core::vpn_vault::fixture_key(&root.join("vpns.json")).unwrap();
    Self(root)
  }

  fn repository(&self) -> Repository {
    Repository::new(self.0.join("vpns.json"), self.0.join("hosts.json"))
  }

  fn seed_openconnect(&self, password: &str) -> VpnConnectionsSnapshot {
    let connection = VpnConnection {
      connection_id: "connection-one".into(),
      name: "Work VPN".into(),
      settings: VpnSettings::Openconnect {
        url: "https://vpn.example.test/group".into(),
        username: "test-user".into(),
        password: Zeroizing::new(password.to_owned()),
        auth_method: None,
        target_ip: None,
      },
    };
    ctl_client::hosts::vpn_profiles::create(&self.0.join("vpns.json"), &connection).unwrap();
    self.repository().load().unwrap()
  }

  fn document(&self) -> serde_json::Value {
    let encoded: serde_json::Value = serde_json::from_slice(&self.bytes()).unwrap();
    assert_eq!(encoded["schema_version"], 3);
    assert!(encoded.get("connections").is_none());
    let document = ctl_client::hosts::vpn_profiles::load(&self.0.join("vpns.json")).unwrap();
    serde_json::to_value(document).unwrap()
  }

  fn bytes(&self) -> Vec<u8> {
    fs::read(self.0.join("vpns.json")).unwrap()
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

fn input(password: Option<&str>) -> VpnConnectionInput {
  VpnConnectionInput {
    connection_id: Some("connection-one".into()),
    name: "Work VPN".into(),
    settings: VpnSettingsInput::Openconnect {
      url: "https://vpn.example.test/group".into(),
      username: "test-user".into(),
      password: password.map(|password| Zeroizing::new(password.to_owned())),
      auth_method: None,
      target_ip: None,
    },
  }
}

fn password(connection: &VpnConnection) -> &str {
  match &connection.settings {
    VpnSettings::Openconnect { password, .. } => password,
    VpnSettings::Tailscale { .. } | VpnSettings::Openvpn { .. } => {
      panic!("expected OpenConnect password")
    }
  }
}

fn save_request(revision: Option<String>, password: Option<&str>) -> SaveVpnConnectionRequest {
  SaveVpnConnectionRequest {
    expected_revision: revision,
    connection: input(password),
  }
}

fn new_request(password: Option<&str>) -> SaveVpnConnectionRequest {
  let mut request = save_request(None, password);
  request.connection.connection_id = None;
  request
}

fn enrolled_tailnet() -> VpnConnection {
  VpnConnection {
    connection_id: "connection-one".into(),
    name: "Tailnet".into(),
    settings: VpnSettings::Tailscale {
      hostname: Some("ctmux-test".into()),
      accept_routes: true,
    },
  }
}

#[tokio::test]
async fn offline_create_allocates_new_ids_and_edits_always_verify_the_runtime() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let mut revision = None;
  for connection in [
    json!({
      "provider": "openconnect", "connection_id": null, "name": "Work VPN",
      "url": "https://vpn.example.test", "username": "test-user", "password": "test-secret",
    }),
    json!({
      "provider": "openvpn", "connection_id": null, "name": "OpenVPN",
      "config": "client\ndev tun\nremote vpn.example.test 1194\n<ca>\ncertificate-fixture\n</ca>\n",
    }),
  ] {
    let request = serde_json::from_value(json!({
      "expected_revision": revision, "connection": connection,
    }))
    .unwrap();
    let saved = save_with_inventory(repository.clone(), request, || async {
      panic!("offline creation must not query the daemon")
    })
    .await
    .unwrap();
    let id = &saved.connections.last().unwrap().connection_id;
    assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 4);
    revision = saved.revision;
  }
  let saved = repository.load().unwrap();
  assert_eq!(saved.connections.len(), 2);
  let id = &saved.connections[0].connection_id;
  assert_ne!(id, &saved.connections[1].connection_id);
  let before = fixture.bytes();
  for (supplied, expected) in [
    (id.as_str(), "vpn_discovery_incomplete"),
    ("caller-supplied-id", "vpn_connection_not_found"),
  ] {
    let mut request = save_request(revision.clone(), Some("changed-test-secret"));
    request.connection.connection_id = Some(supplied.into());
    let error = save_with_inventory(repository.clone(), request, || async {
      Ok(VpnSnapshot {
        supports_multiple: false,
        ..VpnSnapshot::default()
      })
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, expected);
    assert_eq!(fixture.bytes(), before);
  }
}

#[test]
fn offline_create_respects_revisions_names_and_tailscale_enrollment() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  let before = fixture.bytes();
  let mut stale = save_request(None, Some("another-password"));
  stale.connection.connection_id = None;
  assert_eq!(
    repository.create(stale).unwrap_err().code,
    "vpn_connections_conflict"
  );
  let mut duplicate = save_request(saved.revision.clone(), Some("another-password"));
  duplicate.connection.connection_id = None;
  assert_eq!(
    repository.create(duplicate).unwrap_err().code,
    "vpn_duplicate_name"
  );
  let mut tailscale = save_request(saved.revision, None);
  tailscale.connection.connection_id = None;
  tailscale.connection.settings = VpnSettingsInput::Tailscale {
    hostname: None,
    accept_routes: false,
  };
  let enrolled = VpnConnection {
    connection_id: "new-tailnet".into(),
    name: "Work VPN".into(),
    settings: VpnSettings::Tailscale {
      hostname: None,
      accept_routes: false,
    },
  };
  assert_eq!(
    repository
      .save_enrollment(tailscale.expected_revision.as_deref(), enrolled)
      .unwrap_err()
      .code,
    "vpn_duplicate_name"
  );
  assert_eq!(
    repository.create(tailscale).unwrap_err().code,
    "vpn_sign_in_required"
  );
  assert_eq!(fixture.bytes(), before);
}

#[test]
fn custom_profiles_share_cli_storage_and_protect_hosts_in_the_workspace() {
  use ctl_client::hosts::vpn_profiles;

  let fixture = Fixture::new();
  let path = fixture.0.join("private").join("custom.json");
  ctl_core::private_fs::create_directory(path.parent().unwrap()).unwrap();
  ctl_core::vpn_vault::fixture_key(&path).unwrap();
  let hosts = fixture.0.join("hosts.json");
  let repository = Repository::new(path.clone(), hosts.clone());
  let saved = repository.create(new_request(Some("test-secret"))).unwrap();
  let profiles = vpn_profiles::load(&path).unwrap();
  assert_eq!(password(&profiles.connections[0]), "test-secret");
  let another = VpnConnection {
    connection_id: "tailnet".into(),
    name: "Tailnet".into(),
    settings: VpnSettings::Tailscale {
      hostname: None,
      accept_routes: false,
    },
  };
  vpn_profiles::create(&path, &another).unwrap();
  let updated = repository.load().unwrap();
  assert_ne!(saved.revision, updated.revision);
  assert!(repository.connection("tailnet").unwrap() == another);
  assert!(!fixture.0.join("vpns.json").exists());
  fs::write(&hosts, json!({
    "revision": "test",
    "document": {
      "schema_version": 1, "ssh_gateways": [],
      "hosts": [{
        "host_id": "builder", "name": "Builder", "preferred_method_id": "ssh",
        "connection_methods": [{
          "method_id": "ssh", "name": "Private SSH",
          "target": { "kind": "ssh", "destination": "builder.example.test", "vpn_connection_id": saved.connections[0].connection_id }
        }]
      }]
    }
  }).to_string()).unwrap();
  let error = repository
    .delete(
      &DeleteVpnConnectionRequest {
        expected_revision: updated.revision.clone(),
        connection_id: saved.connections[0].connection_id.clone(),
      },
      &VpnSnapshot::default(),
    )
    .unwrap_err();
  assert_eq!(error.code, "vpn_connection_in_use");
  assert!(error.message.contains("Builder") && error.message.contains("Private SSH"));
  assert_eq!(repository.load().unwrap(), updated);
}

#[test]
fn round_trip_returns_summaries_and_an_opaque_revision() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let empty = repository.load().unwrap();
  assert_eq!(empty.revision, None);
  assert_eq!(
    empty.connections,
    Vec::<models::VpnConnectionSummary>::new()
  );
  let password = "test '$literal' #password";
  let saved = repository.create(new_request(Some(password))).unwrap();
  assert_eq!(repository.load().unwrap(), saved);
  assert!(matches!(
    saved.connections[0].settings,
    models::VpnSettingsSummary::Openconnect {
      has_password: true,
      ..
    }
  ));
  let revision = saved.revision.as_ref().unwrap();
  assert!(revision.starts_with("sha256:"));
  assert_eq!(revision.len(), 71);
  let response = serde_json::to_value(&saved).unwrap();
  assert!(response["connections"][0].get("password").is_none());
  assert!(!serde_json::to_string(&saved).unwrap().contains(password));
  let stored = fixture.document();
  assert_eq!(stored["schema_version"], 2);
  assert_eq!(stored["connections"][0]["provider"], "openconnect");
  assert_eq!(stored["connections"][0]["password"], password);
  assert!(
    !String::from_utf8(fixture.bytes())
      .unwrap()
      .contains(password)
  );
  assert!(stored.get("revision").is_none());
  for field in ["endpoint", "running", "state", "container_name"] {
    assert!(stored["connections"][0].get(field).is_none());
  }
}

#[test]
fn openvpn_import_keeps_configuration_and_credentials_out_of_summaries() {
  const CONFIG: &str =
    "client\ndev tun\nremote vpn.example.test 1194\n<ca>\ncertificate-fixture\n</ca>\n";
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let request =
    |id: Option<&str>, expected_revision, config, replace_credentials, username, password| {
      serde_json::from_value::<SaveVpnConnectionRequest>(json!({
        "expected_revision": expected_revision,
        "connection": {
          "connection_id": id, "name": "OpenVPN fixture",
          "provider": "openvpn", "config": config, "replace_credentials": replace_credentials,
          "username": username, "password": password,
        }
      }))
      .unwrap()
    };
  let missing = repository
    .create(request(None, None, None, false, None, None))
    .unwrap_err();
  assert_eq!(missing.code, "vpn_connections_invalid");
  let saved = repository
    .create(request(
      None,
      None,
      Some(CONFIG),
      true,
      Some("account-fixture"),
      Some("password-fixture"),
    ))
    .unwrap();
  let id = &saved.connections[0].connection_id;
  let edited = repository
    .save(request(Some(id), saved.revision, None, false, None, None))
    .unwrap();
  let summary = serde_json::to_value(&edited).unwrap();
  assert_eq!(
    summary["connections"][0],
    json!({"connection_id": id, "name": "OpenVPN fixture", "provider": "openvpn",
      "has_credentials": true, "credential_mode": "optional"}),
  );
  let connection = repository.connection(id).unwrap();
  let VpnSettings::Openvpn {
    config,
    username,
    password,
  } = connection.settings
  else {
    panic!("expected OpenVPN profile");
  };
  assert_eq!(&*config, CONFIG);
  let stored = String::from_utf8(fixture.bytes()).unwrap();
  assert!(!stored.contains("password-fixture") && !stored.contains("remote "));
  assert_eq!(username.as_deref(), Some("account-fixture"));
  assert_eq!(
    password.as_ref().map(|secret| secret.as_str()),
    Some("password-fixture")
  );
  let removed = repository
    .save(request(Some(id), edited.revision, None, true, None, None))
    .unwrap();
  assert!(matches!(
    removed.connections[0].settings,
    models::VpnSettingsSummary::Openvpn {
      has_credentials: false,
      ..
    },
  ));
  assert!(
    !String::from_utf8(fixture.bytes())
      .unwrap()
      .contains("password-fixture")
  );
}

#[test]
fn reopening_openvpn_preserves_the_login_mode_without_returning_secrets() {
  for (directive, mode, separate) in [
    ("auth-user-pass\n", "required", true),
    (
      "<auth-user-pass>\nfixture-user\nfixture-password\n</auth-user-pass>\n",
      "inline",
      false,
    ),
  ] {
    let fixture = Fixture::new();
    let config = format!(
      "client\ndev tun\nremote vpn.example.test\n<ca>\ncertificate-fixture\n</ca>\n{directive}"
    );
    let request = serde_json::from_value(json!({
      "connection": {
        "name": "Lab", "provider": "openvpn", "config": config,
        "username": separate.then_some("fixture-user"),
        "password": separate.then_some("fixture-password"),
      }
    }))
    .unwrap();
    let saved = fixture.repository().create(request).unwrap();
    let reopened = fixture.repository().load().unwrap();
    assert_eq!(saved, reopened);
    assert_eq!(
      serde_json::to_value(&reopened.connections[0]).unwrap(),
      json!({
        "connection_id": saved.connections[0].connection_id,
        "provider": "openvpn", "name": "Lab", "credential_mode": mode, "has_credentials": separate,
      })
    );
  }
}

#[tokio::test]
async fn openvpn_file_validation_only_returns_credential_mode_or_a_safe_diagnostic() {
  let config = "client\ndev tun\nremote vpn.example.test\n<ca>\ncertificate-fixture\n</ca>\n";
  for (suffix, mode) in [
    ("", "optional"),
    ("auth-user-pass\n", "required"),
    (
      "<auth-user-pass>\nfixture-user\nfixture-password\n</auth-user-pass>\n",
      "inline",
    ),
  ] {
    let input = Zeroizing::new(format!("{config}{suffix}"));
    let result = validate_openvpn_profile(input).await.unwrap();
    assert_eq!(
      serde_json::to_value(result).unwrap(),
      json!({ "credentials": mode })
    );
  }
  let malformed = Zeroizing::new(format!("{config}auth-user-pass private-file-name\n"));
  let error = validate_openvpn_profile(malformed).await.unwrap_err();
  assert_eq!(error.code, "vpn_connections_invalid");
  assert!(error.message.contains("line 7"));
  assert!(!error.message.contains("private-file-name"));
  assert!(!error.message.contains("certificate-fixture"));
}

#[test]
fn null_password_preserves_edits_and_new_connections_require_a_password() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  assert_eq!(
    repository.create(new_request(None)).unwrap_err().code,
    "vpn_connections_invalid"
  );
  let saved = fixture.seed_openconnect("original-test-secret");
  let mut edit = save_request(saved.revision, None);
  edit.connection.name = "Renamed VPN".into();
  let edited = repository.save(edit).unwrap();
  assert_eq!(edited.connections[0].name, "Renamed VPN");
  assert_eq!(
    password(&repository.connection("connection-one").unwrap()),
    "original-test-secret"
  );
  let changed = repository
    .save(save_request(
      edited.revision,
      Some("replacement-test-secret"),
    ))
    .unwrap();
  assert_eq!(
    password(&repository.connection("connection-one").unwrap()),
    "replacement-test-secret"
  );
  assert!(
    repository
      .save(save_request(changed.revision, Some("")))
      .is_err()
  );
}

#[test]
fn external_edits_and_stale_deletes_do_not_overwrite_the_file() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  let mut bytes = fixture.bytes();
  bytes.push(b'\n');
  fs::write(fixture.0.join("vpns.json"), &bytes).unwrap();
  assert_eq!(
    repository
      .save(save_request(saved.revision.clone(), None))
      .unwrap_err()
      .code,
    "vpn_connections_conflict"
  );
  assert_eq!(
    repository
      .delete(
        &DeleteVpnConnectionRequest {
          expected_revision: saved.revision,
          connection_id: "connection-one".into(),
        },
        &VpnSnapshot::default()
      )
      .unwrap_err()
      .code,
    "vpn_connections_conflict"
  );
  assert_eq!(fixture.bytes(), bytes);
}

#[test]
fn deleting_an_active_connection_is_rejected_for_each_active_state() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  for state in [VpnState::Starting, VpnState::Connected, VpnState::Stopping] {
    let status = VpnSnapshot {
      connections: vec![
        VpnStatus {
          connection_id: Some("another-connection".into()),
          state: VpnState::Connected,
          ..VpnStatus::default()
        },
        VpnStatus {
          connection_id: Some("connection-one".into()),
          state,
          ..VpnStatus::default()
        },
      ],
      supports_multiple: true,
      ..VpnSnapshot::default()
    };
    assert_eq!(
      repository
        .save_with_status(save_request(saved.revision.clone(), None), &status)
        .unwrap_err()
        .code,
      "vpn_connection_active"
    );
    assert_eq!(
      repository
        .delete(
          &DeleteVpnConnectionRequest {
            expected_revision: saved.revision.clone(),
            connection_id: "connection-one".into(),
          },
          &status
        )
        .unwrap_err()
        .code,
      "vpn_connection_active"
    );
  }
  let deleted = repository
    .delete(
      &DeleteVpnConnectionRequest {
        expected_revision: saved.revision,
        connection_id: "connection-one".into(),
      },
      &VpnSnapshot::default(),
    )
    .unwrap();
  assert_eq!(
    deleted.connections,
    Vec::<models::VpnConnectionSummary>::new()
  );
  assert!(repository.connection("connection-one").is_err());
}

#[test]
fn unrelated_active_vpns_do_not_block_saved_connection_changes() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  let status = VpnSnapshot {
    supports_multiple: true,
    connections: vec![VpnStatus {
      vpn_id: Some("another-connection".into()),
      connection_id: Some("another-connection".into()),
      state: VpnState::Connected,
      ..VpnStatus::default()
    }],
    ..VpnSnapshot::default()
  };
  let changed = repository
    .save_with_status(save_request(saved.revision, None), &status)
    .unwrap();
  let deleted = repository
    .delete(
      &DeleteVpnConnectionRequest {
        expected_revision: changed.revision,
        connection_id: "connection-one".into(),
      },
      &status,
    )
    .unwrap();
  assert_eq!(
    deleted.connections,
    Vec::<models::VpnConnectionSummary>::new()
  );
}

#[test]
fn invalid_fields_and_corrupt_json_are_rejected_without_exposing_secrets() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("valid-test-secret");
  let original = fixture.bytes();
  for value in ["injected\nVPN_URL=bad", "carriage\rreturn", "zero\0byte"] {
    let error = repository
      .save(save_request(saved.revision.clone(), Some(value)))
      .unwrap_err();
    assert!(!error.message.contains(value));
    assert_eq!(fixture.bytes(), original);
  }
  let mut invalid_url = save_request(saved.revision.clone(), None);
  if let VpnSettingsInput::Openconnect { url, .. } = &mut invalid_url.connection.settings {
    *url = "http://vpn.example.test".into();
  }
  assert!(repository.save(invalid_url).is_err());
  let mut invalid_target = save_request(saved.revision, None);
  if let VpnSettingsInput::Openconnect { target_ip, .. } = &mut invalid_target.connection.settings {
    *target_ip = Some("target.example.test".into());
  }
  assert!(repository.save(invalid_target).is_err());
  let malformed = br#"{"schema_version":1,"connections":[{"password":"hidden-test-secret","connection_id":false}]}"#;
  fs::write(fixture.0.join("vpns.json"), malformed).unwrap();
  let error = repository.load().unwrap_err();
  assert!(!error.message.contains("hidden-test-secret"));
  assert!(
    repository
      .create(new_request(Some("another-test-secret")))
      .is_err()
  );
  assert_eq!(fixture.bytes(), malformed);
}

#[test]
fn unsupported_versions_duplicate_ids_and_oversized_fields_are_preserved() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  let original = fixture.bytes();
  let mut request = save_request(saved.revision, None);
  request.connection.name = "x".repeat(257);
  assert!(repository.save(request).is_err());
  assert_eq!(fixture.bytes(), original);
  let mut document = fixture.document();
  document["schema_version"] = json!(4);
  fs::write(
    fixture.0.join("vpns.json"),
    serde_json::to_vec(&document).unwrap(),
  )
  .unwrap();
  assert_eq!(
    repository.load().unwrap_err().code,
    "vpn_version_unsupported"
  );
  document["schema_version"] = json!(1);
  let duplicate = document["connections"][0].clone();
  document["connections"]
    .as_array_mut()
    .unwrap()
    .push(duplicate);
  fs::write(
    fixture.0.join("vpns.json"),
    serde_json::to_vec(&document).unwrap(),
  )
  .unwrap();
  assert_eq!(
    repository.load().unwrap_err().code,
    "vpn_connections_invalid"
  );
}

#[cfg(unix)]
#[test]
fn storage_files_are_private_and_insecure_loads_are_rejected() {
  use std::os::unix::fs::PermissionsExt as _;

  let fixture = Fixture::new();
  let repository = fixture.repository();
  repository.create(new_request(Some("test-secret"))).unwrap();
  assert_eq!(
    fs::metadata(&fixture.0).unwrap().permissions().mode() & 0o777,
    0o700
  );
  for name in ["vpns.json", "vpns.lock", "vpns.json.key"] {
    assert_eq!(
      fs::metadata(fixture.0.join(name))
        .unwrap()
        .permissions()
        .mode()
        & 0o777,
      0o600
    );
  }
  fs::set_permissions(
    fixture.0.join("vpns.json"),
    fs::Permissions::from_mode(0o640),
  )
  .unwrap();
  assert_eq!(
    repository.load().unwrap_err().code,
    "vpn_storage_permissions"
  );
  assert!(repository.connection("connection-one").is_err());
  assert!(!fs::read_dir(&fixture.0).unwrap().any(|entry| {
    entry
      .unwrap()
      .file_name()
      .to_string_lossy()
      .ends_with(".tmp")
  }));
}

#[cfg(unix)]
#[test]
fn settings_and_lock_symlinks_are_never_followed() {
  use std::os::unix::fs::symlink;

  let fixture = Fixture::new();
  let repository = fixture.repository();
  repository.load().unwrap();
  let target = fixture.0.join("external-secret");
  fs::write(&target, "private-test-data").unwrap();
  symlink(&target, fixture.0.join("vpns.json")).unwrap();
  assert!(repository.load().is_err());
  assert!(repository.create(new_request(Some("test-secret"))).is_err());
  fs::remove_file(fixture.0.join("vpns.json")).unwrap();
  fs::remove_file(fixture.0.join("vpns.lock")).unwrap();
  symlink(&target, fixture.0.join("vpns.lock")).unwrap();
  assert!(repository.load().is_err());
  assert_eq!(fs::read_to_string(target).unwrap(), "private-test-data");
}

#[tokio::test]
async fn native_connect_adapter_loads_the_secret_and_preserves_structured_errors() {
  let fixture = Fixture::new();
  fixture.seed_openconnect("adapter-test-secret");
  let request = ConnectVpnRequest {
    connection_id: "connection-one".into(),
    target: None,
  };
  let status = connect_with(fixture.repository(), request, |connection| async move {
    assert_eq!(password(&connection), "adapter-test-secret");
    let VpnSettings::Openconnect { url, username, .. } = connection.settings else {
      panic!("expected OpenConnect connection");
    };
    Ok(VpnStatus {
      connection_id: Some(connection.connection_id),
      vpn_url: Some(url),
      username: Some(username),
      state: VpnState::Connected,
      running: true,
      ..VpnStatus::default()
    })
  })
  .await
  .unwrap();
  assert_eq!(status.connection_id.as_deref(), Some("connection-one"));
  assert!(status.vpn_url.is_some());
  assert!(status.username.is_some());
  assert!(
    !serde_json::to_string(&status)
      .unwrap()
      .contains("adapter-test-secret")
  );
  let error = connect_with(
    fixture.repository(),
    ConnectVpnRequest {
      connection_id: "connection-one".into(),
      target: None,
    },
    |_| async {
      Err(ctl_ipc::vpn::VpnError::Daemon {
        code: "vpn_start_failed".into(),
        message: "The test gateway did not connect.".into(),
      })
    },
  )
  .await
  .unwrap_err();
  assert_eq!(error.code, "vpn_start_failed");
  assert!(!error.message.contains("adapter-test-secret"));
  let missing = connect_with(
    fixture.repository(),
    ConnectVpnRequest {
      connection_id: "missing".into(),
      target: None,
    },
    |_| async { panic!("a missing connection must not contact the daemon") },
  )
  .await
  .unwrap_err();
  assert_eq!(missing.code, "vpn_connection_not_found");
}

#[tokio::test]
async fn cancelling_a_host_wait_keeps_the_shared_vpn_start_owned() {
  let (started, ready) = tokio::sync::oneshot::channel();
  let (release, finish) = tokio::sync::oneshot::channel();
  let (completed, done) = tokio::sync::oneshot::channel();
  let waiter = tokio::spawn(await_shared_start(async move {
    started.send(()).unwrap();
    finish.await.unwrap();
    completed.send(()).unwrap();
    Ok(VpnStatus::default())
  }));
  ready.await.unwrap();
  waiter.abort();
  assert!(waiter.await.unwrap_err().is_cancelled());
  release.send(()).unwrap();
  tokio::time::timeout(std::time::Duration::from_secs(2), done)
    .await
    .unwrap()
    .unwrap();
}

#[test]
fn explicit_starts_reject_a_released_lease_even_when_the_shared_proxy_is_ready() {
  let mut status = VpnStatus {
    state: VpnState::Connected,
    running: true,
    endpoint: Some("socks5h://127.0.0.1:49152".into()),
    ..VpnStatus::default()
  };
  assert!(require_start_lease(&status).is_ok());
  status.shared_container = true;
  status.locally_connected = Some(true);
  assert!(require_start_lease(&status).is_ok());
  status.locally_connected = Some(false);
  assert!(status.is_route_ready());
  assert_eq!(
    require_start_lease(&status).unwrap_err().code,
    "vpn_released"
  );
}

#[test]
fn host_connections_require_a_ready_vpn_proxy() {
  let connected = VpnStatus {
    state: VpnState::Connected,
    running: true,
    endpoint: Some("socks5h://127.0.0.1:49152".into()),
    ..VpnStatus::default()
  };
  assert!(require_connected(&connected).is_ok());
  for status in [
    VpnStatus {
      status_unavailable: true,
      ..connected.clone()
    },
    VpnStatus::default(),
    VpnStatus {
      state: VpnState::Starting,
      ..connected.clone()
    },
    VpnStatus {
      endpoint: None,
      ..connected.clone()
    },
    VpnStatus {
      running: false,
      ..connected
    },
  ] {
    assert_eq!(
      require_connected(&status).unwrap_err().code,
      "vpn_not_connected"
    );
  }
}

#[tokio::test]
async fn direct_ssh_prepares_the_selected_local_vpn_before_use() {
  for value in [
    json!({ "kind": "ssh", "destination": "build", "vpn_connection_id": "work" }),
    json!({ "kind": "ssh", "destination": "build", "gateways": [
      { "gateway_id": "vpn:work", "name": "Work", "kind": "vpn", "destination": "work", "vpn_connection_id": "work", "mode": "automatic" },
      { "gateway_id": "edge", "name": "Edge", "destination": "edge", "mode": "automatic" }
    ]}),
  ] {
    let target = serde_json::from_value(value).unwrap();
    let mut starts = Vec::new();
    ensure_local_route(&target, async |id| {
      starts.push(id);
      Ok(VpnStatus {
        state: VpnState::Connected,
        running: true,
        endpoint: Some("socks5h://127.0.0.1:49152".into()),
        ..VpnStatus::default()
      })
    })
    .await
    .unwrap();
    assert_eq!(starts, ["work"]);

    let error = ensure_local_route(&target, async |_| {
      Ok(VpnStatus {
        state: VpnState::Starting,
        provider: VpnProvider::Tailscale,
        auth_url: Some("https://login.tailscale.com/a/testToken123".into()),
        ..VpnStatus::default()
      })
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, "vpn_sign_in_required");
    assert!(!error.message.contains("testToken123"));

    let missing = ensure_local_route(&target, async |_| {
      Err(CommandErrorDto::new("vpn_connection_not_found", "missing"))
    })
    .await
    .unwrap_err();
    assert_eq!(missing.code, "vpn_connection_not_found");
    assert!(missing.message.contains("host settings"));
  }
}

#[tokio::test]
async fn an_unused_or_unsupported_vpn_route_never_acquires_a_local_lease() {
  let direct = serde_json::from_value(json!({ "kind": "ssh", "destination": "build" })).unwrap();
  ensure_local_route(&direct, async |_| panic!("unexpected VPN start"))
    .await
    .unwrap();
  let remote = serde_json::from_value(json!({
    "kind": "ssh", "destination": "build", "vpn_connection_id": "local",
    "gateways": [
      { "gateway_id": "edge", "name": "Edge", "destination": "jump", "mode": "automatic" },
      { "gateway_id": "vpn:work", "name": "Work", "kind": "vpn", "destination": "work", "vpn_connection_id": "work", "mode": "automatic" }
    ]
  })).unwrap();
  let error = ensure_local_route(&remote, async |_| panic!("unexpected VPN start"))
    .await
    .unwrap_err();
  assert_eq!(error.code, "remote_vpn_unsupported");
}

#[test]
fn legacy_profiles_are_protected_on_load_and_keep_their_password() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  repository.load().unwrap();
  let legacy = serde_json::to_vec_pretty(&json!({
    "schema_version": 1,
    "connections": [{
      "connection_id": "connection-one", "name": "Legacy VPN",
      "url": "https://vpn.example.test/group", "username": "test-user",
      "password": "legacy-test-secret", "auth_method": "password", "target_ip": null,
    }],
  }))
  .unwrap();
  let path = fixture.0.join("vpns.json");
  fs::write(&path, &legacy).unwrap();
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
  }
  let loaded = repository.load().unwrap();
  let migrated = fixture.bytes();
  assert!(!String::from_utf8_lossy(&migrated).contains("legacy-test-secret"));
  let connection = repository.connection("connection-one").unwrap();
  assert_eq!(connection.provider(), VpnProvider::Openconnect);
  assert_eq!(password(&connection), "legacy-test-secret");
  assert_eq!(fixture.bytes(), migrated);
  repository
    .save(save_request(loaded.revision, None))
    .unwrap();
  let saved = fixture.document();
  assert_ne!(migrated, fixture.bytes());
  assert_eq!(saved["schema_version"], 2);
  assert_eq!(saved["connections"][0]["provider"], "openconnect");
  assert_eq!(saved["connections"][0]["password"], "legacy-test-secret");
}

#[test]
fn tailscale_profiles_store_settings_without_openconnect_credentials() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = repository
    .save_enrollment(None, enrolled_tailnet())
    .unwrap();
  let summary = serde_json::to_value(&saved.connections[0]).unwrap();
  let stored = fixture.document();
  for value in [&summary, &stored["connections"][0]] {
    assert_eq!(value["provider"], "tailscale");
    assert_eq!(value["hostname"], "ctmux-test");
    assert_eq!(value["accept_routes"], true);
    for field in [
      "url",
      "username",
      "password",
      "has_password",
      "auth_method",
      "target_ip",
    ] {
      assert!(value.get(field).is_none(), "unexpected field: {field}");
    }
  }
  assert_eq!(repository.load().unwrap(), saved);
  let input: VpnConnectionInput = serde_json::from_value(summary.clone()).unwrap();
  assert!(matches!(
    input.settings,
    VpnSettingsInput::Tailscale {
      accept_routes: true,
      ..
    }
  ));
  for field in [
    "url",
    "username",
    "password",
    "has_password",
    "auth_method",
    "target_ip",
  ] {
    let mut invalid = summary.clone();
    invalid[field] = json!(null);
    assert!(
      serde_json::from_value::<VpnConnectionInput>(invalid).is_err(),
      "accepted field: {field}"
    );
  }
}

#[test]
fn supplied_ids_can_edit_existing_profiles_but_never_recreate_deleted_identities() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = repository
    .save_enrollment(None, enrolled_tailnet())
    .unwrap();
  let mut input = serde_json::to_value(&saved.connections[0]).unwrap();
  input["name"] = json!("Renamed");
  let edit = |revision| SaveVpnConnectionRequest {
    expected_revision: revision,
    connection: serde_json::from_value(input.clone()).unwrap(),
  };
  let updated = repository.save(edit(saved.revision)).unwrap();
  assert_eq!(updated.connections[0].name, "Renamed");
  let deleted = repository
    .delete(
      &DeleteVpnConnectionRequest {
        expected_revision: updated.revision,
        connection_id: "connection-one".into(),
      },
      &VpnSnapshot::default(),
    )
    .unwrap();
  let before = fixture.bytes();
  let openconnect = save_request(deleted.revision.clone(), Some("test-password"));
  let mut openvpn = save_request(deleted.revision.clone(), None);
  openvpn.connection.settings = VpnSettingsInput::Openvpn {
    config: Some(Zeroizing::new(
      "client\nremote vpn.example.test\n<ca>\ncertificate-fixture\n</ca>\n".into(),
    )),
    replace_credentials: false,
    username: None,
    password: None,
  };
  for request in [edit(deleted.revision), openconnect, openvpn] {
    let error = repository.save(request).unwrap_err();
    assert_eq!(error.code, "vpn_connection_not_found");
    assert_eq!(fixture.bytes(), before);
  }
}

#[test]
fn saved_connection_identity_cannot_switch_vpn_provider() {
  for starts_as_tailscale in [false, true] {
    let fixture = Fixture::new();
    let repository = fixture.repository();
    let mut replacement = save_request(None, Some("replacement-test-secret"));
    let saved = if starts_as_tailscale {
      repository
        .save_enrollment(None, enrolled_tailnet())
        .unwrap()
    } else {
      replacement.connection.settings = VpnSettingsInput::Tailscale {
        hostname: None,
        accept_routes: false,
      };
      fixture.seed_openconnect("previous-test-secret")
    };
    let bytes = fixture.bytes();
    replacement.expected_revision = saved.revision;
    assert_eq!(
      repository.save(replacement).unwrap_err().code,
      "vpn_connection_provider_changed"
    );
    assert_eq!(fixture.bytes(), bytes);
    let retained = repository.connection("connection-one").unwrap();
    assert_eq!(
      retained.provider(),
      if starts_as_tailscale {
        VpnProvider::Tailscale
      } else {
        VpnProvider::Openconnect
      }
    );
  }
}

#[test]
fn host_connection_with_pending_browser_auth_returns_an_actionable_error() {
  let status = VpnStatus {
    provider: VpnProvider::Tailscale,
    state: VpnState::Starting,
    running: true,
    auth_url: Some("https://login.tailscale.com/a/testToken123".into()),
    ..VpnStatus::default()
  };
  let error = require_connected(&status).unwrap_err();
  assert_eq!(error.code, "vpn_sign_in_required");
  assert!(error.message.contains("VPN page"));
}

#[test]
fn input_accepts_legacy_openconnect_but_rejects_unknown_provider_fields() {
  let legacy = json!({
    "connection_id": "connection-one", "name": "Work VPN",
    "url": "https://vpn.example.test", "username": "test-user", "password": null,
  });
  for tagged in [false, true] {
    let mut value = legacy.clone();
    if tagged {
      value["provider"] = json!("openconnect");
    }
    let parsed: VpnConnectionInput = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(
      parsed.settings,
      VpnSettingsInput::Openconnect { password: None, .. }
    ));
    value["hostname"] = json!("unrelated-device-name");
    assert!(serde_json::from_value::<VpnConnectionInput>(value).is_err());
  }
  let mut unknown = legacy;
  unknown["provider"] = json!("unknown");
  assert!(serde_json::from_value::<VpnConnectionInput>(unknown).is_err());
  assert!(
    serde_json::from_value::<OpenVpnSignInRequest>(json!({
      "vpn_id": "tailscale-one", "url": "https://login.tailscale.com/a/testToken123",
    }))
    .is_err()
  );
}

#[test]
fn shared_foreign_container_and_incomplete_inventory_protect_saved_profiles() {
  let fixture = Fixture::new();
  let repository = fixture.repository();
  let saved = fixture.seed_openconnect("test-secret");
  let bytes = fixture.bytes();
  let active = VpnSnapshot {
    connections: vec![VpnStatus {
      connection_id: Some("connection-one".into()),
      state: VpnState::Connected,
      shared_container: true,
      locally_connected: Some(false),
      ..VpnStatus::default()
    }],
    ..VpnSnapshot::default()
  };
  let incomplete = VpnSnapshot {
    discovery_warnings: vec!["Container inventory unavailable".into()],
    ..VpnSnapshot::default()
  };
  let unavailable = VpnSnapshot {
    connections: vec![VpnStatus {
      vpn_id: Some("connection-one".into()),
      status_unavailable: true,
      ..VpnStatus::default()
    }],
    ..VpnSnapshot::default()
  };
  let unsupported = VpnSnapshot {
    supported_providers: vec![VpnProvider::Tailscale],
    ..VpnSnapshot::default()
  };
  for (snapshot, code) in [
    (active, "vpn_connection_active"),
    (incomplete, "vpn_discovery_incomplete"),
    (unavailable, "vpn_discovery_incomplete"),
    (unsupported, "vpn_discovery_incomplete"),
  ] {
    assert_eq!(
      repository
        .save_with_status(save_request(saved.revision.clone(), None), &snapshot)
        .unwrap_err()
        .code,
      code
    );
    assert_eq!(
      repository
        .delete(
          &DeleteVpnConnectionRequest {
            expected_revision: saved.revision.clone(),
            connection_id: "connection-one".into(),
          },
          &snapshot
        )
        .unwrap_err()
        .code,
      code
    );
    assert_eq!(fixture.bytes(), bytes);
  }
}

#[test]
fn recovery_indices_count_vpns_including_legacy_local_prerequisites() {
  let target: crate::dto::ConnectionTargetDto = serde_json::from_value(json!({
    "kind": "ssh", "destination": "build", "vpn_connection_id": "local",
    "gateways": [
      { "gateway_id": "first", "name": "First", "destination": "jump-a", "mode": "automatic" },
      { "gateway_id": "vpn:work", "name": "Work", "kind": "vpn", "destination": "work", "vpn_connection_id": "work", "mode": "automatic" },
      { "gateway_id": "second", "name": "Second", "destination": "jump-b", "mode": "automatic" },
      { "gateway_id": "vpn:work", "name": "Work", "kind": "vpn", "destination": "work", "vpn_connection_id": "work", "mode": "automatic" },
    ],
  })).unwrap();
  let routes = target.vpn_route().unwrap();
  assert_eq!(routes.len(), 3);
  assert!(routes[0].owner.is_none());
  for (index, route) in routes.into_iter().enumerate().skip(1) {
    let owner = route.owner.unwrap();
    let error = remote::route_error(
      remote::runtime_error(ctl_ipc::remote_vpn::Error::UnsupportedAgent),
      index,
      Some(&owner.destination),
    );
    assert_eq!(error.vpn_route_index, Some(index));
    assert_eq!(
      owner.destination,
      if index == 1 { "jump-a" } else { "jump-b" }
    );
    assert!(error.message.contains(&owner.destination));
  }
}

#[tokio::test]
async fn shared_vpn_starts_preserve_route_recovery_metadata() {
  let error = remote::route_error(
    remote::runtime_error(ctl_ipc::remote_vpn::Error::UnsupportedAgent),
    1,
    Some("jump-a"),
  );
  let expected = error.clone();
  let actual = await_shared_start(async move {
    coordinator::Coordinator::new()
      .connect(|_| async { Err(error) })
      .await
  })
  .await
  .unwrap_err();
  assert_eq!(actual, expected);
}
