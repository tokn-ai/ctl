use super::*;
use crate::session::{TerminalState, apply_native_observation, wsl_command};
use ctmux_proto::{CwdSource, PromptPhase, TerminalSize};

#[test]
fn only_the_local_wsl_profile_and_the_dedicated_host_get_the_observer() {
  let mut profile = wsl_command(None, Some("/my dir".into()));
  assert_eq!(profile_directory(&profile), Some("/my dir"));
  for program in ["cmd.exe", "other.exe", r"C:\tools\wsl.exe"] {
    assert!(
      profile_directory(&CommandSpec {
        program: program.into(),
        arguments: profile.arguments.clone(),
      })
      .is_none()
    );
  }
  let mut custom = profile.clone();
  custom.arguments.extend(["-d".into(), "other".into()]);
  assert_eq!(profile_directory(&custom), None);

  let report = r"C:\a b\report";
  wrap(&mut profile, report);
  assert_eq!(
    profile.arguments[..5],
    ["--cd", "/my dir", "--exec", "/bin/sh", "-c"]
  );
  assert_eq!(profile.arguments.last().unwrap(), report);
  let args = ["%s", "$HOME & 'quoted'; #", "", "中文"];
  let mut command = wsl_command(
    Some(CommandSpec {
      program: "/usr/bin/printf".into(),
      arguments: args.map(str::to_owned).into(),
    }),
    None,
  );
  assert_eq!(profile_directory(&command), None);
  wrap(&mut command, report);
  let start = profile.arguments.len();
  assert_eq!(command.arguments[start], "/usr/bin/printf");
  assert_eq!(command.arguments[start + 1..], args);
}

#[cfg(target_os = "linux")]
#[test]
fn observer_reads_the_root_process_directory_without_terminal_output() -> std::io::Result<()> {
  use std::{fs, path::Path, process};

  let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ctmux-wsl-observer");
  fs::create_dir_all(&root)?;
  let report = root.join(format!("folder {}", uuid::Uuid::new_v4()));
  fs::File::create_new(&report)?;
  // The path is already local. Stop after a single real /proc sample.
  let script = format!(
    r#"wslpath() {{ printf '%s' "$2"; }}
sleep() {{ exit 0; }}
{WATCH}"#
  );
  let cwd = std::env::current_dir()?;
  let output = process::Command::new("/bin/sh")
    .args(["-c", &script, "ctmux-cwd", &process::id().to_string()])
    .arg(&report)
    .current_dir(&root)
    .env("HOME", &cwd)
    .output();
  let bytes = fs::read(&report);
  fs::remove_file(&report)?;
  let output = output?;
  assert!(output.status.success(), "{output:?}");
  assert!(output.stdout.is_empty() && output.stderr.is_empty());
  let folder = parse(&bytes?).unwrap();
  assert_eq!(folder.cwd.as_deref(), cwd.to_str());
  assert_eq!(folder.display.as_deref(), Some("~"));
  Ok(())
}

#[test]
fn incomplete_reports_are_ignored_and_unusable_paths_clear_the_folder() {
  for invalid in [
    &b""[..],
    b"/home",
    b"/home\0",
    b"/home\0/partial",
    b"/home\0/a\0/b\0",
  ] {
    assert_eq!(parse(invalid), None);
  }
  assert_eq!(parse(&vec![0; MAX_REPORT_BYTES + 1]), None);
  for path in [
    "",
    "relative",
    r"C:\Windows",
    "//server/share",
    "/tmp/gone (deleted)",
    "/tmp/line\n",
    "/tmp/\x1b",
  ] {
    let folder = parse(format!("/home\0{path}\0").as_bytes()).unwrap();
    assert_eq!(
      folder,
      Folder {
        cwd: None,
        display: None
      }
    );
  }
  assert_eq!(parse(b"/home\0/bad\xff\0").unwrap().cwd, None);
}

#[test]
fn wsl_cwd_publishes_physical_paths_and_linux_home_display_without_process_claims() {
  let mut state = TerminalState::new(TerminalSize::default(), 1024, 1024);
  let _ = state.journal.append(b"ready");
  let mut apply = |bytes: &[u8]| {
    let folder = parse(bytes).unwrap();
    apply_native_observation(&mut state, folder.cwd, None, folder.display)
  };
  let first = apply(b"/home/me\0/home/me\0").unwrap();
  assert_eq!(first.cwd_display.as_deref(), Some("~"));
  assert_eq!(first.cwd_source, Some(CwdSource::Process));
  assert_eq!(first.observed_sequence, 5);
  assert_eq!(first.process, None);
  assert_eq!(first.prompt_phase, PromptPhase::Unknown);
  assert!(apply(b"/home/me\0/home/me\0").is_none());

  let path = r"/home/me/Release notes/資源\name ";
  let next = apply(format!("/home/me\0{path}\0").as_bytes()).unwrap();
  assert_eq!(next.cwd.as_deref(), Some(path));
  assert_eq!(
    next.cwd_display.as_deref(),
    Some(r"~/Release notes/資源\name ")
  );
  assert_eq!(next.revision, first.revision + 1);
  let other = apply(b"/home/me\0/home/meet\0").unwrap();
  assert_eq!(other.displayed_cwd(), Some("/home/meet"));
  let missing = apply(b"/home/me\0\0").unwrap();
  assert_eq!(
    (missing.cwd, missing.cwd_display, missing.cwd_source),
    (None, None, None)
  );
}

#[cfg(windows)]
mod conpty {
  use super::*;
  use crate::session::{SessionManager, Terminal, presence::AttachmentPeer};
  use ctmux_proto::SplitAxis;
  use std::time::Duration;
  use tokio::time::timeout;

  struct Panes(SessionManager);
  impl Drop for Panes {
    fn drop(&mut self) {
      for pane in self.0.snapshot_for_cooperative_restart() {
        let _ = pane.kill();
      }
      let deadline = std::time::Instant::now() + Duration::from_secs(10);
      while self.0.session_count() != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
      }
      if !std::thread::panicking() {
        assert_eq!(self.0.session_count(), 0);
      }
    }
  }

  async fn check_local_splits(local: &SessionManager, profile: &Terminal) {
    let attachment = profile
      .create_peer_attachment(true, true, AttachmentPeer::legacy("test", "1"))
      .expect("the WSL profile pane is public");
    profile
      .write_input(&attachment.attachment_id, b"cd /\r")
      .unwrap();
    expect_folder(profile, "/").await;
    for (directory, expected) in [(None, "/"), (Some("/tmp".into()), "/tmp")] {
      let split = local
        .split_terminal(
          profile.id.clone(),
          SplitAxis::Horizontal,
          None,
          directory,
          TerminalSize::default(),
        )
        .unwrap();
      expect_folder(&split, expected).await;
    }
    let native = local
      .split_terminal(
        profile.id.clone(),
        SplitAxis::Vertical,
        Some(CommandSpec {
          program: "cmd.exe".into(),
          arguments: ["/D", "/Q", "/C", "exit"].map(str::to_owned).into(),
        }),
        None,
        TerminalSize::default(),
      )
      .unwrap();
    assert!(!native.wsl_profile && !native.process_observation_enabled());
    assert!(native.initial_working_directory.is_none());
    timeout(Duration::from_secs(15), async {
      while local.resolve(&native.id).is_ok() {
        local.changed().await;
      }
    })
    .await
    .expect("cmd.exe should exit");
  }

  async fn expect_folder(pane: &Terminal, expected: &str) {
    let mut updates = pane.subscribe_shell_state();
    timeout(
      Duration::from_secs(15),
      updates.wait_for(|s| s.cwd.as_deref() == Some(expected)),
    )
    .await
    .unwrap_or_else(|_| {
      panic!(
        "expected {expected}, saw {:?}",
        pane.shell_state_for_inspection().cwd
      )
    })
    .unwrap();
    let state = pane.shell_state_for_inspection();
    assert_eq!(state.cwd_source, Some(CwdSource::Process));
    assert!(state.process.is_none());
  }

  #[tokio::test]
  #[ignore = "requires a default WSL distribution with /bin/sh"]
  async fn wsl_conpty_tracks_directory_changes_and_split_inheritance() {
    let host = Panes(SessionManager::new(
      ctmux_ipc::wsl_socket_path(),
      65536,
      4096,
    ));
    let local = Panes(SessionManager::new(ctmux_ipc::socket_path(), 65536, 4096));
    let size = TerminalSize::default();
    let sh = || {
      Some(CommandSpec {
        program: "/bin/sh".into(),
        arguments: vec![],
      })
    };
    let root = host
      .0
      .create(None, sh(), Some("/tmp".into()), size.clone())
      .unwrap();
    let profile = local
      .0
      .create(
        None,
        Some(wsl_command(None, Some("/tmp".into()))),
        None,
        size.clone(),
      )
      .unwrap();
    expect_folder(&root, "/tmp").await;
    expect_folder(&profile, "/tmp").await;

    let attachment = root
      .create_peer_attachment(true, true, AttachmentPeer::legacy("test", "1"))
      .expect("the Local WSL pane is public");
    root
      .write_input(&attachment.attachment_id, b"cd /\r")
      .unwrap();
    expect_folder(&root, "/").await;
    let split = host
      .0
      .split_terminal(
        root.id.clone(),
        SplitAxis::Horizontal,
        sh(),
        None,
        size.clone(),
      )
      .unwrap();
    expect_folder(&split, "/").await;
    root
      .write_input(&attachment.attachment_id, b"cd /tmp\r")
      .unwrap();
    expect_folder(&root, "/tmp").await;
    assert_eq!(split.shell_state_for_inspection().cwd.as_deref(), Some("/"));
    assert_eq!(
      profile.shell_state_for_inspection().cwd.as_deref(),
      Some("/tmp")
    );
    check_local_splits(&local.0, &profile).await;
  }
}
