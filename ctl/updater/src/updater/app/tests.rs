use super::*;
use std::fs;

struct Home(PathBuf);

impl Home {
  fn new() -> Self {
    let path = std::env::temp_dir().join(format!("ctlup-local-app-{}", uuid::Uuid::new_v4()));
    private_fs::create_directory(&path).unwrap();
    Self(path)
  }
}

impl Drop for Home {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

#[tokio::test]
#[ignore = "builds the full desktop from the current checkout with native dependencies"]
async fn local_source_install_pins_a_checkout_and_repairs_from_its_archive() {
  let home = Home::new();
  let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
  install_development(
    &home.0,
    &checkout,
    ctl_client::development::DesktopHelperSigning::Automatic,
    false,
  )
  .await
  .unwrap();
  let store = Installations::new(&home.0);
  let selection = store.desktop_selection().unwrap().unwrap();
  assert_eq!(selection.source, DesktopSource::Checkout);
  let object = store.desktop_object_path(&selection.content_id).unwrap();
  let name = object.file_name().unwrap().to_str().unwrap();
  assert!(name.starts_with("dev-") && name.ends_with("-local"));
  assert!(object.join(payload_name()).exists());
  fs::remove_dir_all(&object).unwrap();
  update(&home.0, false, None, false).await.unwrap();
  assert_eq!(store.desktop_selection().unwrap(), Some(selection));
  assert!(object.join(payload_name()).exists());
  assert!(
    !app_status(&home.0, store.desktop_selection().unwrap())
      .unwrap()
      .missing
  );
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires CTLUP_TEST_DESKTOP_ARCHIVE pointing at a native Windows portable ZIP"]
async fn prebuilt_windows_archive_install_update_and_repair() {
  let archive = PathBuf::from(
    std::env::var_os("CTLUP_TEST_DESKTOP_ARCHIVE").expect("native portable archive fixture"),
  );
  verify_install_update_and_repair(&archive, false).await;
}

#[tokio::test]
async fn managed_desktop_launch_entry_and_exact_repair_use_the_registry() {
  let source = Home::new();
  verify_install_update_and_repair(&fixture_archive(&source.0), true).await;
}

#[tokio::test]
async fn legacy_desktop_launch_entry_and_exact_repair_keep_the_digest_path() {
  let source = Home::new();
  verify_install_update_and_repair(&fixture_archive(&source.0), false).await;
}

#[cfg(unix)]
#[test]
fn default_repoints_the_desktop_and_prune_retains_channel_heads() {
  use ctl_core::installations::DefaultDesktopAction;

  let home = Home::new();
  let store = Installations::new(&home.0);
  let stable = install_default_desktop(&home.0, BundleChannel::Stable, "0.1.2", "a", true);
  let nightly = install_default_desktop(
    &home.0,
    BundleChannel::Nightly,
    "0.1.2-dev.bbbbbbb",
    "b",
    false,
  );
  let launch = app_destination(&home.0).unwrap();
  let stable_payload = store
    .desktop_object_path(&stable.content_id)
    .unwrap()
    .join(payload_name());
  let nightly_payload = store
    .desktop_object_path(&nightly.content_id)
    .unwrap()
    .join(payload_name());
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&nightly_payload).unwrap()
  );

  let expected = store.default_selection().unwrap();
  with_default_desktop(&home.0, "stable", |current, candidate, publish| {
    assert_eq!(current, Some(&nightly));
    assert_eq!(candidate, Some(&stable));
    publish(DefaultDesktopAction::Publish)?;
    assert_eq!(
      fs::canonicalize(&launch)?,
      fs::canonicalize(&stable_payload)?
    );
    publish(DefaultDesktopAction::Restore)?;
    assert_eq!(
      fs::canonicalize(&launch)?,
      fs::canonicalize(&nightly_payload)?
    );
    Ok(())
  })
  .unwrap();

  let interrupted = with_default_desktop(&home.0, "stable", |_, _, publish| {
    publish(DefaultDesktopAction::Publish)?;
    Err::<(), _>(io::Error::other(
      "interrupted before committing the default",
    ))
  });
  assert!(interrupted.is_err());
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&stable_payload).unwrap()
  );
  recover_default_desktop(&home.0).unwrap();
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&nightly_payload).unwrap()
  );

  let selected = with_default_desktop(&home.0, "v0.1.2", |_, candidate, publish| {
    store.switch_default("v0.1.2", &expected, candidate.cloned(), publish)
  })
  .unwrap();
  assert_eq!(
    selected.desktop.unwrap().source,
    DesktopSource::Release {
      publication_id: "0.1.2-7-1".into()
    }
  );
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&stable_payload).unwrap()
  );
  with_current_launch_entry(&home.0, |pins| {
    store.prune_all_with_desktop_pins(false, pins)
  })
  .unwrap();
  assert!(nightly_payload.exists());
}

#[cfg(unix)]
fn install_default_desktop(
  home: &Path,
  channel: BundleChannel,
  bundle_id: &str,
  character: &str,
  named: bool,
) -> DesktopSelection {
  let work = activation::Workspace::begin(home).unwrap();
  let (prepared, selected) = stage_default_desktop(&work, channel, bundle_id, character);
  let current = work.installations().desktop_selection().unwrap();
  work
    .activate(
      &prepared,
      current.as_ref(),
      &selected,
      named.then_some("stable-v0.1.2-aaaaaaa"),
    )
    .unwrap();
  selected
}

#[cfg(unix)]
fn stage_default_desktop(
  work: &activation::Workspace,
  channel: BundleChannel,
  bundle_id: &str,
  character: &str,
) -> (DesktopPayload, DesktopSelection) {
  let content_id = character.repeat(64);
  let selected = DesktopSelection {
    content_id: content_id.clone(),
    source: DesktopSource::Channel {
      channel: channel.name().to_owned(),
    },
  };
  let path = work.staging().join(payload_name());
  if cfg!(target_os = "linux") {
    fs::write(&path, b"AppImage fixture").unwrap();
  } else {
    private_fs::create_directory(&path).unwrap();
  }
  let prepared = DesktopPayload {
    path,
    metadata: DesktopMetadata {
      app_version: Some("0.1.2".to_owned()),
      bundle_id: Some(bundle_id.to_owned()),
      publication_id: Some(format!("{bundle_id}-7-1")),
      content_id: Digest(content_id),
      provenance: Some(DesktopProvenance {
        channel: Some(channel),
        source_revision: character.repeat(40),
        installation_layout_version: None,
        built_at: None,
      }),
      ..DesktopMetadata::provided(DesktopTarget::native().unwrap())
    },
  };
  (prepared, selected)
}

#[cfg(unix)]
#[test]
fn subsequent_desktop_install_retains_packages_until_switching_default() {
  let home = Home::new();
  let store = Installations::new(&home.0);
  let install = |channel, version, character, exact| {
    let work = activation::Workspace::begin(&home.0).unwrap();
    let (package, mut selected) = stage_default_desktop(&work, channel, version, character);
    if exact {
      selected.source = DesktopSource::Release {
        publication_id: package.metadata.publication_id.clone().unwrap(),
      };
    }
    let installed = work.install(&package, &selected, None).unwrap();
    work.remember_package(&package.metadata, !exact).unwrap();
    assert!(installed.payload.exists());
    (installed, selected)
  };
  let (stable, stable_selection) = install(BundleChannel::Stable, "0.1.2", "a", false);
  assert!(stable.activated);
  let (nightly, nightly_selection) = install(BundleChannel::Nightly, "0.1.3-dev.bbbb", "b", false);
  assert!(!nightly.activated);
  let (older, _) = install(BundleChannel::Stable, "0.1.1", "c", true);
  assert!(!older.activated);
  let launch = app_destination(&home.0).unwrap();
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&stable.payload).unwrap()
  );

  let current = store.default_selection().unwrap();
  assert_eq!(current.desktop, Some(stable_selection));
  assert_eq!(current.selector.as_deref(), Some("stable"));
  let select = |selector: &str| {
    let expected = store.default_selection().unwrap();
    with_default_desktop(&home.0, selector, |_, candidate, publish| {
      store.switch_default(selector, &expected, candidate.cloned(), publish)
    })
    .unwrap()
  };
  assert_eq!(select("nightly").desktop, Some(nightly_selection));
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&nightly.payload).unwrap()
  );
  select("stable");
  assert_eq!(
    fs::canonicalize(&launch).unwrap(),
    fs::canonicalize(&stable.payload).unwrap()
  );
}

fn fixture_archive(directory: &Path) -> PathBuf {
  #[cfg(windows)]
  {
    let target = DesktopTarget::native().unwrap().triple();
    portable::fixtures::package(directory, target, portable::fixtures::files(target))
  }
  #[cfg(target_os = "linux")]
  {
    let path = directory.join("ctmux.AppImage");
    fs::write(&path, linux::fixture_bytes()).unwrap();
    path
  }
  #[cfg(target_os = "macos")]
  fixture_macos_archive(directory)
}

async fn verify_install_update_and_repair(archive: &Path, supports_named_leases: bool) {
  #[cfg(not(windows))]
  let home = Home::new();
  #[cfg(windows)]
  let home = {
    let path = std::env::temp_dir().join(format!("ctlup app 彩-{}", uuid::Uuid::new_v4()));
    private_fs::create_directory(&path).unwrap();
    Home(path)
  };
  let store = Installations::new(&home.0);
  {
    let work = activation::Workspace::begin(&home.0).unwrap();
    let metadata = DesktopMetadata::provided(DesktopTarget::native().unwrap());
    let mut package = prepare_supplied(&work, archive, metadata).unwrap();
    package.naming.installation_layout_version =
      supports_named_leases.then_some(DESKTOP_OBJECT_PATH_LAYOUT_VERSION);
    publish_app(
      &work,
      &package,
      DesktopSource::Provided,
      DesktopOperation::Install,
      false,
    )
    .unwrap();
  }
  let selected = store.desktop_selection().unwrap().unwrap();
  assert_eq!(selected.source, DesktopSource::Provided);
  assert_eq!(selected.content_id, package_digest(archive).unwrap().0);
  let object = store.desktop_object_path(&selected.content_id).unwrap();
  let name = object.file_name().unwrap().to_str().unwrap();
  if supports_named_leases {
    assert!(name.starts_with("provided-"));
  } else {
    assert_eq!(name, selected.content_id);
  }
  let status = app_status(&home.0, Some(selected.clone())).unwrap();
  assert!(!status.missing);
  assert_eq!(
    status.payload.as_deref(),
    Some(object.join(payload_name()).as_path())
  );
  assert!(status.launch_entry.exists());
  assert!(object.join("desktop.json").is_file());
  let cache = store
    .updater_root()
    .join("cache/downloads/desktop")
    .join(&selected.content_id);
  assert!(cache.join("package").is_file());

  #[cfg(unix)]
  assert_eq!(
    fs::canonicalize(&status.launch_entry).unwrap(),
    fs::canonicalize(object.join(payload_name())).unwrap()
  );
  #[cfg(windows)]
  {
    let target = dunce::canonicalize(object.join(payload_name()).join("ctmux-app.exe")).unwrap();
    let link = lnks::Shortcut::load(&status.launch_entry).unwrap();
    assert_eq!(link.target_path.as_deref(), Some(target.as_path()));
    assert_eq!(link.working_dir.as_deref(), target.parent());
    assert!(link.arguments.is_none());
    assert_eq!(link.window_state, lnks::WindowState::Normal);
  }
  fs::remove_dir_all(&object).unwrap();
  assert!(app_status(&home.0, Some(selected.clone())).unwrap().missing);
  update(&home.0, false, None, false).await.unwrap();
  assert_eq!(store.desktop_selection().unwrap(), Some(selected));
  assert!(object.join(payload_name()).exists());
  assert!(
    !app_status(&home.0, store.desktop_selection().unwrap())
      .unwrap()
      .missing
  );
  assert!(!store.root().join("current").exists());
  assert!(!store.root().join("cache").exists());

  fs::remove_dir_all(&object).unwrap();
  with_current_launch_entry(&home.0, |pins| {
    store.prune_all_with_desktop_pins(true, pins)
  })
  .unwrap();
  assert!(store.desktop_selection().unwrap().is_none());
  assert!(fs::symlink_metadata(status.launch_entry).is_err());
  assert!(!cache.exists());
}

#[cfg(target_os = "macos")]
fn fixture_macos_archive(directory: &Path) -> PathBuf {
  let app = directory.join("ctmux.app");
  let contents = app.join("Contents");
  let executable = contents.join("MacOS/ctmux-app");
  fs::create_dir_all(executable.parent().unwrap()).unwrap();
  fs::copy("/usr/bin/true", executable).unwrap();
  fs::write(
    contents.join("Info.plist"),
    br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.tokn-ai.ctl.ctmux</string>
<key>CFBundleExecutable</key><string>ctmux-app</string>
<key>CFBundleShortVersionString</key><string>0.1.4</string>
</dict></plist>"#,
  )
  .unwrap();
  let archive = directory.join("fixture.tar.gz");
  let status = std::process::Command::new("/usr/bin/tar")
    .args(["-czf"])
    .arg(&archive)
    .arg("-C")
    .arg(directory)
    .arg("ctmux.app")
    .status()
    .unwrap();
  assert!(status.success());
  archive
}
