//! Fake container engine shared by the lease and inventory tests.

use std::fs;

use super::*;

pub(crate) const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const OTHER_ID: &str =
  "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub(crate) struct Fixture {
  pub(crate) root: PathBuf,
  pub(crate) engine: ContainerEngine,
}

impl Fixture {
  pub(crate) fn new() -> Self {
    let root = std::env::temp_dir().join(format!("ctld-shared-vpn-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let engine = root.join("engine");
    ctl_core::test_fixtures::shell_command(
      &engine,
      r#"#!/bin/sh
set -eu
root=${0%/*}
printf '%s\n' "$*" >> "$root/calls"
printf '%s\n' "$*" >> "$root/calls-${0##*/}"
case "$1" in
  ps) cat "$root/inventory" ;;
  container)
    id=$3
    if [ -f "$root/unavailable" ]; then
      printf '%s\n' 'Cannot connect to the container engine' >&2
      exit 1
    fi
    if [ -f "$root/delay-inspect" ]; then
      mkdir "$root/active-$$"
      set -- "$root"/active-*
      printf '%s\n' "$#" >> "$root/concurrency"
      sleep 0.1
      rmdir "$root/active-$$"
    fi
    if [ -f "$root/inspect-$id" ]; then
      cat "$root/inspect-$id"
    else
      printf '%s\n' "Error: No such container: $id" >&2
      exit 1
    fi
    ;;
  exec)
    if [ "${3:-}" = tailscale ] && [ "${7:-}" = --peers=true ]; then
      exec cat "$root/peers-$2"
    fi
    if [ -f "$root/health-failed-$2" ] && [ "$3" = /usr/local/bin/vpn-healthcheck ]; then
      exit 1
    fi
    if [ -f "$root/heartbeat-failed" ]; then
      : > "$root/heartbeat-rejected"
      exit 1
    fi
    ;;
  rm) : ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::write(root.join("inventory"), "").unwrap();
    Self {
      root,
      engine: ContainerEngine::Native(engine),
    }
  }

  pub(crate) fn inspect(&self, name: &str, value: &serde_json::Value) {
    fs::write(
      self.root.join(format!("inspect-{name}")),
      serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
  }

  pub(crate) fn calls(&self) -> Vec<String> {
    fs::read_to_string(self.root.join("calls"))
      .unwrap_or_default()
      .lines()
      .map(str::to_owned)
      .collect()
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.root);
  }
}

pub(crate) fn inspection(
  metadata: &RuntimeMetadata,
  id: &str,
  running: bool,
  state: &str,
) -> serde_json::Value {
  let mut labels: HashMap<String, String> = labels_arguments(metadata)
    .unwrap()
    .as_chunks::<2>()
    .0
    .iter()
    .map(|argument| argument[1].split_once('=').unwrap())
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect();
  labels.insert("io.ctl.vpn.creator".into(), "creator-test".into());
  serde_json::json!([{
    "Id": id,
    "Name": format!("/{}", container_name(metadata).unwrap()),
    "Config": { "Labels": labels },
    "State": { "Running": running, "ExitCode": 0, "Status": state, "Health": { "Status": "healthy" } },
    "NetworkSettings": { "Ports": { "1080/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "23456" }] } }
  }])
}
