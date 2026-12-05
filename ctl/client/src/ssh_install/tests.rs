use super::*;

const VALID_PROGRESS: &[u8] = b"ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 5\nctl-install-progress-v1 receiving 10\nctl-install-progress-v1 extracting\nctl-install-progress-v1 checking ctl-agent\nctl-install-progress-v1 checking ctmuxd\nctl-install-progress-v1 checking ctl-taskd\nctl-install-progress-v1 checking ctld\nctl-install-progress-v1 activating\nctl-install-v1\n";

#[cfg(unix)]
const PREPARATION_UPDATER_FIXTURE: &str = r#"#!/bin/sh
if [ "$1" = installation-layout-version ]; then printf '__LAYOUT_VERSION__\n'; exit 0; fi
printf '%s\n' "$1" >> "$HOME/calls"
case "$1" in
  prepare-install)
    cat > "$HOME/preparation-input"
    printf 'preparation output\n'
    printf 'preparation diagnostic\n' >&2
    exit "$PREPARATION_CODE";;
  catalog-json)
    cat > "$HOME/catalog-input"
    exit "$PROBE_CODE";;
  *)
    printf '%s\n' "$@" > "$HOME/arguments"
    cat > "$HOME/archive";;
esac
"#;

#[cfg(unix)]
#[tokio::test]
async fn updater_preparation_preserves_archive_input_and_only_falls_back_for_old_clap() {
  use std::os::unix::fs::PermissionsExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let home = fixture.directory.join("origin-home");
  let manager = home.join(".tokn/ctl/bin/ctlup");
  std::fs::create_dir_all(manager.parent().unwrap()).unwrap();
  let fixture_script = PREPARATION_UPDATER_FIXTURE.replace(
    "__LAYOUT_VERSION__",
    &ctl_core::installations::DEVELOPMENT_LAYOUT_VERSION.to_string(),
  );
  std::fs::write(&manager, fixture_script).unwrap();
  std::fs::set_permissions(&manager, std::fs::Permissions::from_mode(0o700)).unwrap();
  let origin = ctl_core::installations::CatalogOrigin {
    channel: "nightly".into(),
    publication_id: Some("one".into()),
    built_at: None,
  };
  let encoded = crate::installation::encode_catalog_origin(&origin).unwrap();
  for operation in ["install-archive", "activate-installed aaaaaaaa"] {
    for selected_origin in [None, Some(&origin)] {
      for (preparation_code, probe_code) in [(0, 0), (2, 2), (2, 0), (0, 2), (7, 0), (0, 7)] {
        let mut command = Command::new("sh");
        command
          .args([
            "-c",
            &unix_updater_invocation(operation, selected_origin, false).unwrap(),
          ])
          .env("HOME", &home)
          .env("PREPARATION_CODE", preparation_code.to_string())
          .env("PROBE_CODE", probe_code.to_string());
        let (status, stdout, stderr) = run_updater_command(command, b"archive\x00bytes", |_| {})
          .await
          .unwrap();
        assert_eq!(stdout, b"");
        let preparation_input = std::fs::read(home.join("preparation-input")).unwrap();
        assert_eq!(preparation_input, b"");
        let mut expected_calls = vec!["prepare-install"];
        if preparation_code != 7 && selected_origin.is_some() {
          expected_calls.push("catalog-json");
          let catalog_input = std::fs::read(home.join("catalog-input")).unwrap();
          assert_eq!(catalog_input, b"");
        }
        if preparation_code == 7 || (selected_origin.is_some() && probe_code == 7) {
          assert_eq!(status.code(), Some(7));
          assert!(!home.join("arguments").exists());
          assert!(!home.join("archive").exists());
          if preparation_code == 7 {
            assert!(String::from_utf8_lossy(&stderr).contains("preparation diagnostic"));
          }
        } else {
          assert!(status.success());
          assert_eq!(stderr, b"");
          expected_calls.push(operation.split_whitespace().next().unwrap());
          let mut expected = operation.split_whitespace().collect::<Vec<_>>().join("\n");
          if selected_origin.is_some() && probe_code == 0 {
            expected.push_str("\n--origin-hex\n");
            expected.push_str(&encoded);
          }
          expected.push('\n');
          assert_eq!(
            std::fs::read_to_string(home.join("arguments")).unwrap(),
            expected
          );
          assert_eq!(
            std::fs::read(home.join("archive")).unwrap(),
            b"archive\x00bytes"
          );
        }
        assert_eq!(
          std::fs::read_to_string(home.join("calls")).unwrap(),
          expected_calls.join("\n") + "\n"
        );
        for name in [
          "calls",
          "preparation-input",
          "catalog-input",
          "arguments",
          "archive",
        ] {
          let path = home.join(name);
          if path.exists() {
            std::fs::remove_file(path).unwrap();
          }
        }
      }
    }
  }
}

#[cfg(unix)]
#[tokio::test]
async fn updater_bootstrap_verifies_bytes_and_executable_before_replacing_the_manager() {
  use std::os::unix::fs::{PermissionsExt as _, symlink};
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let home = fixture.directory.join("home");
  let binary = home.join(".tokn/ctl/bin/ctlup");
  let launcher = binary.with_file_name(".ctl-launcher");
  let updater = r#"#!/bin/sh
case "$1" in
  --component-info) exit 0;;
  --version) printf 'ctlup 0.0.0\n';;
  installation-layout-version) printf '__LAYOUT_VERSION__\n';;
  updater-channel-tracked) test -f "$HOME/tracked";;
  updater-digest)
    touch "$HOME/probed"
    if command -v sha256sum >/dev/null 2>&1; then hash=$(sha256sum "$0"); else hash=$(shasum -a 256 "$0"); fi
    printf '%s\n' "${hash%% *}";;
  install-manager)
    destination="$HOME/.tokn/ctl/bin/ctlup"
    if [ -L "$destination" ]; then [ "$(readlink "$destination")" = .ctl-launcher ] || exit 1; fi
    mkdir -p "${destination%/*}"
    cp "$0" "${destination%/*}/.ctl-launcher"
    if [ ! -L "$destination" ]; then ln -s .ctl-launcher "$destination"; fi;;
  *) exit 1;;
esac
"#
  .replace(
    "__LAYOUT_VERSION__",
    &ctl_core::installations::DEVELOPMENT_LAYOUT_VERSION.to_string(),
  );
  let updater = updater.as_bytes();
  let run = |script: String| {
    let mut command = Command::new("sh");
    command.args(["-c", &script]).env("HOME", &home);
    command
  };
  let (status, _, _) = run_updater_command(
    run(updater_bootstrap_script(updater, true).unwrap()),
    &[],
    |_| panic!("an updater probe should not report upload progress"),
  )
  .await
  .unwrap();
  assert_eq!(status.code(), Some(10));
  assert!(!home.join(".tokn").exists());
  let (status, stdout, stderr) = run_updater_command(
    run(updater_bootstrap_script(updater, false).unwrap()),
    updater,
    |_| {},
  )
  .await
  .unwrap();
  require_updater_success(status, &stdout, &stderr, b"ctlup-bootstrap-v1\n").unwrap();
  assert_eq!(std::fs::read(&binary).unwrap(), updater);
  let (status, stdout, stderr) = run_updater_command(
    run(updater_bootstrap_script(updater, true).unwrap()),
    &[],
    |_| panic!("an updater probe should not report upload progress"),
  )
  .await
  .unwrap();
  require_updater_success(status, &stdout, &stderr, b"ctlup-bootstrap-v1\n").unwrap();
  assert!(home.join("probed").exists());
  std::fs::remove_file(home.join("probed")).unwrap();
  assert_eq!(
    std::fs::metadata(&binary).unwrap().permissions().mode() & 0o777,
    0o700
  );

  let other = b"#!/bin/sh\nexit 9\n";
  let (status, _, _) = run_updater_command(
    run(updater_bootstrap_script(other, true).unwrap()),
    &[],
    |_| {},
  )
  .await
  .unwrap();
  assert_eq!(status.code(), Some(10));
  std::fs::remove_file(home.join("probed")).unwrap();
  std::fs::write(home.join("tracked"), b"").unwrap();
  let (status, stdout, stderr) = run_updater_command(
    run(updater_bootstrap_script(other, true).unwrap()),
    &[],
    |_| panic!("a tracked updater should not report upload progress"),
  )
  .await
  .unwrap();
  require_updater_success(status, &stdout, &stderr, b"ctlup-bootstrap-v1\n").unwrap();
  assert!(!home.join("probed").exists());
  // If a channel was selected after preflight, the uploaded sidecar is unused.
  let (status, stdout, stderr) = run_updater_command(
    run(updater_bootstrap_script(other, false).unwrap()),
    other,
    |_| {},
  )
  .await
  .unwrap();
  require_updater_success(status, &stdout, &stderr, b"ctlup-bootstrap-v1\n").unwrap();
  assert_eq!(std::fs::read(&binary).unwrap(), updater);
  std::fs::remove_file(home.join("tracked")).unwrap();

  for (script, input) in [
    (
      updater_bootstrap_script(updater, false).unwrap(),
      b"corrupt upload".as_slice(),
    ),
    (
      updater_bootstrap_script(b"#!/bin/sh\nexit 9\n", false).unwrap(),
      b"#!/bin/sh\nexit 9\n".as_slice(),
    ),
  ] {
    let (status, _, _) = run_updater_command(run(script), input, |_| {})
      .await
      .unwrap();
    assert!(!status.success());
    assert_eq!(std::fs::read(&binary).unwrap(), updater);
    assert_eq!(
      std::fs::read_dir(binary.parent().unwrap()).unwrap().count(),
      2
    );
  }
  std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o770)).unwrap();
  let (status, _, _) = run_updater_command(
    run(updater_bootstrap_script(updater, true).unwrap()),
    &[],
    |_| {},
  )
  .await
  .unwrap();
  assert_eq!(status.code(), Some(1));
  assert!(!home.join("probed").exists());

  std::fs::remove_file(&binary).unwrap();
  let outside = fixture.directory.join("outside");
  std::fs::write(&outside, updater).unwrap();
  std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o700)).unwrap();
  symlink(&outside, &binary).unwrap();
  let (status, _, _) = run_updater_command(
    run(updater_bootstrap_script(updater, true).unwrap()),
    &[],
    |_| {},
  )
  .await
  .unwrap();
  assert_eq!(status.code(), Some(1));
  assert!(!home.join("probed").exists());
  let (status, _, _) = run_updater_command(
    run(updater_bootstrap_script(updater, false).unwrap()),
    updater,
    |_| {},
  )
  .await
  .unwrap();
  assert!(!status.success());
  assert_eq!(std::fs::read(&outside).unwrap(), updater);
}

#[cfg(unix)]
#[tokio::test]
async fn bootstrap_protects_checkout_metadata_from_an_older_updater() {
  use std::os::unix::fs::PermissionsExt as _;

  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let home = fixture.directory.join("home");
  let root = home.join(".tokn/ctl");
  let manager = root.join("bin/ctlup");
  let old = "#!/bin/sh\ncase \"$1\" in --component-info) exit 0;; --version) printf 'ctlup 0.0.0\\n';; *) exit 2;; esac\n";
  let compatible = format!(
    "#!/bin/sh\nif [ \"$1\" = installation-layout-version ]; then printf '%s\\n' {}; exit; fi\n{}",
    ctl_core::installations::DEVELOPMENT_LAYOUT_VERSION,
    old.lines().nth(1).unwrap()
  );
  std::fs::create_dir_all(manager.parent().unwrap()).unwrap();
  std::fs::write(&manager, &compatible).unwrap();
  std::fs::set_permissions(&manager, std::fs::Permissions::from_mode(0o700)).unwrap();

  for metadata in ["development.json", ".development-transaction.json"] {
    let marker = root.join(metadata);
    let mut command = Command::new("sh");
    command
      .args([
        "-c",
        &updater_bootstrap_script(old.as_bytes(), false).unwrap(),
      ])
      .env("HOME", &home);
    std::fs::write(&marker, b"{}").unwrap();
    let (status, stdout, stderr) = run_updater_command(command, old.as_bytes(), |_| {})
      .await
      .unwrap();
    assert_eq!(status.code(), Some(1));
    assert_eq!(stdout, b"");
    assert!(String::from_utf8_lossy(&stderr).contains("cannot use this installation layout"));
    assert_eq!(std::fs::read(&manager).unwrap(), compatible.as_bytes());
    assert_eq!(std::fs::read(&marker).unwrap(), b"{}");
    std::fs::remove_file(marker).unwrap();
  }
}

#[cfg(unix)]
#[tokio::test]
async fn updater_upload_reports_partial_input_before_checking() {
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;

  let mut command = Command::new("sh");
  command.args(["-c", "cat >/dev/null"]);
  let input = vec![0; 128 * 1024 + 1];
  let total = input.len() as u64;
  let events = Mutex::new(Vec::new());
  let (status, _, _) = run_updater_command(command, &input, |event| {
    events.lock().unwrap().push(event);
  })
  .await
  .unwrap();
  assert!(status.success());
  let mut events = events.into_inner().unwrap();
  assert_eq!(events.pop(), Some(RemoteInstallEvent::CheckingUpdater));
  let bytes: Vec<_> = events
    .into_iter()
    .map(|event| match event {
      RemoteInstallEvent::SendingUpdater {
        sent_bytes,
        total_bytes,
      } => {
        assert_eq!(total_bytes, total);
        sent_bytes
      }
      other => panic!("unexpected updater progress {other:?}"),
    })
    .collect();
  assert_eq!(bytes.first(), Some(&0));
  assert_eq!(bytes.last(), Some(&total));
  assert!(bytes.len() > 2);
  assert!(bytes.windows(2).all(|pair| pair[0] < pair[1]));
}

#[cfg(unix)]
#[tokio::test]
async fn updater_control_retains_a_marker_after_bounded_shell_startup_output() {
  let output = [vec![b'x'; 32 * 1024], b"ctlup-bootstrap-v1\n".to_vec()].concat();
  let mut input = output.as_slice();
  assert_eq!(read_updater_output(&mut input).await.unwrap(), output);
  let oversized = vec![b'x'; 64 * 1024 + 1];
  let mut input = oversized.as_slice();
  assert_eq!(
    read_updater_output(&mut input).await.unwrap_err().kind(),
    io::ErrorKind::InvalidData
  );
}

#[test]
fn bundle_ids_cannot_change_the_fixed_script_or_installation_path() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire_blocking();
  for bundle_id in ["", "../escape", "v1/release", "line\nbreak", "$(whoami)"] {
    assert!(matches!(
      install_script(bundle_id, 12),
      Err(CoreError::InvalidAgentBundleId(_))
    ));
  }
  assert!(install_script("0.1.0-dev.0123456789ab", 12).is_ok());
}

#[tokio::test]
async fn progress_requires_monotonic_receiver_bytes_and_complete_upload() {
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let events = Mutex::new(Vec::new());
  read_progress(VALID_PROGRESS, 10, &|event| {
    events.lock().unwrap().push(event);
  })
  .await
  .unwrap();
  assert_eq!(
    events.lock().unwrap()[2],
    RemoteInstallEvent::Receiving { received_bytes: 10 }
  );
  for invalid in [
    "ctl-install-progress-v1 receiving 11\nctl-install-v1\n",
    "ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 10\nctl-install-progress-v1 receiving 11\nctl-install-v1\n",
    "ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 10\nctl-install-progress-v1 receiving 9\nctl-install-v1\n",
    "ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 5\nctl-install-progress-v1 receiving 4\nctl-install-v1\n",
    "ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 5\nctl-install-progress-v1 extracting\nctl-install-v1\n",
    "ctl-install-progress-v1 receiving 0\nctl-install-progress-v1 receiving 10\n",
    "banner\nctl-install-progress-v1 receiving 10\nctl-install-v1\n",
  ] {
    assert!(
      read_progress(invalid.as_bytes(), 10, &|_| {})
        .await
        .is_err()
    );
  }
  assert!(
    read_progress(&vec![b'x'; 16_384][..], 10, &|_| {})
      .await
      .is_err()
  );
}

#[tokio::test]
async fn progress_accepts_startup_output_only_before_the_initial_marker() {
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for startup in [
    b"Welcome to the server\n".as_slice(),
    b"\x1b[32mstartup without a final newline\x1b[0m".as_slice(),
    b"\xff\x80\0startup output\n".as_slice(),
  ] {
    let output = [startup, VALID_PROGRESS].concat();
    let events = Mutex::new(Vec::new());
    read_progress(&output[..], 10, &|event| events.lock().unwrap().push(event))
      .await
      .unwrap();
    let events = events.into_inner().unwrap();
    assert_eq!(
      events.first(),
      Some(&RemoteInstallEvent::Receiving { received_bytes: 0 })
    );
    assert_eq!(events.last(), Some(&RemoteInstallEvent::Complete));
    assert_eq!(events.len(), 10);
  }

  for late_noise in [
    b"banner\n".as_slice(),
    b"\xff\0\n".as_slice(),
    b"ctl-install-progress-v2 receiving 0\n".as_slice(),
  ] {
    let output = [INITIAL_PROGRESS_MARKER, late_noise, VALID_PROGRESS].concat();
    assert_eq!(
      read_progress(&output[..], 10, &|_| {})
        .await
        .unwrap_err()
        .kind(),
      io::ErrorKind::InvalidData
    );
  }
}

#[tokio::test]
async fn progress_rejects_missing_or_unsupported_initial_markers() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for invalid in [
    b"ctl-install-progress-v1 receiving 5\n".as_slice(),
    b"ctl-install-progress-v2 receiving 0\n".as_slice(),
    b"ctl-install-v1\n".as_slice(),
    b"ctl-install-progress-v1 receiving 0".as_slice(),
    b"shell startup only\n".as_slice(),
  ] {
    let events = std::sync::Mutex::new(Vec::new());
    assert!(
      read_progress(invalid, 10, &|event| events.lock().unwrap().push(event))
        .await
        .is_err()
    );
    assert_eq!(events.into_inner().unwrap(), []);
  }
}

#[tokio::test]
async fn progress_drains_output_after_the_startup_limit_is_exceeded() {
  use tokio::io::AsyncWriteExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let (mut writer, reader) = tokio::io::duplex(64);
  let write = tokio::spawn(async move {
    writer.write_all(&vec![b'x'; 128 * 1024]).await.unwrap();
    writer.write_all(VALID_PROGRESS).await.unwrap();
  });
  let result = tokio::time::timeout(
    std::time::Duration::from_secs(5),
    read_progress(reader, 10, &|_| {}),
  )
  .await
  .expect("invalid startup must drain stdout so the writer can finish");
  assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
  write.await.unwrap();
}

#[cfg(unix)]
struct BundleFixture {
  directory: std::path::PathBuf,
  archive: Vec<u8>,
}

#[cfg(unix)]
impl BundleFixture {
  fn new() -> Self {
    let directory = std::env::temp_dir().join(format!(
      "ctl-client-install-{}",
      uuid::Uuid::new_v4().simple()
    ));
    let source = directory.join("source");
    std::fs::create_dir_all(&source).unwrap();
    for binary in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"] {
      std::fs::write(source.join(binary), binary).unwrap();
    }
    let mut fixture = Self {
      directory,
      archive: Vec::new(),
    };
    fixture.rebuild_archive();
    fixture
  }

  fn rebuild_archive(&mut self) {
    let source = self.directory.join("source");
    let archive = self.directory.join("bundle.tar.gz");
    let mut files = vec!["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"];
    if source.join("manifest.json").exists() {
      files.push("manifest.json");
    }
    assert!(
      std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(source)
        .args(files)
        .status()
        .unwrap()
        .success()
    );
    self.archive = std::fs::read(archive).unwrap();
  }

  async fn install(&self, bundle_id: &str) -> Result<(), CoreError> {
    tokio::time::timeout(
      std::time::Duration::from_secs(10),
      run_install_command(
        self.command_for(bundle_id, self.archive.len()),
        &self.archive,
        |_| {},
      ),
    )
    .await
    .unwrap()
  }

  fn assert_staging_clean(&self) {
    let base = self.directory.join("home/.tokn/ctl");
    for directory in [&base, &base.join("versions")] {
      for entry in std::fs::read_dir(directory).unwrap() {
        let name = entry.unwrap().file_name();
        let name = name.to_str().unwrap();
        assert!(!name.starts_with(".install-"), "left staging entry {name}");
        assert!(
          !name.starts_with(".current-"),
          "left activation entry {name}"
        );
      }
    }
  }

  fn command(&self, expected_bytes: usize) -> Command {
    self.command_for("0.1.0-test", expected_bytes)
  }

  fn command_for(&self, bundle_id: &str, expected_bytes: usize) -> Command {
    self.command_with_startup(bundle_id, expected_bytes, "")
  }

  fn command_with_startup(&self, bundle_id: &str, expected_bytes: usize, startup: &str) -> Command {
    let script = format!(
      "printf '%s' \"$CTL_INSTALL_TEST_STARTUP\"; {}",
      install_script(bundle_id, expected_bytes).unwrap()
    );
    let mut command = Command::new("sh");
    command
      .args(["-c", &script])
      .env("CTL_INSTALL_TEST_STARTUP", startup)
      .env("HOME", self.directory.join("home"))
      .env("XDG_DATA_HOME", self.directory.join("unused-data"));
    command
  }
}

#[cfg(unix)]
#[tokio::test]
async fn unix_account_guard_accepts_only_the_pinned_id_and_optional_line_endings() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let account_home = fixture.directory.join("home");
  let identity = account_home.join(".tokn/ctl/remote-id");
  std::fs::create_dir_all(identity.parent().unwrap()).unwrap();
  let expected = "11111111-1111-4111-8111-111111111111";
  let guard = unix_account_guard(Some(expected)).unwrap();
  let script = format!("set -eu\n{guard}printf '%s' \"$1\"");
  let max_endings = "\n".repeat(ctl_proto::MAX_REMOTE_ID_FILE_BYTES - expected.len());
  for (value, allowed) in [
    (expected.to_owned(), true),
    (format!("{expected}\n\n\r\n"), true),
    (format!("{expected}{max_endings}"), true),
    (format!("{expected}{max_endings}\n"), false),
    (format!("{expected}\r"), false),
    (format!("{expected}\n\t"), false),
    (format!("{expected}\0\n"), false),
    (format!("{expected}\n{expected}"), false),
    ("22222222-2222-4222-8222-222222222222\n".to_owned(), false),
  ] {
    std::fs::write(&identity, &value).unwrap();
    let output = Command::new("sh")
      .args(["-c", &script, "sh", "mutation"])
      .env("HOME", &account_home)
      .output()
      .await
      .unwrap();
    assert_eq!(output.status.success(), allowed, "{value:?}");
    if allowed {
      assert_eq!(output.stdout, b"mutation");
    } else {
      assert_eq!(output.stdout, b"");
      assert_eq!(output.stderr, b"The SSH account identity changed.\n");
    }
    assert_eq!(std::fs::read_to_string(&identity).unwrap(), value);
  }
}

#[cfg(unix)]
#[tokio::test]
async fn receiver_progress_is_valid_before_the_background_writer_starts() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for script in [
    install_script("0.1.0-test", 5).unwrap(),
    AGENT_INSTALL_COMMAND.replace("__BUNDLE_TARGET__", ctl_core::paths::native_target()),
  ] {
    for create_first in [true, false] {
      let fixture = BundleFixture::new();
      // Hold the receiver until the first count has been read. This deliberately
      // exercises the parent running before the child opens its output file.
      let transfer = script
      .split("test \"$received\" -eq")
      .next()
      .unwrap()
      .replace(
        "cat <&3 > \"$archive\" &",
        "(while [ ! -f \"$temporary/counted\" ]; do sleep 0.01; done; cat <&3 > \"$archive\") &",
      )
      .replace(
        "  printf 'ctl-install-progress-v1 receiving %s\\n' \"$received\"",
        "  : > \"$temporary/counted\"\n  printf 'ctl-install-progress-v1 receiving %s\\n' \"$received\"",
      );
      let script = format!(
        "{transfer}\nprintf 'ctl-install-progress-v1 receiving %s\\n' \"$received\"\nprintf 'ctl-install-progress-v1 extracting\\nctl-install-progress-v1 checking ctl-agent\\nctl-install-progress-v1 activating\\nctl-install-v1\\n'"
      );
      let script = if create_first {
        script
      } else {
        // Negative control: the original race must fail, not pass accidentally.
        script.replace(": > \"$archive\"", ":")
      };
      let mut command = Command::new("sh");
      command
        .args(["-c", &script])
        .env("HOME", fixture.directory.join("home"));
      let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        run_package_install(command, b"hello", &["ctl-agent"], |_| {}),
      )
      .await
      .unwrap();
      if create_first {
        result.unwrap();
      } else {
        assert!(
          matches!(result, Err(CoreError::ReadSshCommand(error)) if error.kind() == io::ErrorKind::InvalidData)
        );
      }
    }
  }
}

#[cfg(unix)]
#[tokio::test]
async fn installer_activates_components_despite_shell_startup_output() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_install_command(
      fixture.command_with_startup(
        "0.1.0-test",
        fixture.archive.len(),
        "Welcome to this server\n\x1b[32mloading profile\x1b[0m",
      ),
      &fixture.archive,
      |_| {},
    ),
  )
  .await
  .unwrap()
  .unwrap();
  assert_eq!(
    std::fs::read_link(fixture.directory.join("home/.tokn/ctl/current")).unwrap(),
    std::path::PathBuf::from("versions/0.1.0-test")
  );
}

#[cfg(unix)]
impl Drop for BundleFixture {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.directory);
  }
}

#[cfg(unix)]
#[tokio::test]
async fn installer_replaces_an_existing_current_directory_symlink() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let base = fixture.directory.join("home/.tokn/ctl");
  let old = base.join("versions/0.1.0-old");
  std::fs::create_dir_all(&old).unwrap();
  std::os::unix::fs::symlink("versions/0.1.0-old", base.join("current")).unwrap();

  run_install_command(
    fixture.command_for("0.1.0-new", fixture.archive.len()),
    &fixture.archive,
    |_| {},
  )
  .await
  .unwrap();

  assert_eq!(
    std::fs::read_link(base.join("current")).unwrap(),
    std::path::PathBuf::from("versions/0.1.0-new")
  );
  assert_eq!(std::fs::read_dir(old).unwrap().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn installer_reuses_identical_existing_components_without_replacing_files() {
  use std::os::unix::fs::MetadataExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for manifest in [None, Some("matching manifest")] {
    let mut fixture = BundleFixture::new();
    if let Some(manifest) = manifest {
      std::fs::write(fixture.directory.join("source/manifest.json"), manifest).unwrap();
      fixture.rebuild_archive();
    }
    fixture.install("0.1.0-test").await.unwrap();
    let destination = fixture.directory.join("home/.tokn/ctl/versions/0.1.0-test");
    let inodes: Vec<_> = ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"]
      .iter()
      .map(|binary| std::fs::metadata(destination.join(binary)).unwrap().ino())
      .collect();
    fixture.install("0.1.0-test").await.unwrap();
    for (binary, inode) in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"]
      .iter()
      .zip(inodes)
    {
      assert_eq!(
        std::fs::metadata(destination.join(binary)).unwrap().ino(),
        inode
      );
      assert_eq!(
        std::fs::read_to_string(destination.join(binary)).unwrap(),
        *binary
      );
    }
    if let Some(manifest) = manifest {
      assert_eq!(
        std::fs::read_to_string(destination.join("manifest.json")).unwrap(),
        manifest
      );
    }
    fixture.assert_staging_clean();
  }
}

#[cfg(unix)]
#[tokio::test]
async fn installer_rejects_differing_same_id_components_without_activation() {
  use std::os::unix::fs::MetadataExt as _;
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for binary in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"] {
    let mut fixture = BundleFixture::new();
    fixture.install("0.1.0-test").await.unwrap();
    fixture.install("0.1.0-active").await.unwrap();
    let base = fixture.directory.join("home/.tokn/ctl");
    let destination = base.join("versions/0.1.0-test");
    let inode = std::fs::metadata(destination.join(binary)).unwrap().ino();
    std::fs::write(
      fixture.directory.join("source").join(binary),
      "different build",
    )
    .unwrap();
    fixture.rebuild_archive();
    let events = Mutex::new(Vec::new());
    let result = tokio::time::timeout(
      std::time::Duration::from_secs(10),
      run_install_command(
        fixture.command(fixture.archive.len()),
        &fixture.archive,
        |event| events.lock().unwrap().push(event),
      ),
    )
    .await
    .unwrap();
    assert!(matches!(
      result,
      Err(CoreError::SshCommandFailed { diagnostic, .. })
        if diagnostic.contains("already exists with different") && diagnostic.contains(binary)
    ));
    let events = events.into_inner().unwrap();
    assert!(!events.contains(&RemoteInstallEvent::Activating));
    assert!(!events.contains(&RemoteInstallEvent::Complete));
    assert_eq!(
      std::fs::read_link(base.join("current")).unwrap(),
      std::path::PathBuf::from("versions/0.1.0-active")
    );
    assert_eq!(
      std::fs::metadata(destination.join(binary)).unwrap().ino(),
      inode
    );
    for component in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"] {
      assert_eq!(
        std::fs::read_to_string(destination.join(component)).unwrap(),
        component
      );
    }
    fixture.assert_staging_clean();
  }
}

#[cfg(unix)]
#[tokio::test]
async fn installer_rejects_differing_or_missing_same_id_manifests() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  for (original, replacement) in [
    (Some("original manifest"), Some("different manifest")),
    (Some("original manifest"), None),
    (None, Some("provided manifest")),
  ] {
    let mut fixture = BundleFixture::new();
    let source = fixture.directory.join("source/manifest.json");
    if let Some(manifest) = original {
      std::fs::write(&source, manifest).unwrap();
      fixture.rebuild_archive();
    }
    fixture.install("0.1.0-test").await.unwrap();
    if let Some(manifest) = replacement {
      std::fs::write(&source, manifest).unwrap();
    } else {
      std::fs::remove_file(&source).unwrap();
    }
    fixture.rebuild_archive();
    assert!(matches!(
      fixture.install("0.1.0-test").await,
      Err(CoreError::SshCommandFailed { diagnostic, .. })
        if diagnostic.contains("already exists with different manifest.json")
    ));
    let base = fixture.directory.join("home/.tokn/ctl");
    assert_eq!(
      std::fs::read_link(base.join("current")).unwrap(),
      std::path::PathBuf::from("versions/0.1.0-test")
    );
    let manifest = base.join("versions/0.1.0-test/manifest.json");
    match original {
      Some(original) => assert_eq!(std::fs::read_to_string(manifest).unwrap(), original),
      None => assert!(!manifest.exists()),
    }
    fixture.assert_staging_clean();
  }
}

#[cfg(unix)]
#[tokio::test]
async fn installer_reports_receiver_progress_and_activates_executable_components() {
  use std::os::unix::fs::PermissionsExt as _;
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let events = Mutex::new(Vec::new());
  let identity_path = fixture.directory.join("home/.tokn/ctl/remote-id");
  std::fs::create_dir_all(identity_path.parent().unwrap()).unwrap();
  let remote_id = uuid::Uuid::new_v4().to_string();
  std::fs::write(&identity_path, &remote_id).unwrap();
  tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_install_command(
      fixture.command(fixture.archive.len()),
      &fixture.archive,
      |event| events.lock().unwrap().push(event),
    ),
  )
  .await
  .unwrap()
  .unwrap();
  let events = events.into_inner().unwrap();
  assert_eq!(
    events.first(),
    Some(&RemoteInstallEvent::Receiving { received_bytes: 0 })
  );
  assert!(events.contains(&RemoteInstallEvent::Receiving {
    received_bytes: fixture.archive.len() as u64
  }));
  assert!(events.contains(&RemoteInstallEvent::Extracting));
  assert_eq!(events.last(), Some(&RemoteInstallEvent::Complete));
  assert_eq!(std::fs::read_to_string(identity_path).unwrap(), remote_id);
  assert!(!fixture.directory.join("unused-data").exists());
  let current = fixture.directory.join("home/.tokn/ctl/current");
  assert_eq!(
    std::fs::read_link(&current).unwrap(),
    std::path::PathBuf::from("versions/0.1.0-test")
  );
  for binary in ["ctl-agent", "ctmuxd", "ctl-taskd", "ctld"] {
    assert!(events.contains(&RemoteInstallEvent::Checking { file_name: binary }));
    assert_eq!(
      std::fs::read_to_string(current.join(binary)).unwrap(),
      binary
    );
    assert_eq!(
      std::fs::metadata(current.join(binary))
        .unwrap()
        .permissions()
        .mode()
        & 0o777,
      0o700
    );
  }
}

#[cfg(unix)]
#[tokio::test]
async fn truncated_upload_does_not_activate_and_cleans_temporary_files() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let result = tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_install_command(
      fixture.command(fixture.archive.len() + 1),
      &fixture.archive,
      |_| {},
    ),
  )
  .await
  .unwrap();
  assert!(matches!(result, Err(CoreError::SshCommandFailed { .. })));
  assert!(!fixture.directory.join("home/.tokn/ctl/current").exists());
  assert_eq!(
    std::fs::read_dir(fixture.directory.join("home/.tokn/ctl/versions"))
      .unwrap()
      .count(),
    0
  );
}

#[cfg(unix)]
#[tokio::test]
async fn early_remote_failure_preserves_diagnostics_instead_of_broken_pipe() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut command = Command::new("sh");
  command.args(["-c", "printf 'Permission denied by fixture' >&2; exit 1"]);
  let result = run_install_command(command, &vec![0; 1024 * 1024], |_| {}).await;
  assert!(
    matches!(result, Err(CoreError::SshCommandFailed { diagnostic, .. }) if diagnostic.contains("Permission denied"))
  );
}

#[cfg(unix)]
#[tokio::test]
async fn silent_installer_failure_has_a_nonempty_diagnostic() {
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let mut command = Command::new("sh");
  command.args(["-c", "exit 1"]);
  let result = run_install_command(command, &vec![0; 1024 * 1024], |_| {}).await;
  assert!(matches!(result,
    Err(CoreError::SshCommandFailed { diagnostic, .. })
      if diagnostic == "remote component installer exited without reporting a reason"
  ));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn both_installers_use_posix_permissions_from_a_zsh_login_shell() {
  use crate::remote_bundle::compatibility::tests::Fixture;
  use ctl_core::bundles::Source;
  use std::os::unix::fs::PermissionsExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let import_home = fixture.directory.join("import-home");
  let bundle = crate::components::import_remote(
    &import_home,
    &Fixture::new("0.0.9", &"b".repeat(40)).bundle(),
    "aarch64-apple-darwin",
    Source::Ci,
  )
  .unwrap();
  // Both the outer launcher and the agent's nested companion argument must
  // preserve quotes and spaces. No fixture binary is executed during install.
  let home = fixture.directory.join("home with 'quotes'");
  std::fs::create_dir(&home).unwrap();
  std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
  let command = |script: &str| {
    let mut command = Command::new("/bin/zsh");
    command
      .args(["-f", "-c", &posix_install_command(script)])
      .env("HOME", &home);
    command
  };
  let upload = crate::components::upload_bundle(&bundle).unwrap();
  let (script, _) = installation_script(&upload.bundle_id, &upload.archive).unwrap();
  tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_install_command(command(&script), &upload.archive, |_| {}),
  )
  .await
  .unwrap()
  .unwrap();
  let current = home.join(".tokn/ctl/current");
  let original = std::fs::canonicalize(&current).unwrap();
  assert_eq!(
    ctl_core::bundles::Bundle::open(&original).unwrap().manifest,
    bundle.manifest
  );
  let archive = crate::component_update::agent_archive(&bundle).unwrap();
  let script = agent_script(&archive, Some(&original)).unwrap();
  tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_package_install(command(&script), &archive, &["ctl-agent"], |_| {}),
  )
  .await
  .unwrap()
  .unwrap();
  assert!(current.join("agent-source.json").is_file());
  for name in ["ctmuxd", "ctl-taskd", "ctld"] {
    assert_eq!(
      std::fs::canonicalize(current.join(name)).unwrap(),
      original.join(name)
    );
  }
  assert!(!home.join(".tokn/ctl/components/.sync-lock").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn both_installers_explain_writable_storage_without_activating() {
  use crate::remote_bundle::compatibility::tests::Fixture;
  use ctl_core::bundles::Source;
  use std::os::unix::fs::PermissionsExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let import_home = fixture.directory.join("import-home");
  let bundle = crate::components::import_remote(
    &import_home,
    &Fixture::new("0.0.9", &"b".repeat(40)).bundle(),
    "aarch64-apple-darwin",
    Source::Ci,
  )
  .unwrap();
  let home = fixture.directory.join("home");
  let tokn = home.join(".tokn");
  std::fs::create_dir_all(&tokn).unwrap();
  std::fs::set_permissions(&tokn, std::fs::Permissions::from_mode(0o770)).unwrap();
  let upload = crate::components::upload_bundle(&bundle).unwrap();
  let agent_archive = crate::component_update::agent_archive(&bundle).unwrap();
  for (script, archive, agent_only) in [
    (
      installation_script(&upload.bundle_id, &upload.archive)
        .unwrap()
        .0,
      upload.archive,
      false,
    ),
    (
      agent_script(&agent_archive, None).unwrap(),
      agent_archive,
      true,
    ),
  ] {
    let mut command = Command::new("sh");
    command
      .args(["-c", &posix_install_command(&script)])
      .env("HOME", &home);
    let result = run_package_install(
      command,
      &archive,
      if agent_only {
        &["ctl-agent"]
      } else {
        Layout::Services.names()
      },
      |_| {},
    )
    .await;
    assert!(matches!(result,
      Err(CoreError::SshCommandFailed { diagnostic, .. })
        if diagnostic.contains("storage directory is writable by group or others") && diagnostic.contains(tokn.to_str().unwrap())
    ));
    assert!(!home.join(".tokn/ctl/current").exists());
    assert!(!home.join(".tokn/ctl/components/.sync-lock").exists());
  }
}

#[cfg(unix)]
#[tokio::test]
async fn agent_installer_reports_progress_before_the_receiver_opens_its_archive() {
  use crate::remote_bundle::compatibility::tests::Fixture;
  use ctl_core::bundles::Source;
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let import_home = fixture.directory.join("import-home");
  std::fs::create_dir(&import_home).unwrap();
  let source = crate::components::import_remote(
    &import_home,
    &Fixture::new("0.0.9", &"b".repeat(40)).bundle(),
    "aarch64-apple-darwin",
    Source::Ci,
  )
  .unwrap();
  let archive = crate::component_update::agent_archive(&source).unwrap();
  // Force the first progress poll to finish before the background receiver
  // opens the archive. The installer must report zero, not an empty count.
  let receiver = "cat <&3 > \"$archive\" &";
  let poll = "  received=$(wc -c < \"$archive\" | tr -d '[:space:]')";
  let script = agent_script(&archive, None).unwrap();
  assert!(script.contains(receiver));
  assert!(script.contains(poll));
  let script = script
    .replace(
      receiver,
      "{ while [ ! -e \"$temporary/poll-started\" ]; do [ -d \"$temporary\" ] || exit 1; sleep 0.01; done; cat <&3 > \"$archive\"; } &",
    )
    .replace(
      poll,
      "  received=$(wc -c < \"$archive\" | tr -d '[:space:]')\n  : > \"$temporary/poll-started\"",
    );
  let mut command = Command::new("sh");
  command
    .args(["-c", &script])
    .env("HOME", fixture.directory.join("home"));
  let events = Mutex::new(Vec::new());
  tokio::time::timeout(
    std::time::Duration::from_secs(10),
    run_package_install(command, &archive, &["ctl-agent"], |event| {
      events.lock().unwrap().push(event);
    }),
  )
  .await
  .unwrap()
  .unwrap();
  let events = events.into_inner().unwrap();
  assert_eq!(
    &events[..2],
    [RemoteInstallEvent::Receiving { received_bytes: 0 }; 2]
  );
  assert!(events.contains(&RemoteInstallEvent::Receiving {
    received_bytes: archive.len() as u64,
  }));
  assert_eq!(events.last(), Some(&RemoteInstallEvent::Complete));
}

#[cfg(unix)]
#[tokio::test]
async fn full_schema3_archive_activates_and_reports_both_clients() {
  use crate::remote_bundle::compatibility::tests::Fixture;
  use std::os::unix::fs::PermissionsExt as _;
  use std::sync::Mutex;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let home = BundleFixture::new();
  let bundle = Fixture::new("0.1.0", &"b".repeat(40))
    .with_clients()
    .bundle();
  let (script, layout) = installation_script(&bundle.bundle_id, &bundle.archive).unwrap();
  assert_eq!(layout, Layout::WithClients);
  let mut command = Command::new("sh");
  command
    .args(["-c", &script])
    .env("HOME", home.directory.join("home"));
  let checked = Mutex::new(Vec::new());
  run_package_install(command, &bundle.archive, layout.names(), |event| {
    if let RemoteInstallEvent::Checking { file_name } = event {
      checked.lock().unwrap().push(file_name);
    }
  })
  .await
  .unwrap();
  assert_eq!(checked.into_inner().unwrap(), layout.names());
  for name in ["ctl", "ctmux"] {
    let path = home.directory.join("home/.tokn/ctl/current").join(name);
    assert_eq!(
      std::fs::read(&path).unwrap(),
      format!("binary fixture {name}").as_bytes()
    );
    assert_ne!(path.metadata().unwrap().permissions().mode() & 0o111, 0);
  }
}

#[cfg(unix)]
#[tokio::test]
async fn managed_installer_uses_the_shared_store_and_preserves_selection_on_damage() {
  use crate::components;
  use crate::remote_bundle::compatibility::tests::Fixture;
  use ctl_core::bundles::Source;
  use std::os::unix::fs::MetadataExt as _;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let import_home = fixture.directory.join("import-home");
  std::fs::create_dir(&import_home).unwrap();
  let bundle = components::import_remote(
    &import_home,
    &Fixture::new("0.0.9", &"b".repeat(40)).bundle(),
    "aarch64-apple-darwin",
    Source::Ci,
  )
  .unwrap();
  let upload = components::upload_bundle(&bundle).unwrap();
  let (script, _) = installation_script(&upload.bundle_id, &upload.archive).unwrap();
  let home = fixture.directory.join("home");
  let command = || {
    let mut command = Command::new("sh");
    command.args(["-c", &script]).env("HOME", &home);
    command
  };
  run_install_command(command(), &upload.archive, |_| {})
    .await
    .unwrap();
  let current = home.join(".tokn/ctl/current");
  let expected = std::path::PathBuf::from(format!(
    "components/bundles/aarch64-apple-darwin/{}",
    bundle.manifest.bundle_id
  ));
  assert_eq!(std::fs::read_link(&current).unwrap(), expected);
  assert!(!home.join(".tokn/ctl/versions").exists());
  let destination = home.join(".tokn/ctl").join(&expected);
  let inode = std::fs::metadata(destination.join("ctl-agent"))
    .unwrap()
    .ino();
  run_install_command(command(), &upload.archive, |_| {})
    .await
    .unwrap();
  assert_eq!(
    std::fs::metadata(destination.join("ctl-agent"))
      .unwrap()
      .ino(),
    inode
  );
  assert_eq!(
    ctl_core::bundles::Bundle::open(&destination)
      .unwrap()
      .manifest,
    bundle.manifest
  );
  let mut damaged = upload.archive.clone();
  damaged[0] ^= 1;
  assert!(
    run_install_command(command(), &damaged, |_| {})
      .await
      .is_err()
  );
  assert_eq!(std::fs::read_link(&current).unwrap(), expected);
  assert!(!home.join(".tokn/ctl/components/.sync-lock").exists());
  assert!(
    !std::fs::read_dir(destination.parent().unwrap())
      .unwrap()
      .any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".install-"))
  );
  std::fs::write(destination.join("bundle.json"), b"modified manifest").unwrap();
  assert!(
    run_install_command(command(), &upload.archive, |_| {})
      .await
      .is_err()
  );
  assert_eq!(std::fs::read_link(&current).unwrap(), expected);
}

#[cfg(unix)]
#[tokio::test]
async fn managed_installer_rejects_symlinked_storage_and_an_active_sync() {
  use crate::components;
  use crate::remote_bundle::compatibility::tests::Fixture;
  use ctl_core::bundles::Source;
  let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let fixture = BundleFixture::new();
  let home = fixture.directory.join("home");
  std::fs::create_dir(&home).unwrap();
  let bundle = components::import_remote(
    &home,
    &Fixture::new("0.0.9", &"b".repeat(40)).bundle(),
    "aarch64-apple-darwin",
    Source::Ci,
  )
  .unwrap();
  let upload = components::upload_bundle(&bundle).unwrap();
  let (script, _) = installation_script(&upload.bundle_id, &upload.archive).unwrap();
  let command = || {
    let mut command = Command::new("sh");
    command.args(["-c", &script]).env("HOME", &home);
    command
  };
  let lock = home.join(".tokn/ctl/components/.sync-lock");
  std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
  std::fs::create_dir(&lock).unwrap();
  assert!(
    matches!(run_install_command(command(), &upload.archive, |_| {}).await,
    Err(CoreError::SshCommandFailed { diagnostic, .. }) if diagnostic.contains("another component sync"))
  );
  assert!(
    lock.exists(),
    "a competing sync cannot remove the lock owner's directory"
  );
  std::fs::remove_dir(lock).unwrap();
  let tokn = home.join(".tokn");
  std::fs::rename(&tokn, home.join("real-tokn")).unwrap();
  std::os::unix::fs::symlink(home.join("real-tokn"), &tokn).unwrap();
  assert!(
    run_install_command(command(), &upload.archive, |_| {})
      .await
      .is_err()
  );
  assert!(!home.join("real-tokn/ctl/current").exists());
}
