use super::{Home, fixture_payload};
use ctl_core::{
  bundles::{Bundle, Manifest, Source},
  component::ComponentInfo,
  installations::Installations,
};
use ctmux_ipc::{
  HotreloadOutcome, HotreloadRequest, HotreloadResult, HotreloadStatus,
  LOCAL_CONTROL_PROTOCOL_VERSION, LocalControlClientMessage, LocalControlErrorCode,
  LocalControlServerMessage, Stream, control_socket_path, read_local_control_frame,
  write_local_control_frame,
};
use std::{
  fs,
  os::unix::fs::DirBuilderExt as _,
  path::{Path, PathBuf},
  time::Duration,
};
use tokio::{net::UnixListener, process::Command, time::timeout};

#[test]
fn hotreload_requires_a_selected_runtime() {
  let home = isolated_profile();
  let output = home
    .command(&["hotreload", "ctmuxd", "--json", "--socket"])
    .arg(home.0.join("isolated.sock"))
    .output()
    .unwrap();
  assert!(!output.status.success(), "{output:?}");
  assert!(output.stdout.is_empty(), "{output:?}");
  assert!(
    String::from_utf8_lossy(&output.stderr).contains("select an installed runtime"),
    "{output:?}"
  );
  assert!(!home.registry().exists());
}

#[tokio::test]
async fn noninteractive_hotreload_returns_the_rejection_without_preparing_recovery() {
  let home = isolated_profile();
  let bundle = install_candidate(&home);
  let expected = &bundle.manifest.components["ctmuxd"];
  let socket = home.0.join("s");
  let listener = UnixListener::bind(control_socket_path(&socket).unwrap()).unwrap();
  for json in [false, true] {
    let mut command = Command::from(home.command(&["hotreload", "ctmuxd", "--socket"]));
    command.arg(&socket).kill_on_drop(true);
    if json {
      command.arg("--json");
    }
    let owner = async {
      let (mut stream, _, _) = accept_activation(&listener, expected).await;
      write_local_control_frame(
        &mut stream,
        &LocalControlServerMessage::Error {
          code: LocalControlErrorCode::InvalidRequest,
          message: "fixture hotreload rejected".into(),
        },
      )
      .await
      .unwrap();
    };
    let (output, ()) = timeout(Duration::from_secs(10), async {
      tokio::join!(command.output(), owner)
    })
    .await
    .unwrap();
    let output = output.unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("fixture hotreload rejected"), "{error}");
    assert!(!error.contains("Type restart"), "{error}");
    assert!(
      timeout(Duration::from_millis(30), listener.accept())
        .await
        .is_err()
    );
  }
}

#[tokio::test]
async fn hotreload_uses_the_selected_bundle_and_verifies_the_same_daemon() {
  let home = isolated_profile();
  let bundle = install_candidate(&home);
  let expected = &bundle.manifest.components["ctmuxd"];
  let digest = &bundle.manifest.files["ctmuxd"].sha256;
  let socket = home.0.join("s");
  let listener = UnixListener::bind(control_socket_path(&socket).unwrap()).unwrap();
  let mut command = Command::from(home.command(&["hotreload", "ctmuxd", "--json", "--socket"]));
  command.arg(&socket).kill_on_drop(true);
  let (output, request) = timeout(Duration::from_secs(15), async {
    tokio::join!(command.output(), serve_reload(&listener, expected))
  })
  .await
  .unwrap();
  let output = output.unwrap();
  assert!(output.status.success(), "{output:?}");
  assert_eq!(
    Path::new(&request.executable),
    bundle.executable("ctmuxd").unwrap().canonicalize().unwrap(),
  );
  assert_eq!(&request.sha256, digest);
  let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
  assert_eq!(receipt["pid"], std::process::id());
  assert_eq!(receipt["instance_id"], request.expected_instance);
  assert_eq!(receipt["previous_generation"], request.expected_generation);
  assert_eq!(receipt["generation"], request.expected_generation + 1);
  assert_eq!(receipt["reload_id"], request.reload_id);
  assert_eq!(receipt["sha256"], *digest);
  assert_eq!(receipt["after"], serde_json::to_value(expected).unwrap());
  assert_eq!(
    Installations::new(&home.0)
      .active()
      .unwrap()
      .unwrap()
      .manifest,
    bundle.manifest,
  );
}

fn isolated_profile() -> Home {
  let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
  fs::create_dir_all(&target).unwrap();
  let unique = uuid::Uuid::new_v4().simple().to_string();
  let root = target
    .canonicalize()
    .unwrap()
    .join(format!("hotreload-{}", &unique[..12]));
  fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
  Home(root)
}

fn install_candidate(home: &Home) -> Bundle {
  let (components, mut files) = fixture_payload('b');
  let info = serde_json::to_string(&components["ctmuxd"]).unwrap();
  files.insert(
    "ctmuxd".to_owned(),
    format!("#!/bin/sh\n[ \"$#\" -eq 1 ] && [ \"$1\" = --component-info ] || exit 93\nprintf '%s\\n' '{info}'\n")
      .into_bytes(),
  );
  let manifest = Manifest::new(
    ctl_core::paths::native_target(),
    Source::Ci,
    components,
    &files,
  )
  .unwrap();
  let directory = home.0.join("stage");
  fs::DirBuilder::new()
    .mode(0o700)
    .create(&directory)
    .unwrap();
  let bundle = Bundle::stage(&directory, &manifest, &files).unwrap();
  Installations::new(&home.0).activate(&bundle).unwrap()
}

async fn serve_reload(listener: &UnixListener, candidate: &ComponentInfo) -> HotreloadRequest {
  let mut previous = candidate.clone();
  previous.build.source_revision = Some("a".repeat(40));
  previous.build.source_fingerprint = "a".repeat(64);
  let (mut stream, status, request) = accept_activation(listener, &previous).await;
  write_local_control_frame(
    &mut stream,
    &LocalControlServerMessage::HotreloadAccepted {
      reload_id: request.reload_id.clone(),
    },
  )
  .await
  .unwrap();
  drop(stream);
  send_status(
    listener,
    candidate,
    HotreloadStatus {
      generation: status.generation + 1,
      last_outcome: Some(HotreloadOutcome {
        reload_id: request.reload_id.clone(),
        result: HotreloadResult::Applied {
          previous_pid: None,
          sha256: request.sha256.clone(),
        },
      }),
      ..status
    },
  )
  .await;
  request
}

async fn accept_activation(
  listener: &UnixListener,
  previous: &ComponentInfo,
) -> (Stream, HotreloadStatus, HotreloadRequest) {
  let status = HotreloadStatus {
    supported: true,
    pid: std::process::id(),
    instance_id: "fixture-owner".to_owned(),
    generation: 5,
    last_outcome: None,
    recovery_allowed: false,
  };
  send_status(listener, previous, status.clone()).await;
  let mut stream = handshake(listener, previous).await;
  let Some(LocalControlClientMessage::ActivateHotreload { request }) =
    read_local_control_frame(&mut stream).await.unwrap()
  else {
    panic!("expected one hotreload request");
  };
  assert_eq!(request.expected_pid, status.pid);
  assert_eq!(request.expected_instance, status.instance_id);
  assert_eq!(request.expected_generation, status.generation);
  (stream, status, request)
}

async fn send_status(listener: &UnixListener, info: &ComponentInfo, status: HotreloadStatus) {
  let mut stream = handshake(listener, info).await;
  assert_eq!(
    read_local_control_frame(&mut stream).await.unwrap(),
    Some(LocalControlClientMessage::InspectHotreload),
  );
  write_local_control_frame(
    &mut stream,
    &LocalControlServerMessage::HotreloadStatus { status },
  )
  .await
  .unwrap();
}

async fn handshake(listener: &UnixListener, info: &ComponentInfo) -> Stream {
  let (mut stream, _) = listener.accept().await.unwrap();
  assert!(matches!(
    read_local_control_frame::<_, LocalControlClientMessage>(&mut stream).await.unwrap(),
    Some(LocalControlClientMessage::Handshake { protocol }) if protocol.accepts(LOCAL_CONTROL_PROTOCOL_VERSION)
  ));
  write_local_control_frame(
    &mut stream,
    &LocalControlServerMessage::HandshakeAccepted {
      protocol_version: LOCAL_CONTROL_PROTOCOL_VERSION,
      protocols: info.protocols.clone(),
      restart_supported: true,
      build: Some(info.build.clone()),
      data_protocol_version: Some(ctmux_proto::PROTOCOL_VERSION),
      managed_sessions_supported: true,
    },
  )
  .await
  .unwrap();
  stream
}
