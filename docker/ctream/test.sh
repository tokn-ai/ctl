#!/bin/bash
set -euo pipefail

# The checkout is mounted read-only. Cargo artifacts stay in the build volume.
cargo build --locked --features ctream-agent/test-fixtures -p ctream-cli -p ctream-agent -p ctream-wayland-input --bins
cargo test --locked --features ctream-agent/test-fixtures -p ctream-driver -p ctream-driver-capture -p ctream-driver-input \
  -p ctream-driver-codec -p ctream-driver-audio -p ctream-platform -p ctream-client -p ctream-agent
test_binary() {
  local target=$1
  shift
  cargo test --locked --no-run --message-format=json "$@" |
    python3 -c '
import json, sys
executable = None
for line in sys.stdin:
  message = json.loads(line)
  if message.get("target", {}).get("name") == sys.argv[1] and message.get("executable"):
    executable = message["executable"]
if executable is None:
  raise SystemExit(f"Cargo did not produce the {sys.argv[1]} test")
print(executable)
' "$target"
}

desktop=$(test_binary linux_session -p ctream-agent --features test-fixtures --test linux_session)
browser=$(test_binary ctream_browser -p ctream-browser --features ctream-agent/test-fixtures --lib)
audio=$(test_binary linux_audio -p ctream-client --test linux_audio)
devices=$(test_binary native_device -p ctream-driver-audio --features native-device --test native_device)
runuser -u ctream-test -- env CTREAM_TEST_AGENT="$CARGO_TARGET_DIR/debug/ctream-agent" \
  bash /workspace/docker/ctream/audio-session.sh "$audio" "$devices"

exec runuser -u ctream-test -- dbus-run-session -- \
  bash /workspace/docker/ctream/session.sh "$desktop" "$browser"
