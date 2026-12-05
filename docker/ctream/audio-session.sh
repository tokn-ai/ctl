#!/bin/bash
# Give the audio integration test its own server with a synthetic default sink.
set -euo pipefail
runtime=$(mktemp -d)
export XDG_RUNTIME_DIR=$runtime PULSE_SERVER="unix:$runtime/pulse.sock"
export HOME=$runtime CTREAM_TEST_AUDIO=private
pulseaudio -n --daemonize=no --exit-idle-time=-1 \
  --load="module-native-protocol-unix socket=$runtime/pulse.sock" \
  --load="module-null-sink sink_name=other rate=48000 channels=2" \
  --load="module-null-sink sink_name=ctream_test rate=48000 channels=2" >"$runtime/server.log" 2>&1 &
server=$!
cleanup() {
  kill "$server" 2>/dev/null || true
  wait "$server" 2>/dev/null || true
  rm -rf "$runtime"
}
trap cleanup EXIT
for _ in {1..100}; do
  if pactl info >/dev/null 2>&1; then break; fi
  sleep .05
done
pactl info >/dev/null || { cat "$runtime/server.log"; exit 1; }
pactl set-default-sink ctream_test
timeout 60 "$1" --ignored --exact native_audio_lanes --nocapture
if [[ $# -gt 1 ]]; then
  PULSE_SINK=ctream_test PULSE_SOURCE=ctream_test.monitor \
    timeout 30 "$2" --ignored --exact preview_mixes_and_stops_independent_playback_streams --nocapture
fi
