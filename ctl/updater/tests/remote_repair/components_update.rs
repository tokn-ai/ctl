//! Remote installs verify the account and preserve its chosen default.
use super::*;
use std::path::Path;

fn run_published_receiver(
  fixture: &Fixture,
  archive_name: &str,
  supplied: Option<&[u8]>,
  keep_default: bool,
) -> std::process::Output {
  use std::io::Write as _;
  use std::process::Stdio;

  let target = fixture_target();
  let url = format!(
    "{}sets/demo/{archive_name}",
    ctl_client::remote_bundle::published::ROOT
  );
  let manifest = fs::read(fixture.0.join("bundles/bundle-set.json")).unwrap();
  let origin =
    ctl_client::installation::encode_catalog_origin(&ctl_core::installations::CatalogOrigin {
      channel: "nightly".into(),
      built_at: None,
      publication_id: Some("demo".into()),
    })
    .unwrap();
  let mut command = Command::new(fixture.0.join("ctlup-fixture-manager"));
  command
    .args([
      "install-publication",
      "--origin-hex",
      &origin,
      "--target",
      target,
      "--archive-url",
      &url,
      "--manifest-bytes",
      &manifest.len().to_string(),
    ])
    .env("HOME", fixture.0.join("home"))
    .env_remove("CTL_DATA_DIR")
    .env("PATH", format!("{}:/usr/bin:/bin", fixture.0.display()))
    .env("TEST_ARCHIVE", fixture.0.join("bundles").join(archive_name))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
  if supplied.is_some() {
    command.arg("--archive-stdin");
  }
  if keep_default {
    command.arg("--keep-default");
  }
  let mut child = command.spawn().unwrap();
  let mut stdin = child.stdin.take().unwrap();
  stdin.write_all(&manifest).unwrap();
  if let Some(bytes) = supplied {
    stdin.write_all(bytes).unwrap();
  }
  drop(stdin);
  child.wait_with_output().unwrap()
}

#[test]
fn published_receiver_verifies_reuses_and_repairs_a_build() {
  let fixture = Fixture::new(EXPECTED_ID);
  fixture.prepare_updater();
  let build = ctl_core::component::ComponentBuildInfo {
    version: "0.1.0".into(),
    source_revision: Some("a".repeat(40)),
    source_fingerprint: "b".repeat(64),
    dirty: false,
  };
  let publication = fixture.compatible_bundle(&build);
  let target = fixture_target();
  let name = format!("ctl-agent-bundle-{publication}-{target}.tar.gz");
  let run = |supplied: Option<&[u8]>| run_published_receiver(&fixture, &name, supplied, false);
  fixture.script("curl", "exit 7");
  fixture.script("wget", "exit 4");
  let unavailable = run(None);
  assert_eq!(unavailable.status.code(), Some(12), "{unavailable:?}");
  assert_eq!(unavailable.stdout, b"ctl-published-unavailable-v1\n");
  let damaged = run(Some(b"corrupt cached archive"));
  assert_eq!(damaged.status.code(), Some(1), "{damaged:?}");
  assert_eq!(damaged.stdout, b"");
  let home = fixture.0.join("home");
  let installations = ctl_core::installations::Installations::new(&home);
  assert!(installations.active().unwrap().is_none());
  assert!(!home.join(".tokn/ctl/bin/ctlup").exists());

  fixture.script("wget", "exec cat \"$TEST_ARCHIVE\"");
  let installed = run(None);
  assert!(installed.status.success(), "{installed:?}");
  let encoded = installed
    .stdout
    .strip_prefix(b"ctl-published-install-v1\n")
    .unwrap();
  let installed: ctl_core::bundles::Manifest = serde_json::from_slice(encoded).unwrap();
  assert_eq!(installations.active().unwrap().unwrap().manifest, installed);
  assert_eq!(
    installed.distribution_id.as_deref(),
    Some(publication.as_str())
  );
  assert!(home.join(".tokn/ctl/bin/ctlup").is_file());
  assert!(
    installations
      .catalog()
      .unwrap()
      .iter()
      .any(|entry| entry.current
        && entry
          .origin
          .as_ref()
          .is_some_and(|origin| origin.channel == "nightly"
            && origin.publication_id.as_deref() == Some("demo")))
  );
  fixture.script("wget", "exit 8");
  let manager = home.join(".tokn/ctl/bin/ctlup");
  let before = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&manager).unwrap());
  let reused = run(None);
  assert!(reused.status.success(), "{reused:?}");
  assert_eq!(
    std::os::unix::fs::MetadataExt::ino(&fs::metadata(manager).unwrap()),
    before
  );
  assert!(
    reused
      .stdout
      .starts_with(b"ctl-published-reused-v1\nctl-published-install-v1\n")
  );

  let payload = installations.get(&installed.bundle_id).unwrap().directory;
  fs::rename(&payload, fixture.0.join("hidden-runtime")).unwrap();
  assert_eq!(
    installations.inspect().unwrap().missing,
    std::slice::from_ref(&installed.bundle_id)
  );
  // The target's verified archive can restore the payload without curl or wget.
  let repaired = run(None);
  assert!(repaired.status.success(), "{repaired:?}");
  let manifest = repaired
    .stdout
    .strip_prefix(b"ctl-published-install-v1\n")
    .unwrap();
  assert_eq!(
    serde_json::from_slice::<ctl_core::bundles::Manifest>(manifest).unwrap(),
    installed
  );
  assert!(payload.is_dir());
  assert_eq!(installations.active().unwrap().unwrap().manifest, installed);
}

#[test]
fn published_receiver_retains_an_alternate_build_with_keep_default() {
  use ctl_core::installations::Installations;

  let fixture = Fixture::new(EXPECTED_ID);
  let previous = catalogued_agent_without_inspect(&fixture, Some(EXPECTED_ID));
  fixture.prepare_updater();
  let bundle_id = source(&fixture);
  let target = fixture_target();
  let name = format!("ctl-agent-bundle-{bundle_id}-{target}.tar.gz");
  let archive = fs::read(fixture.0.join("bundles").join(&name)).unwrap();
  let retained = run_published_receiver(&fixture, &name, Some(&archive), true);
  assert!(retained.status.success(), "{retained:?}");
  assert!(retained.stdout.starts_with(b"ctl-published-install-v1\n"));
  let installations = Installations::new(&fixture.0.join("home"));
  assert_eq!(installations.active().unwrap().unwrap().directory, previous);
  assert_runtime_bundle(&fixture, &bundle_id, false);
}

const OTHER_ID: &str = "0c9247af-580a-4e90-9a88-45a4f76c0ca7";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_dev_builds_from_the_explicit_workspace_after_verifying_the_account() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let workspace = fixture.0.join("dev checkout");
  fs::create_dir_all(workspace.join("scripts/dev")).unwrap();
  fs::write(workspace.join("Cargo.toml"), "[workspace]\n").unwrap();
  fs::write(workspace.join("scripts/dev/build-agent-bundle.mts"), "").unwrap();
  fixture.script(
    "uname",
    r#"case "$1" in -s) printf 'Linux\n' ;; -m) printf 'aarch64\n' ;; *) exit 1 ;; esac"#,
  );
  fixture.script(
    "node",
    r#"
test -f "$CTL_TEST_DIR/account-id"
test -f "$CTL_TEST_DIR/platform"
checkout=$(cd "$CTL_TEST_DIR/dev checkout" && pwd -P)
test "$(pwd -P)" = "$checkout"
test "$3" = "$checkout/scripts/dev/build-agent-bundle.mts"
test "$4" = --target
test "$5" = aarch64-unknown-linux-musl
touch "$CTL_TEST_DIR/builder-called"
printf 'fixture cross-build failed\n' >&2
exit 1
"#,
  );
  let broker = fixture.updater_broker();
  let output = fixture
    .command(
      &[
        "dev",
        "--host",
        "work",
        "--workspace",
        workspace.to_str().unwrap(),
        "--json",
      ],
      Path::new(env!("CARGO_BIN_EXE_ctlup")),
      None,
    )
    .await;
  let diagnostics = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{diagnostics}");
  assert!(
    diagnostics.contains("fixture cross-build failed"),
    "{diagnostics}"
  );
  let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
  assert_eq!(result[0]["host"], "work");
  assert!(result[0]["result"].is_null());
  assert!(fixture.0.join("builder-called").is_file());
  assert!(!fixture.0.join("upload").exists());
  assert!(!fixture.0.join("gh-called").exists());
  fixture.assert_managed_channels(2);
  broker.await.unwrap();
}

#[tokio::test]
async fn remote_development_rejects_unrelated_cwd_before_ssh() {
  let fixture = Fixture::new(EXPECTED_ID);
  let output = fixture
    .command(
      &["dev", "--host", "work", "--json"],
      Path::new(env!("CARGO_BIN_EXE_ctlup")),
      None,
    )
    .await;
  let diagnostics = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{diagnostics}");
  assert!(diagnostics.contains("ctl checkout root"), "{diagnostics}");
  assert_eq!(output.stdout, [] as [u8; 0]);
  for marker in ["ssh-1.args", "account-id", "platform", "builder-called"] {
    assert!(!fixture.0.join(marker).exists(), "unexpected {marker}");
  }
}

fn catalogued_agent_without_inspect(fixture: &Fixture, remote_id: Option<&str>) -> PathBuf {
  use ctl_core::bundles::{Manifest, Source, Store};
  use ctl_core::installations::{CatalogOrigin, Installations};

  let build = ctl_core::component::ComponentBuildInfo {
    version: "0.0.8".into(),
    source_revision: Some("b".repeat(40)),
    source_fingerprint: "b".repeat(64),
    dirty: false,
  };
  let publication = "0.0.8-dev.bbbbbbbbbbbb";
  let components = serde_json::from_value(Fixture::compatible_components(&build)).unwrap();
  let files = ctl_core::bundle_layout::ALL
    .into_iter()
    .map(|name| {
      let bytes = if name == "ctl-agent" {
        b"#!/bin/sh\nprintf \"error: unrecognized subcommand 'inspect'\\n\" >&2\nexit 2\n"
          .as_slice()
      } else {
        b"#!/bin/sh\n# retained companion\nexit 0\n".as_slice()
      };
      (name.into(), bytes.to_vec())
    })
    .collect();
  let manifest = Manifest::new(fixture_target(), Source::Ci, components, &files)
    .unwrap()
    .with_distribution_id(publication)
    .unwrap();
  let home = fixture.0.join("home");
  let source = Store::cache(&home).publish(&manifest, &files).unwrap();
  let installed = Installations::new(&home)
    .activate_with_origin(
      &source,
      &CatalogOrigin {
        channel: "provided".into(),
        publication_id: Some(publication.into()),
        built_at: None,
      },
    )
    .unwrap();
  set_remote_id(fixture, remote_id);
  installed.directory
}

fn set_remote_id(fixture: &Fixture, remote_id: Option<&str>) {
  let path = fixture.0.join("home/.tokn/ctl/remote-id");
  if let Some(remote_id) = remote_id {
    fs::write(path, remote_id).unwrap();
  } else if path.exists() {
    fs::remove_file(path).unwrap();
  }
}

fn legacy_installation(fixture: &Fixture, remote_id: Option<&str>) -> PathBuf {
  let base = fixture.0.join("home/.tokn/ctl");
  let legacy = base.join("versions/legacy");
  fs::create_dir_all(&legacy).unwrap();
  fs::write(
    legacy.join("ctl-agent"),
    b"#!/bin/sh\nprintf \"error: unrecognized subcommand 'inspect'\\n\" >&2\nexit 2\n",
  )
  .unwrap();
  for name in ["ctmuxd", "ctl-taskd", "ctld"] {
    fs::write(
      legacy.join(name),
      b"#!/bin/sh\n# retained companion\nexit 0\n",
    )
    .unwrap();
  }
  for name in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"] {
    fs::set_permissions(legacy.join(name), fs::Permissions::from_mode(0o700)).unwrap();
  }
  std::os::unix::fs::symlink("versions/legacy", base.join("current")).unwrap();
  set_remote_id(fixture, remote_id);
  legacy
}

fn source(fixture: &Fixture) -> String {
  let build = ctl_core::component::ComponentBuildInfo {
    version: "0.0.9".into(),
    source_revision: Some("a".repeat(40)),
    source_fingerprint: "a".repeat(64),
    dirty: false,
  };
  fixture.compatible_bundle(&build)
}

async fn install(fixture: &Fixture) -> std::process::Output {
  fixture.prepare_updater();
  fixture
    .command(
      &[
        "install",
        "-H",
        "work",
        "--from",
        fixture.0.join("bundles").to_str().unwrap(),
      ],
      std::path::Path::new(env!("CARGO_BIN_EXE_ctlup")),
      Some(&fixture.0.join("ctlup-fixture-manager")),
    )
    .await
}

fn assert_install_channels(fixture: &Fixture) {
  fixture.assert_managed_channels(8);
  for (index, command) in [
    (1, "remote-id"),
    (2, "ctl-platform-v1"),
    (3, "ctlup-bootstrap-v1"),
    (4, "ctlup-bootstrap-v1"),
    (5, "activate-installed"),
    (6, "install-archive"),
    (7, "remote-id"),
    (8, "status --json"),
  ] {
    assert!(fixture.arguments(index).join("\n").contains(command));
  }
  for index in [3, 4] {
    assert!(
      fixture
        .arguments(index)
        .join("\n")
        .contains("keep_default=1")
    );
  }
  for index in [5, 6] {
    assert!(
      fixture
        .arguments(index)
        .join("\n")
        .contains("--keep-default")
    );
  }
  assert!(!fixture.0.join("inspect").exists());
  assert!(!fixture.0.join("builder-called").exists());
  assert!(!fixture.0.join("service-opens").exists());
}

fn assert_runtime_bundle(fixture: &Fixture, bundle_id: &str, active: bool) {
  let account = fixture.0.join("home/.tokn/ctl");
  let inventory = ctl_core::installations::Installations::new(&fixture.0.join("home"))
    .inspect()
    .unwrap();
  let installed = inventory
    .bundles
    .iter()
    .find(|bundle| bundle.manifest.distribution_id.as_deref() == Some(bundle_id))
    .unwrap();
  assert_eq!(
    inventory.active.as_deref() == Some(&installed.manifest.bundle_id),
    active
  );
  assert_eq!(
    installed.directory.file_name().unwrap(),
    installed.manifest.target_triple.as_str()
  );
  let build = installed.directory.parent().unwrap();
  assert_eq!(build.parent().unwrap(), account.join("ctlup/store/runtime"));
  let name = build.file_name().unwrap().to_str().unwrap();
  assert!(
    name.starts_with("provided-") || name.starts_with("nightly-"),
    "{name}"
  );
  assert!(name.contains("-v0.0.9-"), "{name}");
  assert_eq!(
    fs::read_to_string(account.join("remote-id")).unwrap(),
    EXPECTED_ID
  );
  let payload = fixture.0.join("payload");
  for file in [
    "ctl-agent",
    "ctmuxd",
    "ctl-taskd",
    "ctld",
    "ctl",
    "ctmux",
    "manifest.json",
  ] {
    assert_eq!(
      fs::read(installed.directory.join(file)).unwrap(),
      fs::read(payload.join(file)).unwrap()
    );
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_bootstraps_an_unsaved_ssh_address_without_reading_the_host_catalog() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let bundle_id = source(&fixture);
  fixture.prepare_updater();
  let invalid_catalog = b"this is not a host catalog";
  fs::write(fixture.0.join("hosts.json"), invalid_catalog).unwrap();
  let broker = fixture.updater_broker();
  let address = "ssh://operator@server.example:2022";
  let output = fixture
    .command(
      &[
        "install",
        "--ssh",
        address,
        "--from",
        fixture.0.join("bundles").to_str().unwrap(),
      ],
      Path::new(env!("CARGO_BIN_EXE_ctlup")),
      Some(&fixture.0.join("ctlup-fixture-manager")),
    )
    .await;
  assert!(output.status.success(), "{output:?}");
  assert_eq!(broker.await.unwrap().destination, address);
  assert!(
    fixture
      .arguments(1)
      .iter()
      .any(|argument| argument == address)
  );
  assert!(!fixture.0.join("account-id").exists());
  assert_eq!(
    fs::read(fixture.0.join("hosts.json")).unwrap(),
    invalid_catalog
  );
  assert_runtime_bundle(&fixture, &bundle_id, true);
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_downloaded_manager_filename_can_deploy_offline_to_its_native_target() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let bundle_id = source(&fixture);
  catalogued_agent_without_inspect(&fixture, Some(EXPECTED_ID));
  fixture.prepare_updater();
  let executable = fixture.0.join("ctlup-fixture-manager");
  let broker = fixture.updater_broker();
  let output = fixture
    .command(
      &[
        "install",
        "--host",
        "work",
        "--from",
        fixture.0.join("bundles").to_str().unwrap(),
      ],
      &executable,
      None,
    )
    .await;
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert_install_channels(&fixture);
  assert_runtime_bundle(&fixture, &bundle_id, false);
  assert_eq!(
    Sha256::digest(
      fs::read(
        ctl_core::installations::Installations::new(&fixture.0.join("home"))
          .manager_and_lease()
          .unwrap()
          .unwrap()
          .0
      )
      .unwrap()
    ),
    Sha256::digest(fs::read(executable).unwrap()),
  );
  broker.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_agent_without_inspect_can_retain_an_alternate_runtime() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  {
    let fixture = Fixture::new(EXPECTED_ID);
    let bundle_id = source(&fixture);
    let legacy = catalogued_agent_without_inspect(&fixture, Some(EXPECTED_ID));
    let original_hosts = fs::read(fixture.0.join("hosts.json")).unwrap();
    let old_inspect = Command::new(legacy.join("ctl-agent"))
      .arg("inspect")
      .output()
      .unwrap();
    assert_eq!(old_inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&old_inspect.stderr).contains("unrecognized subcommand"));
    let broker = fixture.updater_broker();
    let output = install(&fixture).await;
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{diagnostics}");
    assert!(diagnostics.contains("installed alongside the default"));
    assert_install_channels(&fixture);
    assert_runtime_bundle(&fixture, &bundle_id, false);
    assert_eq!(
      ctl_core::installations::Installations::new(&fixture.0.join("home"))
        .active()
        .unwrap()
        .unwrap()
        .directory,
      legacy,
    );
    assert_eq!(
      fs::read(fixture.0.join("hosts.json")).unwrap(),
      original_hosts
    );
    assert_selection(&fixture, None);
    broker.await.unwrap();

    // Repeat the install through the same saved route. The remote account
    // already has both the target updater and the verified installation.
    fs::remove_file(fixture.0.join("ctld.sock")).unwrap();
    fs::remove_file(fixture.0.join("allow-upload")).unwrap();
    let broker = fixture.updater_broker();
    let output = install(&fixture).await;
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{diagnostics}");
    assert!(
      diagnostics.contains("Reused installed remote components"),
      "{diagnostics}"
    );
    assert!(!diagnostics.contains("ctlup: Sending"), "{diagnostics}");
    assert!(!diagnostics.contains("ctlup: Extracting"), "{diagnostics}");
    broker.await.unwrap();
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_or_changed_account_id_blocks_before_platform_source_or_upload() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for remote_id in [None, Some(OTHER_ID)] {
    let fixture = Fixture::new(EXPECTED_ID);
    let legacy = catalogued_agent_without_inspect(&fixture, remote_id);
    let original_hosts = fs::read(fixture.0.join("hosts.json")).unwrap();
    let broker = fixture.updater_broker();
    let output = install(&fixture).await;
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{diagnostics}");
    if remote_id.is_some() {
      assert!(diagnostics.contains("different remote environment"));
    }
    fixture.assert_managed_channels(1);
    assert!(fixture.arguments(1).join("\n").contains("remote-id"));
    for marker in ["platform", "upload", "inspect", "builder-called"] {
      assert!(!fixture.0.join(marker).exists(), "unexpected {marker}");
    }
    assert!(!fixture.0.join("home/.tokn/ctl/components").exists());
    assert_eq!(
      ctl_core::installations::Installations::new(&fixture.0.join("home"))
        .active()
        .unwrap()
        .unwrap()
        .directory,
      legacy,
    );
    assert_eq!(
      fs::read(fixture.0.join("hosts.json")).unwrap(),
      original_hosts
    );
    broker.await.unwrap();
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_install_verifies_the_saved_account_and_exact_retained_build() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for changed_account in [true, false] {
    let fixture = Fixture::new(EXPECTED_ID);
    source(&fixture);
    catalogued_agent_without_inspect(&fixture, Some(EXPECTED_ID));
    if changed_account {
      fs::write(fixture.0.join("changed-account"), OTHER_ID).unwrap();
    } else {
      let old_inventory = ctl_client::installation::show(&fixture.0.join("home")).unwrap();
      fs::write(
        fixture.0.join("old-inventory"),
        serde_json::to_vec(&old_inventory).unwrap(),
      )
      .unwrap();
    }
    let broker = fixture.updater_broker();
    let output = install(&fixture).await;
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{diagnostics}");
    let expected = if changed_account {
      "different remote environment"
    } else {
      "Could not verify the retained runtime"
    };
    assert!(diagnostics.contains(expected), "{diagnostics}");
    if changed_account {
      fixture.assert_managed_channels(7);
    } else {
      assert_install_channels(&fixture);
    }
    assert!(fixture.0.join("upload").exists());
    assert!(!diagnostics.contains("installed alongside the default"));
    broker.await.unwrap();
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_update_still_verifies_activation_after_repairing_the_default() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let bundle_id = source(&fixture);
  let broker = fixture.updater_broker();
  let initial = install(&fixture).await;
  assert!(initial.status.success(), "{initial:?}");
  broker.await.unwrap();
  let installations = ctl_core::installations::Installations::new(&fixture.0.join("home"));
  let active = installations.active().unwrap().unwrap();
  fs::rename(active.directory, fixture.0.join("missing-runtime")).unwrap();
  fs::remove_file(fixture.0.join("ctld.sock")).unwrap();

  let path = fixture.0.join("upgraded-identity");
  let mut identity: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
  identity["bundle"]["bundle_id"] = json!("different-installed-bundle");
  fs::write(path, serde_json::to_vec(&identity).unwrap()).unwrap();
  let broker = fixture.updater_broker();
  let output = fixture
    .command(
      &["update", "-H", "work"],
      Path::new(env!("CARGO_BIN_EXE_ctlup")),
      Some(&fixture.0.join("ctlup-fixture-manager")),
    )
    .await;
  let diagnostics = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{diagnostics}");
  assert!(
    diagnostics.contains("activation could not be verified"),
    "{diagnostics}"
  );
  assert!(fixture.0.join("inspect").is_file());
  assert_runtime_bundle(&fixture, &bundle_id, true);
  broker.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_ssh_install_leaves_legacy_installation_data_intact() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let bundle_id = source(&fixture);
  let legacy = legacy_installation(&fixture, Some(EXPECTED_ID));
  let account = fixture.0.join("home/.tokn/ctl");
  let current = fs::read_link(account.join("current")).unwrap();
  let old_payloads = ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"]
    .map(|name| (name, fs::read(legacy.join(name)).unwrap()));
  let original_hosts = fs::read(fixture.0.join("hosts.json")).unwrap();
  let broker = fixture.updater_broker();

  let output = install(&fixture).await;
  assert!(output.status.success(), "{output:?}");
  assert_runtime_bundle(&fixture, &bundle_id, true);
  assert_eq!(fs::read_link(account.join("current")).unwrap(), current);
  for (name, bytes) in old_payloads {
    assert_eq!(fs::read(legacy.join(name)).unwrap(), bytes);
  }
  assert_eq!(
    fs::read(fixture.0.join("hosts.json")).unwrap(),
    original_hosts
  );
  broker.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_provided_bundle_is_rejected_before_bootstrap_or_upload() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let original_hosts = fs::read(fixture.0.join("hosts.json")).unwrap();
  let broker = fixture.updater_broker();
  let output = install(&fixture).await;
  let diagnostics = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{diagnostics}");
  assert!(
    diagnostics.contains("invalid remote bundle-set JSON"),
    "{diagnostics}"
  );
  fixture.assert_managed_channels(2);
  assert!(fixture.arguments(1).join("\n").contains("remote-id"));
  assert!(fixture.arguments(2).join("\n").contains("ctl-platform-v1"));
  for marker in [
    "bootstrap",
    "preflight",
    "upload",
    "inspect",
    "builder-called",
  ] {
    assert!(!fixture.0.join(marker).exists(), "unexpected {marker}");
  }
  assert!(
    !fixture
      .0
      .join("home/.tokn/ctl/ctlup/state/installations.json")
      .exists()
  );
  assert_eq!(
    fs::read(fixture.0.join("hosts.json")).unwrap(),
    original_hosts
  );
  broker.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_install_preserves_older_cached_and_selected_sources() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = Fixture::new(EXPECTED_ID);
  let previous = fixture.stale_sources();
  let bundle_id = source(&fixture);
  let original_hosts = fs::read(fixture.0.join("hosts.json")).unwrap();
  let broker = fixture.updater_broker();
  let output = install(&fixture).await;
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert_install_channels(&fixture);
  assert_runtime_bundle(&fixture, &bundle_id, true);
  assert_selection(&fixture, Some(&previous.manifest.bundle_id));
  let cache = ctl_client::remote_bundle::BundleCacheEntry::new(
    &fixture.0.join("home/.tokn/ctl/ctlup/agent-bundles"),
    fixture_target(),
    &previous.manifest.components["ctl-agent"].build,
  )
  .unwrap();
  let retained = cache.load().unwrap().unwrap();
  assert_eq!(Some(retained.bundle_id), previous.manifest.distribution_id);
  assert_eq!(
    fs::read(fixture.0.join("hosts.json")).unwrap(),
    original_hosts
  );
  broker.await.unwrap();
}
