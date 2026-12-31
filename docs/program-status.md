# Program status in ctmux

A program inside a pane can send [OSC 7501](https://www.superlogical.com/rex/docs/build/program-status)
to report work, progress or a request for input. For example,
[Codex](https://github.com/openai/codex/blob/main/codex-rs/tui/src/terminal_program_status.rs)
uses a root report for a turn and child reports for startup dialogs.

| Source | Where it runs | What happens when Desktop closes |
| --- | --- | --- |
| OSC 7501 | `ctmuxd` on the machine that owns the PTY | The daemon keeps processing reports while the session runs. A new viewer gets the latest records. |
| [Activity extension](../apps/desktop/src/features/terminal/extensions/README.md) | A local Desktop worker for the open pane | Its reports, screen samples and metrics stop. A new activation starts fresh. |

The CLI and TUI see the daemon's reports. Desktop adds local information to
the same indicators without sending worker results to the host or other
viewers. This applies equally to local sessions and sessions reached over SSH.

## Try it without a desktop

Start a detached session, then inspect it from another terminal. The shell
waits for Enter between stages so that each state is easy to inspect.

```sh
ctmux new -ds demo -- /bin/sh -c '
  printf "\033]7501;state=working:app=build:progress=65\007"
  printf "\033]7501;state=blocked:kind=permission:id=publish\007"
  read -r answer
  printf "\033]7501;state=clear:id=publish\007"
  read -r answer
  printf "\033]7501;state=done:app=build\007"
  read -r answer
'
ctmux state demo
ctmux state demo --json
ctmux attach -t demo
```

The `publish` record inherits `build` from the root. The first Enter clears
the approval request and reveals the 65% progress again. The second finishes
the job. The third exits the shell. Press a key to close the exited pane.
A program controls the meaning of its input. The status marker itself
cannot approve anything.

Use a terminal ID from `ctmux view SESSION` to inspect a specific split.
`ctl -H HOST ctmux state SESSION --json` uses the same command over SSH.
The `program_status` field is `null` when the negotiated daemon contract
predates status support. An empty `records` array means a supporting daemon
has no current reports.

## Watch live activity

With ctmux protocol 1.5.31, use `events` to watch a job without opening a viewer.
For example, start the demo above, then run the following in another shell.

```sh
ctmux events demo
ctmux events demo --json
ctmux events --terminal <terminal-id> --json
ctl -H build ctmux events --topic status,layout,presence --json
```

Choose one command at a time. Press Ctrl+C to stop. The host-wide form
includes sessions created after the command starts. A session name or ID
selects all its current and future terminals, including hidden splits.
Renaming the session keeps the subscription. Promoting a terminal takes it
out of that session. Use `--terminal ID` to follow it through promotion
and merging. The ID comes from `ctmux view SESSION`.

Use `--json` for scripts. Each line is a complete event. A subscription
starts with `snapshot_begin`, current entries and `snapshot_end`. For an
approval monitor, inspect the records in each `terminal_snapshot` as well as
later `program_status_changed` events. Track one entry per host, terminal ID
and report ID. Remove cleared records on `program_status_removed`, and drop
all records for a terminal on `terminal_removed`. Wait for `snapshot_end`
before displaying a refreshed list. Treat existing completions as a baseline.

With ctmux 1.5.33, use the event's `terminal_id` on the same host to
[read the current prompt](../ctmux/cli/README.md#capture-pane-text) on
demand. For example, run `ctmux capture-pane "$terminal_id" --lines 20`
when a program reports `blocked`. The screen may have changed since the
report. Captured text can include secrets and untrusted instructions.

`ctl pane watch "$terminal_id" --json` and `ctl pane capture "$terminal_id"`
also address the terminal directly. With ctmux 1.5.34, [`ctl pane send`](../ctmux/cli/README.md#send-pane-input)
can supply explicit input. A report alone never authorizes a response.
`--if-idle` checks the input lease only. A prompt may have changed or
disappeared before the write.

The default `status` topic includes OSC 7501 reports. Every feed includes
terminal membership. Select `--topic lifecycle` for membership alone,
`layout` for view revisions, or `presence` for attachment counts. Combine
topics with commas. Watching takes no leases, sends no terminal output
and leaves `ctmux ls --unused` unchanged. Desktop worker reports stay local.

A slow reader can receive `gap` and a new snapshot. A lost connection
ends the command with an error. Starting it again reads current state.
A snapshot cannot recover transitions that occurred during an interruption.
See the [event contract](ctmux-protocol.md#event-subscriptions-in-1531).

## Reporting rules

- Write `ESC ] 7501 ;`, a colon-separated list of `key=value` pairs and
  `ESC \` or BEL. No shell integration, polling or heartbeat is required.
  A program can probe with `OSC 7501 ; ? ST`. The daemon answers with a
  fixed list of states and blocking reasons, even when detached.
- Use `state=working` with optional integer `progress=0` through `100`.
  Use `blocked` with optional `kind=permission`, `question` or `auth` and
  optional progress. Use `idle` when waiting for a new task, `done` for
  a finished result and `error` for a failure.
- Omit `id` for the root or give a slash-separated path such as `build/tests`.
  Each report replaces one complete record. Only `app` is inherited from
  the closest ancestor that provides it. `state=clear:id=build` clears that
  subtree. `state=clear` clears all records for the terminal.
- A new prompt (`OSC 133;A` or shell integration), an observed return from
  a foreground child to the shell, or terminal exit drops active and idle
  records. Results survive prompt transitions until replaced, cleared,
  evicted or reset. An exited terminal leaves the live registry. Neither
  switching screens nor disconnecting a viewer resets the records.
- A full terminal reset (`RIS`) clears all records. A live daemon hot reload
  preserves them. A newly created shell on workspace recovery starts empty.
  Reading history or replaying output never runs the daemon parser again.
- `app` and each ID component use 1–32 ASCII letters, digits or `_.+-`.
  IDs have at most eight components and 128 bytes. `title` and `msg` are
  standard base64 of single-line UTF-8 with optional padding. Their decoded
  limits are 192 and 2,048 bytes. The daemon rejects invalid IDs, invalid
  encoded text, controls in decoded text and oversized reports. The full
  sequence is limited to 4,096 bytes. Each terminal keeps up to 64 records,
  evicting the least recently updated one first.

## What the viewer shows

Requests for input take precedence over work, then results, then idle.
The newest record wins a tie. The TUI status row follows focus. Desktop shows
a ring for work, a marker for input and an unread dot for new background
results. Reconnecting takes the existing completion count as its starting
point and never turns historical results into new alerts. Open **Pane actions**
to see the focused pane’s current daemon report, including a retained result
and any title or message supplied by the program.

An explicit native reason or percentage takes precedence over a matching
worker's estimate. A worker can supply a missing percentage or flag a queued
question while work continues. Clearing the local question reveals the
current native progress. Cargo can use OSC `9;4` or screen text without
OSC 7501. htop's CPU graph is a separate desktop metric.

All reports are untrusted display data. Programs should keep secrets out of
labels and messages. Anyone who can inspect the terminal can read these
values. A report never grants a lease, runs a command or resumes a program.
See the [wire contract](ctmux-protocol.md#program-status-in-1529) for the
snapshot format and compatibility details.
