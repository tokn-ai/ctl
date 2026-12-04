#!/bin/bash
set -euo pipefail

export PATH="$CARGO_TARGET_DIR/debug:$PATH"
export CTREAM_TEST_X11=:98 DISPLAY=:98 XDG_RUNTIME_DIR=/run/user/1000
logs=$(mktemp -d)
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  for pid in "${pids[@]}"; do wait "$pid" 2>/dev/null || true; done
  rm -rf "$logs"
}
trap cleanup EXIT

wait_for() {
  local attempt
  for attempt in {1..100}; do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep .1
  done
  return 1
}

window_manager_ready() {
  [[ $(xprop -root _NET_SUPPORTING_WM_CHECK) == *"window id # 0x"* ]]
}

listed_window_ready() {
  ctream windows "$1" --json | python3 -c \
    'import json, sys; sys.exit(not any(w["title"] == sys.argv[1] for w in json.load(sys.stdin)))' "$2"
}

# Exercise each local X11 transport alone. A display with both sockets would
# also work if the agent accidentally stopped using the abstract socket.
check_x11_socket() {
  local display=$1 disabled=$2 authority="$logs/$2.xauth"
  local socket="/tmp/.X11-unix/X${display#:}"
  touch "$authority"
  xauth -f "$authority" add "$display" . "$(mcookie)"
  Xvfb "$display" -screen 0 160x120x24 -nolisten tcp -nolisten "$disabled" \
    -auth "$authority" -noreset >"$logs/xvfb-$disabled" 2>&1 &
  pids+=("$!")
  wait_for env XAUTHORITY="$authority" xdpyinfo -display "$display" || {
    cat "$logs/xvfb-$disabled" >&2
    return 1
  }
  awk -v socket="$socket" -v disabled="$disabled" '
    $8 == socket { pathname = 1 }
    $8 == "@" socket { abstract = 1 }
    END {
      if (disabled == "unix") exit !(abstract && !pathname)
      exit !(pathname && !abstract)
    }
  ' /proc/net/unix || {
    echo "Xvfb $display did not isolate the expected X11 socket" >&2
    return 1
  }
  XAUTHORITY="$authority" ctream-agent 1.0.3 windows "$display" >/dev/null
  if XAUTHORITY=/dev/null ctream-agent 1.0.3 windows "$display" >/dev/null 2>&1; then
    echo "Window discovery on $display succeeded without the fixture cookie" >&2
    return 1
  fi
}

Xvfb "$DISPLAY" -screen 0 1280x720x24 -nolisten tcp -ac +extension Composite >"$logs/xvfb" 2>&1 &
pids+=("$!")
wait_for xdpyinfo || { echo 'X11 display did not become ready' >&2; cat "$logs/xvfb"; exit 1; }
# Map the fixture before starting Openbox, avoiding a map request during the
# window manager's startup. Then wait for ctream to see the managed window.
xmessage -title 'Ctream X11 fixture' -geometry 480x260+100+100 'Ctream fixture' >"$logs/xmessage" 2>&1 &
pids+=("$!")
wait_for xdotool search --onlyvisible --name '^Ctream X11 fixture$' || {
  echo 'X11 fixture window did not become ready' >&2
  cat "$logs/xvfb" "$logs/xmessage"
  xwininfo -root -tree
  exit 1
}
openbox >"$logs/openbox" 2>&1 &
pids+=("$!")
if ! wait_for window_manager_ready || ! wait_for listed_window_ready "$DISPLAY" 'Ctream X11 fixture'; then
  echo 'X11 window manager did not become ready' >&2
  cat "$logs/openbox"
  xwininfo -root -tree
  ctream windows "$DISPLAY" --json
  exit 1
fi

WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 \
  sway --unsupported-gpu -c /workspace/docker/ctream/sway.conf >"$logs/sway" 2>&1 &
pids+=("$!")
for attempt in {1..100}; do
  for socket in "$XDG_RUNTIME_DIR"/wayland-*; do
    if test -S "$socket"; then export WAYLAND_DISPLAY="${socket##*/}"; break 2; fi
  done
  sleep .1
done
test -S "$XDG_RUNTIME_DIR/${WAYLAND_DISPLAY:-missing}" || { cat "$logs/sway"; exit 1; }

export GDK_BACKEND=wayland GTK_MODULES=gail:atk-bridge NO_AT_BRIDGE=0
python3 /workspace/docker/ctream/window.py >"$logs/gtk" 2>&1 &
pids+=("$!")
if ! wait_for listed_window_ready "$WAYLAND_DISPLAY" 'Ctream Wayland fixture'; then
  echo 'Wayland fixture window did not become ready' >&2
  cat "$logs/sway" "$logs/gtk"
  exit 1
fi
timeout 90 "$1" --ignored --nocapture --test-threads=1 || {
  cat "$logs/sway" "$logs/gtk"
  exit 1
}
CTREAM_TEST_AGENT="$CARGO_TARGET_DIR/debug/ctream-agent" \
  timeout 90 "$2" --ignored --exact desktop::xvfb::desktop_over_webrtc --nocapture

# In Xvfb, "unix" selects the pathname socket and "local" the abstract socket.
check_x11_socket :96 unix
check_x11_socket :97 local
