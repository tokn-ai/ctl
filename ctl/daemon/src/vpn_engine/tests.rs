use super::*;
#[cfg(windows)]
use std::time::Duration;
#[cfg(windows)]
use tokio::time::timeout;

#[test]
fn only_wsl_engines_drop_the_windows_search_path() {
  let removes_path = |engine: ContainerEngine| {
    engine
      .command()
      .as_std()
      .get_envs()
      .any(|(key, value)| key.eq_ignore_ascii_case("PATH") && value.is_none())
  };
  assert!(!removes_path(ContainerEngine::Native("docker.exe".into())));
  for program in ["docker", "podman"] {
    assert!(removes_path(ContainerEngine::Wsl {
      launcher: "wsl.exe".into(),
      program,
    }));
  }
}

#[test]
fn wsl_preserves_engine_arguments_without_a_shell() {
  let label = r#"io.ctl.vpn.metadata={"name":"Office & \"home\""}"#;
  for program in ["podman", "docker"] {
    let engine = ContainerEngine::Wsl {
      launcher: "wsl.exe".into(),
      program,
    };
    let mut command = engine.command();
    command.args(["run", "--label", label, "--interactive"]);
    let command = command.as_std();
    assert_eq!(command.get_program(), "wsl.exe");
    assert_eq!(
      command.get_args().collect::<Vec<_>>(),
      [
        "--cd",
        "~",
        "--exec",
        program,
        "run",
        "--label",
        label,
        "--interactive"
      ]
    );
  }
}

#[cfg(unix)]
#[tokio::test]
async fn unavailable_native_engines_fall_back_to_an_operational_wsl_engine() {
  use ctl_core::test_fixtures::shell_command;
  use tokio::io::AsyncWriteExt as _;
  let fixture = crate::vpn_container::fixture::Fixture::new();
  let docker = fixture.root.join("docker.exe");
  let podman = fixture.root.join("podman.exe");
  let wsl = fixture.root.join("wsl.exe");
  shell_command(&docker, "exit 1").unwrap();
  shell_command(&podman, "exit 125").unwrap();
  shell_command(
    &wsl,
    r#"
    printf '%s\n' "$*" >> "${0%/*}/calls"
    test "$1" = --cd && test "$2" = '~' && test "$3" = --exec || exit 1
    test "$4" = podman || exit 127
    if test "$5" = run; then cat; else test "$5" = ps; fi
  "#,
  )
  .unwrap();
  let engine = select_windows_engine(vec![docker, podman], Some(wsl.clone()))
    .await
    .unwrap();
  assert_eq!(
    engine,
    ContainerEngine::Wsl {
      launcher: wsl,
      program: "podman"
    }
  );
  assert_eq!(
    fixture.calls(),
    [
      "--cd ~ --exec docker ps --quiet",
      "--cd ~ --exec podman ps --quiet"
    ]
  );
  let mut child = engine
    .command()
    .args(["run", "--interactive"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
  let input = b"literal $data\n";
  child.stdin.take().unwrap().write_all(input).await.unwrap();
  let output = child.wait_with_output().await.unwrap();
  assert!(output.status.success());
  assert_eq!(output.stdout, input);
  assert_eq!(
    fixture.calls().last().unwrap(),
    "--cd ~ --exec podman run --interactive"
  );
}

#[cfg(unix)]
#[tokio::test]
async fn native_engine_wins_without_waking_wsl_and_all_unavailable_is_actionable() {
  use ctl_core::test_fixtures::shell_command;
  let fixture = crate::vpn_container::fixture::Fixture::new();
  let podman = fixture.root.join("podman.exe");
  let wsl = fixture.root.join("wsl.exe");
  shell_command(&podman, "test \"$*\" = 'ps --quiet'").unwrap();
  shell_command(
    &wsl,
    r#"echo failed >> "${0%/*}/calls"; echo private-diagnostic >&2; exit 1"#,
  )
  .unwrap();
  let engine = select_windows_engine(vec![podman.clone()], Some(wsl.clone()))
    .await
    .unwrap();
  assert_eq!(engine, ContainerEngine::Native(podman));
  assert_eq!(fixture.calls(), [] as [String; 0]);
  let error = select_windows_engine(Vec::new(), Some(wsl))
    .await
    .unwrap_err();
  assert_eq!(error.kind(), io::ErrorKind::NotFound);
  assert!(error.to_string().contains("WSL"));
  assert!(!error.to_string().contains("private-diagnostic"));
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires a running Docker or Podman engine in the default WSL distribution"]
async fn wsl_engine_supports_managed_vpn_inventory() {
  let engine = select_windows_engine(Vec::new(), Some("wsl.exe".into()))
    .await
    .unwrap();
  let inventory = crate::vpn_container::list(&engine, &[], crate::vpn_service::observe_container)
    .await
    .unwrap();
  assert!(!inventory.incomplete);
  let missing = format!("ctl-vpn-test-{}", uuid::Uuid::new_v4().simple());
  assert!(
    crate::vpn_container::inspect_named(&engine, &missing)
      .await
      .unwrap()
      .is_none()
  );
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
  let (powershell, args) = ctl_core::test_fixtures::windows_console_probe();

  let output = timeout(
    Duration::from_secs(30),
    ContainerEngine::Native(powershell)
      .command()
      .args(args)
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
