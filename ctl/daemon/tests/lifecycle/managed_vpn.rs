use super::{Client, DaemonStatus, Duration, IsolatedOwner, Stdio, sleep, stop_owner, timeout};
use ctl_ipc::vpn::Client as VpnClient;
use ctl_ipc::{VpnConnection, VpnSettings, VpnState};
use sha2::{Digest as _, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

// A matched worker with no provider services, network or keychain access.
// Real stdin/stdout pipes exercise framing, lifecycle and secret handling.
const WORKER: &str = r#"#!/bin/bash
set -e
[[ $# = 1 && $1 = --managed && -z "$TS_AUTHKEY" ]] || exit 2
IFS= read -r frame
case "$frame" in
  *'"provider":"tailscale"'*)
    [[ "$frame" = *'"state_key":"'* && "$frame" = *'.state"'* ]] || exit 3
    echo started >> "$HOME/events"
    trap 'echo stopped >> "$HOME/events"' EXIT
    echo '{"event":"login","url":"https://login.tailscale.com/a/SignIn"}'
    while [[ ! -f "$HOME/approved" ]]; do /bin/sleep 0.03; done
    echo '{"event":"ready","endpoint":"socks5h://127.0.0.1:54321","device":{"hostname":"test","username":"fixture","tailnet":"test-net"}}'
    while IFS= read -r -n 1 operation; do
      [[ "$operation" = p ]] || exit 4
      echo '{"event":"peers","peers":[{"node_id":"node1","name":"box","dns_name":null,"addresses":["100.64.0.1"],"online":true,"os":"linux"}],"incomplete":false}'
    done
    ;;
  *'"password":"test-sensitive-value"'*)
    echo 'test-sensitive-value' >&2
    echo '{"event":"failed","reason":"connect"}'
    ;;
  *) exit 5 ;;
esac
"#;

async fn launch() -> (IsolatedOwner, tokio::process::Child, VpnClient) {
  let directory =
    std::env::temp_dir().join(format!("cv-{:08x}", uuid::Uuid::new_v4().as_fields().0));
  ctl_core::private_fs::create_directory(&directory).unwrap();
  let owner = IsolatedOwner(directory);
  let executable = owner.0.join("vpnd");
  fs::write(&executable, WORKER).unwrap();
  fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
  let state = owner.0.join("tailscale");
  ctl_core::private_fs::create_directory(&state).unwrap();
  let name = hex::encode(Sha256::digest(b"tailnet"));
  ctl_core::vpn_vault::fixture_key(&state.join(name).with_extension("state")).unwrap();
  let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_ctld"))
    .arg("--socket")
    .arg(owner.socket())
    .env("HOME", &owner.0)
    .env("CTL_DATA_DIR", &owner.0)
    .env("CTL_VPND_BIN", &executable)
    .env("TS_AUTHKEY", "not-for-worker")
    .env_remove("CTLD_ASKPASS")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  let client = Client::new(owner.socket());
  timeout(Duration::from_secs(10), async {
    while !matches!(client.probe().await.unwrap(), DaemonStatus::Running { .. }) {
      sleep(Duration::from_millis(20)).await;
    }
  })
  .await
  .unwrap();
  let vpn = VpnClient::new(owner.socket());
  (owner, child, vpn)
}

#[tokio::test]
async fn managed_sign_in_discovery_stop_and_broker_shutdown() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let (owner, mut child, client) = launch().await;
  let connection = VpnConnection {
    connection_id: "tailnet".into(),
    name: "Managed".into(),
    settings: VpnSettings::Tailscale {
      hostname: None,
      accept_routes: true,
    },
  };
  let login = client.start_connection(connection.clone()).await.unwrap();
  assert_eq!(
    login.auth_url.as_deref(),
    Some("https://login.tailscale.com/a/SignIn")
  );
  assert_eq!(login.state, VpnState::Starting);
  assert!(!login.is_route_ready());
  assert!(client.tailscale_peers().await.unwrap().profiles.is_empty());
  assert!(client.forget_tailscale_identity("tailnet").await.is_err());
  fs::write(owner.0.join("approved"), []).unwrap();
  let ready = timeout(Duration::from_secs(5), async {
    loop {
      let status = client.list().await.unwrap().connections.pop().unwrap();
      if status.is_route_ready() {
        break status;
      }
      sleep(Duration::from_millis(20)).await;
    }
  })
  .await
  .unwrap();
  assert_eq!(ready.hostname.as_deref(), Some("test"));
  assert_eq!(ready.tailnet.as_deref(), Some("test-net"));
  assert_eq!(ready.username.as_deref(), Some("fixture"));
  assert!(ready.auth_url.is_none());
  assert_eq!(
    client.start_connection(connection.clone()).await.unwrap(),
    ready
  );
  let peers = client.tailscale_peers().await.unwrap();
  assert!(!peers.incomplete);
  assert_eq!(peers.profiles["tailnet"][0].name, "box");
  client.stop_id("tailnet").await.unwrap();
  assert_eq!(
    client.list().await.unwrap().connections,
    Vec::<ctl_ipc::VpnStatus>::new()
  );
  let events = owner.0.join("events");
  assert_eq!(fs::read_to_string(&events).unwrap(), "started\nstopped\n");
  client.start_connection(connection).await.unwrap();
  stop_owner(&owner.socket()).await;
  assert!(
    timeout(Duration::from_secs(6), child.wait())
      .await
      .unwrap()
      .unwrap()
      .success()
  );
  assert_eq!(
    fs::read_to_string(events).unwrap(),
    "started\nstopped\nstarted\nstopped\n"
  );
}

#[tokio::test]
async fn provider_errors_are_typed_and_do_not_reveal_secrets() {
  let _guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
  let (owner, mut child, client) = launch().await;
  let result = client
    .start_connection(VpnConnection {
      connection_id: "work".into(),
      name: "Work".into(),
      settings: VpnSettings::Openconnect {
        url: "https://example.test".into(),
        username: "test-user".into(),
        password: zeroize::Zeroizing::new("test-sensitive-value".into()),
        auth_method: None,
        target_ip: None,
      },
    })
    .await
    .unwrap_err()
    .to_string();
  assert!(result.contains("could not connect"), "{result}");
  assert!(!result.contains("test-sensitive-value"));
  assert_eq!(
    client.list().await.unwrap().connections,
    Vec::<ctl_ipc::VpnStatus>::new()
  );
  client.forget_tailscale_identity("tailnet").await.unwrap();
  assert!(
    !fs::read_dir(owner.0.join("tailscale"))
      .unwrap()
      .any(|entry| entry
        .unwrap()
        .path()
        .extension()
        .is_some_and(|e| e == "key"))
  );
  stop_owner(&owner.socket()).await;
  assert!(
    timeout(Duration::from_secs(6), child.wait())
      .await
      .unwrap()
      .unwrap()
      .success()
  );
}
