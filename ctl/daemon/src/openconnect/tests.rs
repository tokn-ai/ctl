use ctl_ipc::{VpnConnection, VpnSettings};
use zeroize::Zeroizing;

use super::*;

fn saved_connection() -> VpnConnection {
  VpnConnection {
    connection_id: "test".into(),
    name: "Test VPN".into(),
    settings: VpnSettings::Openconnect {
      url: "vpn.example.test".into(),
      username: "test-user".into(),
      password: Zeroizing::new("literal $value='quoted'\\tail#=end".into()),
      auth_method: Some("default_method".into()),
      target_ip: None,
    },
  }
}

#[test]
fn generated_config_preserves_literal_values_without_shell_quoting() {
  let connection = saved_connection();
  let env = Config::from_connection(&connection).unwrap().content;
  let VpnSettings::Openconnect { password, .. } = &connection.settings else {
    unreachable!()
  };
  assert!(
    env
      .lines()
      .any(|line| line == format!("VPN_PASSWORD={}", password.as_str()))
  );
  assert!(env.ends_with("TARGET_IP=\n"));
  assert!(!env.contains("Test VPN"));
  let mut invalid = saved_connection();
  let VpnSettings::Openconnect { password, .. } = &mut invalid.settings else {
    unreachable!()
  };
  password.push('\n');
  assert!(Config::from_connection(&invalid).is_err());
}

#[test]
#[cfg(unix)]
fn engine_search_supports_gui_paths_and_never_searches_relative_directories() {
  let paths = engine_candidates(
    Some(OsStr::new(".:relative:/custom/bin:/custom/bin")),
    Some(Path::new("/home/test")),
  );
  assert_eq!(paths[0], Path::new("/custom/bin/docker"));
  assert!(paths.iter().all(|path| path.is_absolute()));
  assert!(paths.contains(&PathBuf::from("/home/test/.local/bin/docker")));
  assert!(paths.contains(&PathBuf::from("/opt/homebrew/bin/podman")));
  assert_eq!(
    paths
      .iter()
      .filter(|path| **path == Path::new("/custom/bin/docker"))
      .count(),
    1
  );
}

#[cfg(windows)]
#[test]
fn windows_engine_search_uses_native_executables_and_absolute_directories() {
  let paths = engine_candidates(
    Some(OsStr::new(
      r".;relative;C:\Program Files\Docker\resources\bin;C:\custom;C:\custom",
    )),
    Some(Path::new(r"C:\Users\fixture")),
  );
  assert_eq!(
    paths[0],
    Path::new(r"C:\Program Files\Docker\resources\bin\docker.exe")
  );
  assert!(paths.iter().all(|path| path.is_absolute()));
  assert!(paths.contains(&PathBuf::from(r"C:\custom\podman.exe")));
  assert_eq!(paths.len(), 4);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_engine_command_has_no_console_window() {
  let powershell = PathBuf::from(std::env::var_os("SystemRoot").expect("missing SystemRoot"))
    .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
  // Query the window handle without opening a console device in the child.
  let probe = r#"
    $ErrorActionPreference = 'Stop'
    Add-Type -Namespace ConsoleProbe -Name Native -MemberDefinition '
      [DllImport("kernel32.dll")] public static extern IntPtr GetConsoleWindow();
    '
    [ConsoleProbe.Native]::GetConsoleWindow().ToInt64()
  "#;

  let output = timeout(
    Duration::from_secs(30),
    engine_command(&powershell)
      .args(["-NoProfile", "-NonInteractive", "-Command", probe])
      .stderr(Stdio::piped())
      .output(),
  )
  .await
  .expect("console probe timed out")
  .expect("could not run console probe");
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "0");
}

#[test]
fn accepts_only_a_single_nonzero_loopback_port() {
  assert_eq!(
    parse_published_port(br#"{"1080/tcp":[{"HostIp":"127.0.0.1","HostPort":"49152"}]}"#).unwrap(),
    49152
  );
  for invalid in [
    "{}",
    r#"{"1080/tcp":null}"#,
    r#"{"1080/tcp":[]}"#,
    r#"{"1080/tcp":[{"HostIp":"0.0.0.0","HostPort":"49152"}]}"#,
    r#"{"1080/tcp":[{"HostIp":"127.0.0.1","HostPort":"0"}]}"#,
    r#"{"1080/tcp":[{"HostIp":"127.0.0.1","HostPort":"65536"}]}"#,
    r#"{"1080/tcp":[{"HostIp":"127.0.0.1","HostPort":"49152"},{"HostIp":"::1","HostPort":"49152"}]}"#,
  ] {
    assert!(parse_published_port(invalid.as_bytes()).is_err());
  }
}

#[cfg(unix)]
mod engine {
  use super::*;
  use rustix::process::{Pid, Signal, kill_process};
  use std::fs;
  use std::os::unix::fs::PermissionsExt as _;

  const TEST_TIMEOUT: Duration = Duration::from_secs(5);
  const FAKE_ENGINE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/openconnect/fixtures/engine.sh"
  );

  struct FakeEngine {
    root: PathBuf,
    executable: PathBuf,
    config: PathBuf,
  }

  #[test]
  #[cfg(ctld_repository_vpn_tests)]
  fn tun_builds_prefer_docker_and_keep_podman_health_checks() {
    let fixture = FakeEngine::new();
    // Never fall through to the host's Docker or Podman, even in the
    // missing-engine case. Only expose the scripts' required utilities.
    for name in ["sh", "dirname", "mktemp", "mkdir", "cp", "rm", "grep"] {
      let utility = ["/usr/bin", "/bin"]
        .map(|dir| Path::new(dir).join(name))
        .into_iter()
        .find(|path| path.is_file())
        .unwrap();
      std::os::unix::fs::symlink(utility, fixture.root.join(name)).unwrap();
    }
    let build = |provider: &str, alias: bool| {
      std::process::Command::new("/bin/sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../docker/{provider}/run.sh")))
        .arg("build")
        .env("TMPDIR", &fixture.root)
        .env("PATH", &fixture.root)
        .env("PODMAN_ALIAS", if alias { "yes" } else { "no" })
        .output()
        .unwrap()
    };
    let missing = build("openconnect", false);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Install Docker or Podman"));
    for name in ["podman", "docker"] {
      ctl_core::test_fixtures::shell_command(
        fixture.root.join(name),
        r#"
if [ "$2" = --help ]; then
  if [ "$PODMAN_ALIAS" = yes ]; then echo BUILDAH_FORMAT; fi
  exit 0
fi
printf '%s %s\n' "${0##*/}" "$*"
"#,
      )
      .unwrap();
      for provider in ["openconnect", "openvpn"] {
        for alias in [true, false] {
          let output = build(provider, alias);
          assert!(output.status.success(), "{output:?}");
          let command = String::from_utf8(output.stdout).unwrap();
          assert!(command.starts_with(&format!("{name} build ")));
          assert_eq!(
            command.contains("--format=docker"),
            name == "podman" || alias
          );
          assert!(command.contains(&format!("--tag localhost/ctl-{provider}:local ")));
        }
      }
    }
  }

  #[test]
  #[cfg(ctld_repository_vpn_tests)]
  fn tunnel_health_requires_stability_and_resets_on_reconnect() {
    let fixture = FakeEngine::new();
    let root = fixture.root.display().to_string();
    let uptime = fixture.root.join("uptime");
    fs::write(&uptime, "100.0 0\n").unwrap();
    for name in ["ip", "ss"] {
      let executable = fixture.root.join(name);
      fs::write(
        &executable,
        format!("#!/bin/sh\nif [ -f '{root}/{name}-ready' ]; then printf 'ready\\n'; fi\n"),
      )
      .unwrap();
      fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
      fs::write(fixture.root.join(format!("{name}-ready")), "").unwrap();
    }
    let health = fixture.root.join("health.sh");
    let network = fixture.root.join("network.sh");
    for (path, source) in [
      (
        &health,
        include_str!(concat!(
          env!("CARGO_MANIFEST_DIR"),
          "/../../docker/openconnect/healthcheck.sh"
        )),
      ),
      (
        &network,
        include_str!(concat!(
          env!("CARGO_MANIFEST_DIR"),
          "/../../docker/openconnect/vpn-network.sh"
        )),
      ),
    ] {
      fs::write(
        path,
        source
          .replace("/run/openconnect", &root)
          .replace("/proc/uptime", &uptime.display().to_string())
          .replace("/usr/share/vpnc-scripts/vpnc-script", ":"),
      )
      .unwrap();
    }
    let run = |path: &Path, reason: &str| {
      std::process::Command::new("/bin/sh")
        .arg(path)
        .env("PATH", format!("{root}:/usr/bin:/bin"))
        .env("reason", reason)
        .env("TUNDEV", "vpn0")
        .status()
        .unwrap()
        .success()
    };
    assert!(!run(&health, ""));
    assert!(run(&network, "connect"));
    assert!(!run(&health, ""));
    fs::write(&uptime, "104.9 0\n").unwrap();
    assert!(!run(&health, ""));
    fs::write(&uptime, "105.0 0\n").unwrap();
    assert!(run(&health, ""));
    assert!(run(&network, "attempt-reconnect"));
    assert!(!run(&health, ""));
    assert!(run(&network, "reconnect"));
    assert!(!run(&health, ""));
    fs::write(&uptime, "110.0 0\n").unwrap();
    assert!(run(&health, ""));
    fs::remove_file(fixture.root.join("ip-ready")).unwrap();
    assert!(!run(&health, ""));
    fs::write(fixture.root.join("ip-ready"), "").unwrap();
    fs::remove_file(fixture.root.join("ss-ready")).unwrap();
    assert!(!run(&health, ""));
    assert!(run(&network, "disconnect"));
    assert!(!fixture.root.join("vpn-ready").exists());
  }

  impl FakeEngine {
    fn new() -> Self {
      let root = std::env::temp_dir().join(format!("ctld-vpn-test-{}", uuid::Uuid::new_v4()));
      fs::create_dir(&root).unwrap();
      let executable = root.join("engine");
      std::os::unix::fs::symlink(FAKE_ENGINE_PATH, &executable).unwrap();
      let config = root.join("vpn.env");
      fs::write(
        &config,
        "VPN_URL=vpn.invalid\nVPN_USERNAME=test-user\nVPN_PASSWORD=private-test-password\n",
      )
      .unwrap();
      fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
      Self {
        root,
        executable,
        config,
      }
    }
    async fn wait_file(&self, name: &str) {
      timeout(TEST_TIMEOUT, async {
        while !self.root.join(name).exists() {
          sleep(Duration::from_millis(10)).await;
        }
      })
      .await
      .unwrap_or_else(|_| panic!("fake engine did not write {name}"));
    }
    async fn start(&self) -> io::Result<ManagedVpn> {
      let (_, config) = read_file(self.config.clone()).await?;
      start_config(config, &self.executable).await
    }
  }
  impl Drop for FakeEngine {
    fn drop(&mut self) {
      if let Some(pid) = fs::read_to_string(self.root.join("run.pid"))
        .ok()
        .and_then(|pid| pid.trim().parse().ok())
        .and_then(Pid::from_raw)
      {
        let _ = kill_process(pid, Signal::KILL);
      }
      let _ = fs::remove_dir_all(&self.root);
    }
  }

  #[tokio::test]
  async fn simultaneous_starts_adopt_the_same_atomic_container_reservation() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    fs::write(engine.root.join("delayed_publication"), "").unwrap();
    let (first, second) = timeout(TEST_TIMEOUT, async {
      tokio::join!(engine.start(), engine.start())
    })
    .await
    .unwrap();
    let mut first = first.unwrap();
    let mut second = second.unwrap();
    assert_eq!(first.status().container_id, second.status().container_id);
    assert!(engine.root.join("name_conflict").exists());
    assert!(
      fs::read_to_string(engine.root.join("unpublished.inspect"))
        .unwrap()
        .lines()
        .count()
        >= 3
    );
    assert_eq!(
      fs::read_to_string(engine.root.join("run.count"))
        .unwrap()
        .trim(),
      "1"
    );
    first.shutdown().await;
    second.shutdown().await;
    assert!(!engine.root.join("remove.args").exists());
  }

  #[tokio::test]
  async fn cancellation_awaits_cleanup_of_only_its_unstarted_reservation() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("created"), "").unwrap();
    let (_, mut config) = read_file(engine.config.clone()).await.unwrap();
    let (cancel, cancellation) = tokio::sync::oneshot::channel();
    config.cancellation = Some(cancellation);
    let executable = engine.executable.clone();
    let startup = tokio::spawn(async move { start_config(config, &executable).await });
    engine.wait_file("container.json").await;
    cancel.send(()).unwrap();
    let Err(error) = timeout(TEST_TIMEOUT, startup).await.unwrap().unwrap() else {
      panic!("startup must cancel");
    };
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    let removal = fs::read_to_string(engine.root.join("remove.args")).unwrap();
    assert_eq!(removal, format!("rm\n{}", "a".repeat(64)));
    assert!(!engine.root.join("container.json").exists());
  }

  #[tokio::test]
  async fn two_daemons_reuse_one_container_and_release_only_their_own_heartbeats() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    let mut first = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    let image_checks = fs::read_to_string(engine.root.join("image.calls")).unwrap();
    // Existing compatible containers do not depend on the creator's image tag.
    fs::write(engine.root.join("image_missing"), "").unwrap();
    let mut second = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(
      fs::read_to_string(engine.root.join("image.calls")).unwrap(),
      image_checks
    );
    assert_eq!(first.status().container_id, second.status().container_id);
    assert_eq!(
      first.status().endpoint.as_deref(),
      Some("socks5h://127.0.0.1:49152")
    );
    assert!(first.status().shared_container);
    assert_eq!(
      fs::read_to_string(engine.root.join("run.count"))
        .unwrap()
        .trim(),
      "1"
    );
    first.shutdown().await;
    assert!(engine.root.join("container.json").exists());
    assert!(!engine.root.join("remove.args").exists());
    let before = fs::read_to_string(engine.root.join("heartbeats"))
      .unwrap()
      .lines()
      .count();
    timeout(TEST_TIMEOUT, async {
      loop {
        let after = fs::read_to_string(engine.root.join("heartbeats"))
          .unwrap()
          .lines()
          .count();
        if after > before {
          break;
        }
        sleep(Duration::from_millis(10)).await;
      }
    })
    .await
    .unwrap();
    second.shutdown().await;
    assert!(!engine.root.join("remove.args").exists());
  }

  #[tokio::test]
  async fn joining_an_exited_container_fails_promptly_without_removing_it() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    let mut first = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    first.shutdown().await;
    fs::write(engine.root.join("exited"), "").unwrap();
    let Err(error) = timeout(TEST_TIMEOUT, engine.start()).await.unwrap() else {
      panic!("the stopped reservation cannot accept heartbeats");
    };
    assert!(error.to_string().contains("reconnect"));
    assert!(!engine.root.join("remove.args").exists());
  }

  #[tokio::test]
  async fn container_observation_survives_the_creator_cli_exiting() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    let mut vpn = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    if let Some(child) = &mut vpn.child {
      child.kill().await.unwrap();
    }
    assert!(
      timeout(Duration::from_millis(50), vpn.exited())
        .await
        .is_err()
    );
    fs::write(engine.root.join("exited"), "").unwrap();
    assert!(
      timeout(TEST_TIMEOUT, vpn.exited())
        .await
        .unwrap()
        .unwrap()
        .success()
    );
    vpn.shutdown().await;
  }

  #[tokio::test]
  async fn credentials_travel_once_through_stdin_and_never_enter_container_labels() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    let mut vpn = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    engine.wait_file("input").await;
    let input = fs::read_to_string(engine.root.join("input")).unwrap();
    let decoded = BASE64.decode(input.trim()).unwrap();
    assert!(
      String::from_utf8(decoded)
        .unwrap()
        .contains("VPN_PASSWORD=private-test-password")
    );
    let args = fs::read_to_string(engine.root.join("run.args")).unwrap();
    assert!(args.contains("--sig-proxy=false"));
    assert!(args.contains("--tmpfs"));
    assert!(!args.contains("private-test-password"));
    assert!(
      !fs::read_to_string(engine.root.join("container.json"))
        .unwrap()
        .contains("private-test-password")
    );
    vpn.shutdown().await;
  }

  #[tokio::test]
  async fn status_discovery_does_not_renew_heartbeats() {
    let engine = FakeEngine::new();
    fs::write(engine.root.join("ready"), "").unwrap();
    let mut vpn = timeout(TEST_TIMEOUT, engine.start())
      .await
      .unwrap()
      .unwrap();
    vpn.shutdown().await;
    sleep(Duration::from_millis(100)).await;
    let before = fs::read_to_string(engine.root.join("heartbeats")).unwrap();
    let containers = vpn_container::list(&engine.executable, std::future::ready)
      .await
      .unwrap();
    assert!(!containers.incomplete);
    assert_eq!(containers.items.len(), 1);
    assert_eq!(
      containers.items[0].basic_status().locally_connected,
      Some(false)
    );
    assert_eq!(
      fs::read_to_string(engine.root.join("heartbeats")).unwrap(),
      before
    );
  }

  #[tokio::test]
  async fn startup_failure_reports_a_safe_cause_without_stopping_other_containers() {
    let engine = FakeEngine::new();
    fs::write(
      engine.root.join("failure"),
      "getaddrinfo failed: vpn.invalid private-test-password",
    )
    .unwrap();
    // Failure first observes a possible concurrent owner, then awaits bounded
    // cleanup of an owned Created reservation before returning diagnostics.
    let Err(error) = timeout(TEST_TIMEOUT + CREATOR_ADOPTION_TIMEOUT, engine.start())
      .await
      .unwrap()
    else {
      panic!("expected startup failure");
    };
    assert!(error.to_string().contains("could not be resolved"));
    assert!(!error.to_string().contains("private-test-password"));
    assert!(!engine.root.join("remove.args").exists());
  }

  #[tokio::test]
  async fn unsupported_image_capabilities_are_rejected_before_run_or_credentials() {
    for labels in [
      "null",
      "{}",
      r#"{"io.ctl.vpn.protocol":"0"}"#,
      r#"{"io.ctl.vpn.protocol":"2"}"#,
      r#"{"io.ctl.vpn.protocol":true}"#,
      "invalid private-test-password",
    ] {
      let engine = FakeEngine::new();
      fs::write(engine.root.join("image.labels"), labels).unwrap();
      let Err(error) = timeout(TEST_TIMEOUT, engine.start()).await.unwrap() else {
        panic!("unsupported image must be rejected");
      };
      assert_eq!(error.kind(), io::ErrorKind::Unsupported);
      assert_eq!(error.to_string(), IMAGE_OUTDATED);
      assert_eq!(
        fs::read_to_string(engine.root.join("image.args")).unwrap(),
        format!("image\ninspect\n{IMAGE}\n")
      );
      for forbidden in [
        "run.args",
        "input",
        "reservation",
        "heartbeats",
        "remove.args",
      ] {
        assert!(!engine.root.join(forbidden).exists());
      }
    }
  }

  #[tokio::test]
  async fn missing_image_and_engine_failures_return_static_messages_without_starting() {
    for (marker, message, kind) in [
      ("image_missing", IMAGE_MISSING, io::ErrorKind::NotFound),
      ("image_error", IMAGE_INSPECTION_FAILED, io::ErrorKind::Other),
    ] {
      let engine = FakeEngine::new();
      fs::write(engine.root.join(marker), "").unwrap();
      let Err(error) = timeout(TEST_TIMEOUT, engine.start()).await.unwrap() else {
        panic!("image inspection must fail");
      };
      assert_eq!(error.kind(), kind);
      assert_eq!(error.to_string(), message);
      for forbidden in [
        "run.args",
        "input",
        "reservation",
        "heartbeats",
        "remove.args",
      ] {
        assert!(!engine.root.join(forbidden).exists());
      }
    }
  }

  #[tokio::test]
  async fn creators_run_the_verified_immutable_image_for_docker_and_podman_ids() {
    let id = "b".repeat(64);
    for (inspected, field) in [(format!("sha256:{id}"), "Id"), (id.clone(), "ID")] {
      let engine = FakeEngine::new();
      fs::write(engine.root.join("image.id"), inspected).unwrap();
      fs::write(engine.root.join("image.id_key"), field).unwrap();
      fs::write(engine.root.join("ready"), "").unwrap();
      let mut vpn = timeout(TEST_TIMEOUT, engine.start())
        .await
        .unwrap()
        .unwrap();
      let arguments = fs::read_to_string(engine.root.join("run.args")).unwrap();
      assert_eq!(arguments.lines().last(), Some(id.as_str()));
      assert!(!arguments.lines().any(|argument| argument == IMAGE));
      vpn.shutdown().await;
    }
  }

  #[tokio::test]
  async fn invalid_inspected_image_ids_cannot_start_or_receive_credentials() {
    for id in [
      String::new(),
      "b".repeat(63),
      "B".repeat(64),
      "g".repeat(64),
      format!("sha256:{}", "b".repeat(63)),
      format!("sha512:{}", "b".repeat(64)),
      format!("sha256:sha256:{}", "b".repeat(64)),
      format!("{}\n", "b".repeat(64)),
    ] {
      let engine = FakeEngine::new();
      fs::write(engine.root.join("image.id"), id).unwrap();
      let Err(error) = timeout(TEST_TIMEOUT, engine.start()).await.unwrap() else {
        panic!("invalid image identity must be rejected");
      };
      assert_eq!(error.to_string(), IMAGE_INSPECTION_FAILED);
      for forbidden in [
        "run.args",
        "input",
        "reservation",
        "heartbeats",
        "remove.args",
      ] {
        assert!(!engine.root.join(forbidden).exists());
      }
    }
  }

  #[tokio::test]
  async fn image_inspection_must_return_exactly_one_image() {
    let image = serde_json::json!({
      "Id": format!("sha256:{}", "b".repeat(64)),
      "Config": {"Labels": {(vpn_container::LABEL_PROTOCOL): vpn_container::PROTOCOL}},
    });
    for images in [
      serde_json::json!([]),
      serde_json::json!([image.clone(), image]),
    ] {
      let engine = FakeEngine::new();
      fs::write(engine.root.join("image.inspection"), images.to_string()).unwrap();
      let Err(error) = timeout(TEST_TIMEOUT, engine.start()).await.unwrap() else {
        panic!("ambiguous image inspection must be rejected");
      };
      assert_eq!(error.to_string(), IMAGE_INSPECTION_FAILED);
      for forbidden in [
        "run.args",
        "input",
        "reservation",
        "heartbeats",
        "remove.args",
      ] {
        assert!(!engine.root.join(forbidden).exists());
      }
    }
  }

  #[tokio::test]
  async fn readable_by_group_config_is_rejected_before_engine_starts() {
    let engine = FakeEngine::new();
    fs::set_permissions(&engine.config, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(
      matches!(engine.start().await, Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
    );
    assert!(!engine.root.join("run.args").exists());
  }
}
