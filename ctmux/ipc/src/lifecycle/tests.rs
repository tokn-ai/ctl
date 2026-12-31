use super::*;
use crate::{HotreloadOutcome, HotreloadResult, HotreloadStatus};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::UnixListener;

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture {
  root: PathBuf,
  client: Client,
  info: ComponentInfo,
  _guard: ctl_core::test_fixtures::ProcessGuard,
}

impl Fixture {
  async fn new() -> Self {
    let guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let root = std::env::temp_dir().join(format!(
      "ctmux-lifecycle-{}-{}",
      std::process::id(),
      NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let executable = root.join("helper");
    let info = ComponentInfo {
      build: ctl_core::component::build_info(),
      protocols: vec![
        ctmux_proto::protocol_info(),
        crate::local_control_protocol_info(),
      ],
    };
    std::fs::write(&executable, format!("#!/bin/sh\nif [ \"$1\" = --component-info ]; then\nprintf '%s\\n' '{}'\nelse\nprintf '%s\\n' \"$@\" > '{}'\nfi\n", serde_json::to_string(&info).unwrap(), root.join("spawned").display())).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let client = Client::new(root.join("selected.sock")).with_daemon_executable(executable);
    Self {
      root,
      client,
      info,
      _guard: guard,
    }
  }

  fn listener(&self) -> UnixListener {
    UnixListener::bind(crate::control_socket_path(&self.client.socket).unwrap()).unwrap()
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.root);
  }
}

async fn handshake_reply(stream: &mut Stream, info: Option<&ComponentInfo>) {
  handshake_reply_for(stream, info, crate::LOCAL_CONTROL_PROTOCOL_VERSION).await;
}

async fn handshake_reply_for(
  stream: &mut Stream,
  info: Option<&ComponentInfo>,
  protocol_version: ctl_core::protocol::ProtocolVersion,
) {
  assert!(matches!(
    crate::read_local_control_frame::<_, LocalControlClientMessage>(stream)
      .await
      .unwrap(),
    Some(LocalControlClientMessage::Handshake { .. })
  ));
  crate::write_local_control_frame(
    stream,
    &LocalControlServerMessage::HandshakeAccepted {
      protocol_version,
      protocols: info.map_or_else(
        || vec![crate::local_control_protocol_info()],
        |info| info.protocols.clone(),
      ),
      restart_supported: true,
      managed_sessions_supported: false,
      build: info.map(|info| info.build.clone()),
      data_protocol_version: info.map(|_| ctmux_proto::PROTOCOL_VERSION),
    },
  )
  .await
  .unwrap();
}

#[tokio::test]
async fn hotreload_refuses_legacy_owner_before_sending_an_operation() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let legacy = crate::LOCAL_CONTROL_CONTRACT_V1_0_1;
  let info = ComponentInfo {
    build: fixture.info.build.clone(),
    protocols: vec![
      ctmux_proto::protocol_info(),
      ProtocolInfo::new("ctmux_control", 1, legacy, &[legacy]),
    ],
  };
  let server = async {
    let (mut stream, _) = listener.accept().await.unwrap();
    handshake_reply_for(&mut stream, Some(&info), legacy).await;
    assert_eq!(
      crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
        .await
        .unwrap(),
      None,
    );
  };
  let prepare = fixture.client.prepare_hotreload(
    fixture.client.executable.as_ref().unwrap().clone(),
    &fixture.info,
    "",
  );
  let (result, ()) = timeout(Duration::from_secs(5), async {
    tokio::join!(prepare, server)
  })
  .await
  .unwrap();
  assert_eq!(result.unwrap_err().code(), "ctmuxd_hotreload_unsupported");
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn hotreload_checks_the_actual_successor_after_a_lost_acknowledgement() {
  let receipt = exercise_hotreload(true).await.unwrap();
  assert_eq!(receipt.pid, 42);
  assert_eq!(receipt.previous_generation, 7);
  assert_eq!(receipt.generation, 8);
}

#[tokio::test]
async fn hotreload_rejects_the_wrong_successor_build() {
  let error = exercise_hotreload(false).await.unwrap_err();
  assert_eq!(error.code(), "ctmuxd_hotreload_unconfirmed");
  assert!(
    error
      .to_string()
      .contains("different generation, executable digest, or build")
  );
}

#[derive(Clone, Copy)]
enum RecoveryStatus {
  FailedAfterCutWasAccepted,
  Disallowed,
  ChangedGeneration,
}

#[tokio::test]
async fn confirmed_recovery_sends_the_pinned_restart_request() {
  exercise_recovery(RecoveryStatus::FailedAfterCutWasAccepted).await;
}

#[tokio::test]
async fn recovery_requires_an_allowed_failure_from_the_same_generation() {
  exercise_recovery(RecoveryStatus::Disallowed).await;
  exercise_recovery(RecoveryStatus::ChangedGeneration).await;
}

async fn exercise_recovery(recovery_status: RecoveryStatus) {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let executable = fixture.client.executable.as_ref().unwrap().clone();
  let sha256 = PreparedExecutable::prepare(executable.clone(), &[])
    .await
    .unwrap()
    .sha256_hex();
  let initial = HotreloadStatus {
    supported: true,
    pid: 42,
    instance_id: "fixture-owner".to_owned(),
    generation: 7,
    last_outcome: None,
    recovery_allowed: false,
  };
  let can_recover = matches!(recovery_status, RecoveryStatus::FailedAfterCutWasAccepted);
  let owner = async {
    hotreload_status_reply(&listener, &fixture.info, initial.clone()).await;
    let (mut stream, request) = hotreload_request(&listener, &fixture.info).await;
    let rejection = LocalControlServerMessage::Error {
      code: crate::LocalControlErrorCode::InvalidRequest,
      message: "fixture hotreload rejected".into(),
    };
    let response = if can_recover {
      LocalControlServerMessage::HotreloadAccepted {
        reload_id: request.reload_id.clone(),
      }
    } else {
      rejection.clone()
    };
    crate::write_local_control_frame(&mut stream, &response)
      .await
      .unwrap();
    drop(stream);
    let status = HotreloadStatus {
      generation: initial.generation
        + u64::from(matches!(recovery_status, RecoveryStatus::ChangedGeneration)),
      recovery_allowed: !matches!(recovery_status, RecoveryStatus::Disallowed),
      last_outcome: Some(HotreloadOutcome {
        reload_id: request.reload_id.clone(),
        result: HotreloadResult::Failed {
          message: "fixture hotreload failed".into(),
        },
      }),
      ..initial.clone()
    };
    if can_recover {
      hotreload_status_reply(&listener, &fixture.info, status.clone()).await;
    }
    hotreload_status_reply(&listener, &fixture.info, status).await;
    if can_recover {
      reject_pinned_recovery(
        &listener,
        &fixture.info,
        initial,
        request.reload_id,
        &rejection,
      )
      .await;
    }
  };
  let reload = async {
    let failure = fixture
      .client
      .prepare_hotreload(executable, &fixture.info, &sha256)
      .await
      .unwrap()
      .activate_with_recovery()
      .await
      .unwrap_err();
    assert_eq!(
      failure.error.code(),
      if can_recover {
        "ctmuxd_hotreload_failed"
      } else {
        "ctmuxd_hotreload_rejected"
      }
    );
    assert_eq!(failure.recovery.is_some(), can_recover);
    if let Some(restart) = failure.recovery {
      assert_eq!(
        restart.restart().await.unwrap_err().code(),
        "ctmuxd_restart_rejected"
      );
    }
  };
  timeout(Duration::from_secs(5), async {
    tokio::join!(owner, reload)
  })
  .await
  .unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

async fn reject_pinned_recovery(
  listener: &UnixListener,
  component: &ComponentInfo,
  initial: HotreloadStatus,
  reload_id: String,
  rejection: &LocalControlServerMessage,
) {
  let (mut stream, _) = listener.accept().await.unwrap();
  handshake_reply(&mut stream, Some(component)).await;
  assert_eq!(
    crate::read_local_control_frame(&mut stream).await.unwrap(),
    Some(LocalControlClientMessage::RestartForRecovery {
      expected_pid: initial.pid,
      expected_instance: initial.instance_id,
      expected_generation: initial.generation,
      expected_reload_id: reload_id,
      expected_data_directory: ctl_core::paths::directory().unwrap(),
      expected_default_workspace: false,
    }),
  );
  crate::write_local_control_frame(&mut stream, rejection)
    .await
    .unwrap();
}

async fn exercise_hotreload(replacement_applied: bool) -> Result<HotreloadReceipt, LifecycleError> {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let executable = fixture.client.executable.as_ref().unwrap().clone();
  let sha256 = PreparedExecutable::prepare(executable.clone(), &[])
    .await
    .unwrap()
    .sha256_hex();
  let previous_info = ComponentInfo {
    build: ComponentBuildInfo {
      dirty: !fixture.info.build.dirty,
      ..fixture.info.build.clone()
    },
    protocols: fixture.info.protocols.clone(),
  };
  let server = async {
    let initial = HotreloadStatus {
      supported: true,
      pid: 42,
      instance_id: "fixture-owner".to_owned(),
      generation: 7,
      last_outcome: None,
      recovery_allowed: false,
    };
    hotreload_status_reply(&listener, &previous_info, initial.clone()).await;
    let (stream, request) = hotreload_request(&listener, &previous_info).await;
    assert_eq!(request.expected_pid, initial.pid);
    assert_eq!(request.expected_instance, initial.instance_id);
    assert_eq!(request.expected_generation, initial.generation);
    assert_eq!(request.sha256, sha256);
    drop(stream);
    let after = if replacement_applied {
      &fixture.info
    } else {
      &previous_info
    };
    hotreload_status_reply(
      &listener,
      after,
      HotreloadStatus {
        generation: initial.generation + 1,
        last_outcome: Some(HotreloadOutcome {
          reload_id: request.reload_id,
          result: HotreloadResult::Applied {
            previous_pid: None,
            sha256: request.sha256,
          },
        }),
        ..initial
      },
    )
    .await;
  };
  let reload = async {
    fixture
      .client
      .prepare_hotreload(executable, &fixture.info, &sha256)
      .await?
      .activate()
      .await
  };
  let (receipt, ()) = timeout(Duration::from_secs(5), async {
    tokio::join!(reload, server)
  })
  .await
  .unwrap();
  assert!(!fixture.root.join("spawned").exists());
  receipt
}

async fn hotreload_request(
  listener: &UnixListener,
  info: &ComponentInfo,
) -> (Stream, crate::HotreloadRequest) {
  let (mut stream, _) = listener.accept().await.unwrap();
  handshake_reply(&mut stream, Some(info)).await;
  let Some(LocalControlClientMessage::ActivateHotreload { request }) =
    crate::read_local_control_frame(&mut stream).await.unwrap()
  else {
    panic!("expected a hotreload request");
  };
  (stream, request)
}

async fn hotreload_status_reply(
  listener: &UnixListener,
  info: &ComponentInfo,
  status: HotreloadStatus,
) {
  let (mut stream, _) = listener.accept().await.unwrap();
  handshake_reply(&mut stream, Some(info)).await;
  assert!(matches!(
    crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
      .await
      .unwrap(),
    Some(LocalControlClientMessage::InspectHotreload)
  ));
  crate::write_local_control_frame(
    &mut stream,
    &LocalControlServerMessage::HotreloadStatus { status },
  )
  .await
  .unwrap();
}

#[tokio::test]
async fn stop_drains_sessions_without_a_replacement_binary() {
  let fixture = Fixture::new().await;
  std::fs::remove_file(fixture.client.executable.as_ref().unwrap()).unwrap();
  let listener = fixture.listener();
  let control = crate::control_socket_path(&fixture.client.socket).unwrap();
  let server = tokio::spawn(async move {
    let (mut stream, _) = listener.accept().await.unwrap();
    handshake_reply(&mut stream, None).await;
    assert!(matches!(
      crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
        .await
        .unwrap(),
      Some(LocalControlClientMessage::RestartDaemon)
    ));
    crate::write_local_control_frame(
      &mut stream,
      &LocalControlServerMessage::RestartAccepted {
        terminated_sessions: 2,
      },
    )
    .await
    .unwrap();
    drop(listener);
    std::fs::remove_file(control).unwrap();
  });
  assert_eq!(
    fixture
      .client
      .preflight_stop()
      .await
      .unwrap()
      .stop()
      .await
      .unwrap(),
    2
  );
  tokio::time::timeout(Duration::from_secs(5), server)
    .await
    .unwrap()
    .unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn canceled_and_expired_stop_preserve_the_owner() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    for _ in 0..2 {
      let (mut stream, _) = listener.accept().await.unwrap();
      handshake_reply(&mut stream, None).await;
      assert!(
        crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
          .await
          .unwrap()
          .is_none()
      );
    }
  });
  drop(fixture.client.preflight_stop().await.unwrap());
  let mut prepared = fixture.client.preflight_stop().await.unwrap();
  prepared.expires_at = Instant::now();
  assert!(!prepared.stop().await.unwrap_err().may_have_stopped());
  tokio::time::timeout(Duration::from_secs(5), server)
    .await
    .unwrap()
    .unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn legacy_preflight_does_not_send_restart_and_pins_unknown_build() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    let (mut stream, _) = listener.accept().await.unwrap();
    handshake_reply(&mut stream, None).await;
    assert!(
      crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
        .await
        .unwrap()
        .is_none()
    );
  });
  let prepared = fixture.client.preflight_restart().await.unwrap();
  assert!(prepared.before.build.is_none());
  drop(prepared);
  server.await.unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn changed_executable_and_expired_confirmation_preserve_owner() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    for _ in 0..2 {
      let (mut stream, _) = listener.accept().await.unwrap();
      handshake_reply(&mut stream, None).await;
      assert!(
        crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
          .await
          .unwrap()
          .is_none()
      );
    }
  });
  let prepared = fixture.client.preflight_restart().await.unwrap();
  let executable = fixture.client.executable.as_ref().unwrap();
  let old = std::fs::read_to_string(executable).unwrap();
  std::fs::write(executable, format!("{old}# changed\n")).unwrap();
  let error = prepared.restart().await.unwrap_err();
  assert_eq!(error.code(), "ctmuxd_binary_changed");
  assert!(!error.may_have_stopped());
  let mut prepared = fixture.client.preflight_restart().await.unwrap();
  prepared.expires_at = Instant::now();
  let error = prepared.restart().await.unwrap_err();
  assert_eq!(error.code(), "ctmuxd_restart_expired");
  assert!(!error.may_have_stopped());
  server.await.unwrap();
}

async fn replacement(
  fixture: &Fixture,
  valid: bool,
  numeric: bool,
) -> Result<RestartOutcome, LifecycleError> {
  let listener = fixture.listener();
  let control = crate::control_socket_path(&fixture.client.socket).unwrap();
  let socket = fixture.client.socket.clone();
  let spawned = fixture.root.join("spawned");
  let mut info = fixture.info.clone();
  if !valid {
    info.build.source_fingerprint = "0".repeat(64);
  }
  let server = tokio::spawn(async move {
    let mut stream = if numeric {
      numeric_handshake_reply(&listener, true).await
    } else {
      let (mut stream, _) = listener.accept().await.unwrap();
      handshake_reply(&mut stream, None).await;
      stream
    };
    assert!(matches!(
      crate::read_local_control_frame::<_, LocalControlClientMessage>(&mut stream)
        .await
        .unwrap(),
      Some(LocalControlClientMessage::RestartDaemon)
    ));
    crate::write_local_control_frame(
      &mut stream,
      &LocalControlServerMessage::RestartAccepted {
        terminated_sessions: 2,
      },
    )
    .await
    .unwrap();
    drop(listener);
    std::fs::remove_file(&control).unwrap();
    drop(stream);
    timeout(Duration::from_secs(5), async {
      while !spawned.exists() {
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    })
    .await
    .unwrap();
    let data = UnixListener::bind(&socket).unwrap();
    let listener = UnixListener::bind(&control).unwrap();
    let (_data_stream, _) = data.accept().await.unwrap();
    let (mut stream, _) = listener.accept().await.unwrap();
    handshake_reply(&mut stream, Some(&info)).await;
  });
  let outcome = fixture
    .client
    .preflight_restart()
    .await
    .unwrap()
    .restart()
    .await;
  server.await.unwrap();
  let args = std::fs::read_to_string(fixture.root.join("spawned")).unwrap();
  assert!(args.contains(fixture.client.socket.to_str().unwrap()));
  outcome
}

#[tokio::test]
async fn legacy_owner_is_replaced_with_the_verified_selected_build() {
  let fixture = Fixture::new().await;
  let result = replacement(&fixture, true, false).await.unwrap();
  assert_eq!(result.after, fixture.info);
  assert_eq!(result.terminated_sessions, 2);
}

#[tokio::test]
async fn wrong_successor_build_is_not_reported_as_success() {
  let fixture = Fixture::new().await;
  let error = replacement(&fixture, false, false).await.unwrap_err();
  assert_eq!(error.code(), "ctmuxd_restart_verification_failed");
  assert!(error.may_have_stopped());
}

#[tokio::test]
async fn closed_pinned_owner_is_non_destructive() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    let (mut stream, _) = listener.accept().await.unwrap();
    handshake_reply(&mut stream, None).await;
  });
  let prepared = fixture.client.preflight_restart().await.unwrap();
  server.await.unwrap();
  let error = prepared.restart().await.unwrap_err();
  assert_eq!(error.code(), "ctmuxd_owner_changed");
  assert!(!error.may_have_stopped());
  assert!(!fixture.root.join("spawned").exists());
}

async fn numeric_handshake_reply(listener: &UnixListener, restart_supported: bool) -> Stream {
  let (mut stream, _) = listener.accept().await.unwrap();
  let offer: serde_json::Value = crate::read_local_control_frame(&mut stream)
    .await
    .unwrap()
    .unwrap();
  assert!(offer.get("protocol").is_some());
  drop(stream); // Historical owners close the unknown published envelope.
  let (mut stream, _) = listener.accept().await.unwrap();
  let offer: serde_json::Value = crate::read_local_control_frame(&mut stream)
    .await
    .unwrap()
    .unwrap();
  assert_eq!(
    offer,
    serde_json::json!({"type": "handshake", "protocol_version": 1})
  );
  crate::write_local_control_frame(
    &mut stream,
    &serde_json::json!({
      "type": "handshake_accepted", "protocol_version": 1,
      "data_protocol_version": 13, "build": ctl_core::component::build_info(),
      "restart_supported": restart_supported,
    }),
  )
  .await
  .unwrap();
  stream
}

#[tokio::test]
async fn numeric_owner_observation_and_canceled_preflight_never_restart() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    for _ in 0..2 {
      let mut stream = numeric_handshake_reply(&listener, true).await;
      assert!(
        crate::read_local_control_frame::<_, serde_json::Value>(&mut stream)
          .await
          .unwrap()
          .is_none()
      );
    }
  });
  let observed = fixture.client.observe().await.unwrap().unwrap();
  assert_eq!(observed.protocols, Vec::<ProtocolInfo>::new());
  assert!(observed.protocol_version.is_none());
  assert!(observed.control_protocol_version.is_none());
  assert!(observed.component_info().is_none());
  assert_eq!(observed.legacy_protocols[1].version, 13);
  let prepared = fixture.client.preflight_restart().await.unwrap();
  drop(prepared);
  server.await.unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn numeric_owner_can_only_be_restarted_on_its_prepared_stream() {
  let fixture = Fixture::new().await;
  let result = replacement(&fixture, true, true).await.unwrap();
  assert_eq!(result.after, fixture.info);
  assert_eq!(result.terminated_sessions, 2);
}

#[tokio::test]
async fn numeric_owner_without_restart_capability_is_preserved() {
  let fixture = Fixture::new().await;
  let listener = fixture.listener();
  let server = tokio::spawn(async move {
    let mut stream = numeric_handshake_reply(&listener, false).await;
    assert!(
      crate::read_local_control_frame::<_, serde_json::Value>(&mut stream)
        .await
        .unwrap()
        .is_none()
    );
  });
  let error = fixture.client.preflight_restart().await.unwrap_err();
  assert_eq!(error.code(), "daemon_restart_unsupported");
  assert!(!error.may_have_stopped());
  server.await.unwrap();
  assert!(!fixture.root.join("spawned").exists());
}

#[tokio::test]
async fn absent_observation_never_starts_the_selected_helper() {
  let fixture = Fixture::new().await;
  assert!(fixture.client.observe().await.unwrap().is_none());
  assert!(!fixture.root.join("spawned").exists());
}
