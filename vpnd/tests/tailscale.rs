#![cfg(feature = "tailscale")]

use std::path::Path;

#[test]
fn embedded_tsnet_with_local_control_and_peer() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR"));
  let target = root.join("../target");
  std::fs::create_dir_all(&target).unwrap();
  let temp = tempfile::Builder::new()
    .prefix("vpnd-tsnet-test-")
    .tempdir_in(target)
    .unwrap();
  let go = std::env::var_os("GO").unwrap_or_else(|| "go".into());
  let result = ctl_core::process::background_std_command(go)
    .current_dir(root.join("tsnet"))
    .env_remove("TS_AUTHKEY")
    .env_remove("TS_AUTH_KEY")
    .env_remove("TS_CLIENT_SECRET")
    .env_remove("TS_CLIENT_ID")
    .env_remove("TS_ID_TOKEN")
    .env("VPND_TEST_BINARY", env!("CARGO_BIN_EXE_vpnd"))
    .env("GOWORK", "off")
    .env("TMPDIR", temp.path())
    .env("TEMP", temp.path())
    .env("TMP", temp.path())
    .args([
      "test",
      "-mod=readonly",
      "-tags=ts_omit_logtail",
      "-count=1",
      // Allow for repeated sign-ins and state-file restarts on Windows shares.
      "-timeout=6m",
      ".",
    ])
    .status()
    .unwrap();
  assert!(result.success(), "embedded Tailscale integration failed");
}
