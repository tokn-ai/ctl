# ctmux local control protocol

This document specifies the owner-only local-control endpoint exposed by ctmuxd
on Unix and Windows. It is separate from `ctmux-proto`: the latter carries
terminal sessions and may be relayed by `ctl-agent`; local control supports daemon
restart and task-owned session lifecycle operations and is never relayed.

## Endpoint and access boundary

For a configured data endpoint named `PATH`, the local-control endpoint is
`PATH.control`. Both endpoints live in the same validated per-user runtime
directory, are bound while the same startup lock is held, and are mode `0600`.
`ctmuxd` removes each endpoint only if its own listener inode still occupies the
path. On Windows, both endpoints are local named pipes with an owner-only DACL
and remote clients rejected; the control pipe appends `.control` to the data
pipe name. Both first instances are bound under the same startup lock.

`ctl-agent` connects only to the data endpoint. It must not discover, connect to,
or relay the control endpoint. A future remote daemon lifecycle feature needs a
separately authorized `ctl` service; it must not be added to raw `ctmux-proto`.

## Version 1 framing

The protocol uses length-prefixed JSON frames: an unsigned four-byte
big-endian payload length followed by UTF-8 JSON. A frame may be at most 64
KiB. Each connection has one handshake and may then request one operation.

```text
client                                      local ctmuxd control endpoint
------                                      ----------------------------
handshake { protocol: { build: 1, version: "1.0.1", supported_versions: ["1.0.1"] } }       ->
       handshake_accepted {
         protocol_version: "1.0.1",
         protocols: [ /* actual build, latest and supported contracts */ ],
         restart_supported: true,
         managed_sessions_supported: true
       }                                  <-
restart_daemon                         ->
       restart_accepted { terminated_sessions } <-
```

Errors are structured as:

```text
error { code, message }
```

Contract 1.0.1 error codes are `invalid_request`, `protocol_version_mismatch`,
`restart_unsupported`, `restart_in_progress`, and `internal`.

## Data frame statistics (1.1.4)

Run `ctmuxd --frame-statistics` on the daemon's host to query the selected
owner. Pass `--socket PATH` to select a different data endpoint. The command
uses the existing control listener and does not start a daemon.

After negotiating `1.1.4` or later, send `get_frame_statistics`. The
`frame_statistics` reply carries a `statistics` object.

- `uptime_ms` measures elapsed time since these counters started. Counters
  reset when the daemon starts, including after hotreload.
- `received` and `sent` map data frame types to `frames` and `bytes`. They count
  fully decoded incoming frames and fully written outgoing frames, including
  each four-byte length prefix. Types with zero traffic may be omitted.
  With data contract 1.4.27 or newer, `received.set_delivery_mode` counts delivery hints
  and `sent.screen_delta` counts compact paints. Add `sent.output` and
  `sent.screen_delta` for total live presentation traffic. Byte counts reflect
  what crossed the wire, including both offsets in a delta.
  With data contract 1.5.30 or newer, `received.history_zstd_request` counts
  opt-in requests. `sent.history_page` counts the actual bytes sent across
  raw, compact and Zstandard pages, including their headers.
  With data contract 1.5.31 or newer, `received.subscribe_events` counts subscription
  requests and `sent.event` includes snapshot frames and live changes.
  With 1.5.32 or newer, `received.edit_pane` counts placement, close and
  undo requests. `sent.pane_edited` counts successful replies, including
  unchanged placements. Neither counter contains terminal IDs or tickets.
  With 1.5.33 or newer, `received.capture_pane` and `sent.pane_captured` count
  requests and successful replies. Only frame counts and byte totals appear
  in statistics. A capture generates no attachment or history page.
  With 1.5.34 or newer, `received.send_pane` counts explicit input requests
  and `sent.pane_sent` counts successful write receipts. These counters
  omit terminal IDs and input. A refused write contributes to `sent.error`.
- `checkpoint_reasons` counts successfully sent checkpoints from
  `client_request`, `replay_gap`, and `geometry_change`. `initial_attach` counts
  checkpoints embedded in `attached` replies, including resumes that need one.
- `repeated_history_pages` counts pages containing any previously sent history
  bytes. `repeated_history_payload_bytes` counts the decoded overlap with the
  previously served contiguous prefix, within a snapshot or across consecutive
  unexpired, hash-identical snapshots on the same connection.

Compare two samples of the same running daemon for rates. Counters are sampled
independently while traffic continues. The reply contains only aggregate
counts and elapsed time.

## Coordinated restart semantics

The GUI preflights the control handshake while its current attachment remains
live. If the normal data endpoint is reachable but the control endpoint is
absent or incompatible, it returns `daemon_restart_unsupported` and does not
detach the active view. If no daemon is reachable, the GUI may start a new one
normally; there is nothing to terminate.

After `restart_daemon` is accepted, `ctmuxd` uses one lifecycle gate to stop new
session creation and attachment admission, snapshot every existing session,
and request every session's termination. It then closes existing data
connections, so a stalled client cannot pin the shutdown; a connected
attachment may observe its usual terminal `session_ended` event before that
close. The daemon exits naturally only after all sessions and data/control
connections have drained. The caller waits until both socket endpoints are
unavailable before it starts the replacement daemon.

No participant sends a process signal or unlinks a live socket. Before the
restart is accepted, failure is non-destructive. After acceptance, sessions are
deliberately being terminated; a later drain or replacement failure is reported
without forcing the old daemon down. Since `ctmuxd` owns the PTYs, restart cannot
preserve an interactive session and is not a substitute for protocol-version
compatibility.


## Managed interactive sessions

The additive `managed_sessions_supported` handshake capability defaults to
false when omitted by older daemons. Taskd requires it before registering an
interactive run intent. Existing restart clients may ignore this field.

A lifecycle request is a `manage_session` frame with `task_id`, `run_id`,
`expected_instance`, and a nested `operation`. Task and run IDs must be UUIDs.
Operations are:

| Operation object | Behavior |
| --- | --- |
| `{ "operation": "status" }` | Read the instance UUID and optional session lifecycle. |
| `{ "operation": "start", "command": { "program": "…", "arguments": [] }, "working_directory": null }` | Create a PTY once for this task/run pair or return its existing session. |
| `{ "operation": "stop" }` | Terminate the session; an absent run is retired without launching it. |
| `{ "operation": "release" }` | Acknowledge a finished result; a running session cannot be released. |

Every response is `managed_session` with `instance_id` and either `session: null`
or a session containing `session_id`, `running`, and nullable `exit_code`.
Status permits a null expected instance. Mutations require the exact instance
UUID returned by status, and execute under the same gate as cooperative restart.
A replacement ctmuxd must never accept creation or termination for an old instance.
Repeated start returns the same session even after it has exited, until release.
Released or cancelled run IDs reject later start requests.

Taskd saves run intent and the instance UUID before sending start. It polls
lifecycle metadata without reading, duplicating, or forwarding terminal output.
A restart of ctl-taskd can finish pending creation or recover the original session
by task/run identity. Uncertain responses retain an active `unknown` run and
block a new start; an absent or replaced ctmuxd fails the run. Reconciliation
never auto-starts ctmuxd. Only an explicit task start may launch it.

Ctmuxd keeps ended managed sessions and their exit results until ctl-taskd persists
its result and sends release. Unacknowledged outcomes keep ctmuxd alive even if
its ordinary session list is empty. Outcome retention lasts for that ctmuxd
instance, not across its crash or replacement. An explicit cooperative restart
terminates live managed sessions and discards retained outcomes so they do not
prevent daemon drain. Taskd then records the loss with an unknown exit code.

Released run IDs retain small tombstones to prevent delayed creation from
resurrecting an old run. Each ctmuxd instance accepts at most 4096 distinct managed
run IDs; existing runs remain controllable at that limit. After stopping tasks,
restart ctmuxd to reset the limit. Tombstones alone do not prevent normal idle
exit. ctl-taskd retains the backend endpoint in each run so changing its runtime
configuration does not silently redirect recovery to another endpoint.

The task CLI uses published protocol `1.0.4`. On-disk task state remains schema version
1 with optional interactive metadata; older background records are accepted.
State replacement is atomic, with recovery designed for process crashes; no
power-loss durability guarantee is added here. The latest completed result is
persisted before release, and acknowledgement is retried after ctl-taskd restart.


### Restarting ctl-taskd

Use **Restart ctl-taskd** in the desktop app command palette, or run
`ctl taskd restart`, after updating the task daemon. The app command can also
be assigned a shortcut under **Configure Keyboard Shortcuts**. It starts ctl-taskd when
absent, or cooperatively replaces an idle daemon. All tasks must be stopped
first with `ctl task stop <task>`; restart refuses active tasks, including
interactive ones, and never force-kills the daemon. Registered definitions,
last-run results, the data directory, and the ctmux endpoint are retained.
Remote ctl-taskd control is not supported yet.

Lifecycle control uses version 2 independently of the task protocol. A framed
`restart_daemon { protocol: { build: 2, version: "1.0.2", supported_versions: ["1.0.2"] } }` is sent as the first message on the
local task endpoint without a task handshake. The daemon serializes acceptance
with task mutations and responds with `restart_accepted { data_directory,
ctmux_socket }`, or `error { message }`. After acceptance it drains client
connections; EOF on the requesting connection means the endpoint and state lock
have been released. The client starts the replacement and verifies the current
task-protocol handshake before reporting success.

Daemons predating lifecycle control require a one-time manual stop after their
tasks have been stopped. The command reports this limitation instead of finding
and killing processes by name.
