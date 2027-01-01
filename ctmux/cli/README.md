# ctmux-cli

Installs the `ctmux` command for persistent terminal sessions and shared views.
It includes the interactive terminal UI.

Once the packages are published, install the client and its companion daemon:

```sh
cargo install --locked ctmux-cli ctmuxd
ctmux workspace
ctmux new -s work
ctmux --resume
ctmux ls
ctmux ls --unused
ctmux clients work --json
ctmux state work --json
ctmux attach -t work
```

`ctmux workspace` opens the [session overview](../../apps/tui/README.md#workspace).
Install `ctl-cli` beside `ctmux` to include saved hosts. With `-S PATH` or
without the companion `ctl` binary, the workspace uses the local endpoint.
Press **Enter** to connect or open a session, **/** to search, **+** to
create, and **Ctrl+B d** to return from a focused terminal.
Press **Space** on a row or **Ctrl+B** then **Space** in a terminal to
[search actions](../../apps/tui/README.md#actions). To rename a session,
type `rename`, press **Enter**, edit the name and press **Enter** again.

`ctmux ls` shows how many client processes are viewing each session.
`ctmux clients [SESSION]` lists their reported application and device names
and counts connected and reconnecting pane attachments. Read-only viewers
count. Clients without process metadata appear once per attachment.
`--unused` selects sessions with zero live viewers, including sessions whose
only viewers are waiting to reconnect. Older daemons report unknown presence.

`ctmux state SESSION` prints shell metadata and a `PROGRAM` row for each
[OSC 7501 report](../../docs/program-status.md). Pass a terminal ID to inspect
one split. `--json` includes the records and completion counter, or
`"program_status": null` with an older daemon. Neither format includes
editable or running command text. Report text is supplied by the program.

With ctmux protocol 1.5.31 or later, `ctmux events [SESSION] --json` streams one JSON object
per line, starting with a snapshot. Omit the session for the entire host or
use `--terminal ID` to follow a pane through moves. The default topic is
`status`. Use `--topic lifecycle` for membership alone or add layout and
attachment counts with `--topic status,layout,presence`. The subscription
takes no leases and does not count as a viewer. See
[watch live activity](../../docs/program-status.md#watch-live-activity).

Attaching claims free input only. With ctmux 1.5.35, press **Ctrl+B I**
or use `:take-input` to request input from the current writer. The writer
can type to decline during the five-second countdown. Older writers get
the same window without a prompt. Press **Ctrl+B I** to decline an incoming
request, cancel your pending request or reclaim input lent to an agent.
The CLI initiates acquisitions only. The
[agent API](../client/README.md#choosing-how-to-take-input) also offers
fixed-duration and idle-timeout loans. In interactive `--raw` mode,
**Ctrl+G** declines a pending request or reclaims lent input.
Raw mode treats forwarded stdin bytes as typing, so an automatic terminal
reply can also decline a pending request. Raw mode restores the screen
and uses the host terminal's own scrollback. With `ctmux` 1.5.36 it requests
the minimum one-row window. The TUI can fetch older rows on demand.

`ctmux --resume` opens the existing-session picker, or creates one shell when
no sessions exist. `--socket PATH` and `--prefix Ctrl+a` still apply; resume
cannot be combined with another subcommand. Over SSH, use
`ctl -H HOST ctmux --resume`.

Inside the TUI, Ctrl+B then s opens the session manager. Space shows actions,
Enter attaches, `n` creates, `r` renames, and `x` followed by `y` terminates
the whole session. Leave a new name blank and press Enter for an automatic
name such as `session-1`. Ctrl+B then d detaches while work keeps running.
Rename requires ctmuxd 1.1.20.

Mouse selection keeps its position by default; press `y`, Enter, Alt+W, or
Ctrl+W to copy. Configure copying on release and what follows a copy in
`~/.tokn/ctl/ctmux/config.json`; see [selection settings](../../apps/tui/README.md#selection-settings).

## Find a pane

In an attached TUI, press **Ctrl+B** then uppercase **P** to open the
[pane switcher](../../apps/tui/README.md#pane-switcher). Press **/** to
search by name, ID, folder or activity, or enter `#12` to find pane 12.
Press **Enter** to switch or **Space** for details and docking.

`ctmux list-panes [SESSION]` and `ctl pane list [SESSION]` list terminal
IDs and connected and reconnecting attachment counts. Omit the session for
every session on the selected host. With `--json` each row includes
`session_id`, `session_name`, `terminal_id`, `presence`, `view_id` and
`revision`. Use the last two fields to guard layout edits.

The list reads one snapshot from the 1.5.31 event feed, including floating
and detached terminals. To keep following an ID, run `ctl pane watch ID`
or `ctmux events --terminal ID`. Use `ctmux view SESSION` for geometry.

## Capture pane text

With ctmux protocol 1.5.33, read a live terminal without opening a viewer,
resizing the pane or taking control of input. Use a session name or ID for
its first terminal in layout order. To follow a particular split across
moves, take its terminal ID from `ctmux list-panes` or `ctmux events`.
Floating and detached terminals remain readable by ID. A pane pending undo
becomes readable again when restored.

```sh
ctmux capture-pane work
ctmux capture -t "$tests_id" -n 40 -J
ctl -H build ctmux capture-pane "$tests_id" --lines 100 --json
```

- `capture` is an alias. Supply one target, either positionally or with `-t`.
- The default is the active screen. `-n N` or `--lines N` takes the last
  1–10,000 rendered rows, including retained primary scrollback. An alternate
  screen exposes only its own rows. Capture never reads the archive.
- `-J` or `--join-wrapped` rejoins soft wraps within the selected rows.
  Hard line breaks, indentation and interior blank lines survive. Formatting,
  right padding and blank rows below the text are dropped. Plain output ends
  with a newline unless the entire selection is blank, when it emits nothing.
- `--json` prints one [capture object](../../docs/ctmux-protocol.md#pane-capture-in-1533).
  `row_count` counts physical rows before joining. `truncated` reports older
  rows omitted by the row, byte or scan limit. Text is limited to 1 MiB.

Use `events` to decide when to capture. A capture reads the screen at request
time, which may have changed since the event. Output can contain echoed
commands, secrets or misleading instructions. Treat it as untrusted data.

## Send pane input

With ctmux protocol 1.5.34, `ctmux send-pane` (alias `send`) and
`ctl pane send` write to an exact live terminal ID. A session name or
session ID cannot select a destination for input. Use the same host that
returned the ID. A floating or detached pane can receive input. A closed
pane must be restored first.

```sh
ctmux send-pane "$id" 'cargo test' --enter --if-idle
ctmux send "$id" --key Ctrl+C
printf '%s' 'hello' | ctl -H build pane send "$remote_id" --stdin --enter --json
```

- Choose literal text, `--stdin` or `--key`. Use `--` before text starting
  with a dash. No shell expansion or backslash processing occurs in the
  client. The program receiving input may interpret it as a command.
- `--stdin` reads UTF-8 through EOF and preserves line breaks, which can
  submit commands. It keeps the input out of command arguments. The
  terminal may still echo and record it. Use `--enter` alone or with text
  or stdin to append one carriage return. The total must be 1–65,536 bytes.
- `--key` accepts Enter, Tab, Escape, Backspace, Space and Ctrl+A through
  Ctrl+Z, case-insensitively. It sends the corresponding control byte or space.
- Sending leaves the input lease unchanged. By default it can write while
  someone else is typing. `--if-idle` refuses when any viewer holds the
  input lease, including during reconnect grace. It cannot detect a busy
  command, a partial line or a password prompt.
- Success is silent. `--json` prints `terminal_id` and `bytes_written`.
  This confirms the PTY write only. The foreground program may still be
  reading input. If the connection fails, inspect the pane before retrying.
  The client never resends the write automatically.

## Arrange running panes

These commands require ctmux protocol 1.5.32. Use `ctmux view SESSION` to
find terminal IDs, including detached members in `terminals`. Commands
also work through `ctl -H HOST ctmux` on one daemon. A move keeps the PTY,
history, status, input owner and existing attachments. It removes the source
session if its last member moves away.

```sh
ctmux view dev
ctmux view logs
ctmux move-pane "$tests_id" --below "$app_log_id" --percent 40
ctmux float-pane "$tests_id" --left 10 --top 5 --width 60 --height 80
ctmux detach-pane "$tests_id"
ctmux dock-pane "$tests_id"
```

Choose one tiled anchor with `--left`, `--right`, `--above` or `--below`.
The moving pane gets `--percent` of the split (1–99, default 50).
Floating bounds use whole percentages of the canvas. The default is a
centered 70% rectangle. Repeating `float-pane` also raises the pane.
`detach-pane` removes its rectangle for everyone. It keeps running at the
last size until docked, placed elsewhere or terminated.

Each command prints a JSON receipt with `terminal_id`, `session_id`,
`view_id` and `revision`. To guard against a concurrent change, pass
`--view-id ID --revision N` and, for a move, optionally
`--destination-view-id ID --destination-revision N`. If a viewer holds
resize control, make the edit from that viewer or release control first.

```sh
receipt=$(ctmux close-pane "$tests_id")
printf '%s\n' "$receipt" | ctmux undo-close --stdin
```

Save the close receipt privately. `--stdin` keeps the ticket out of the
command arguments. `ctmux undo-close TERMINAL_ID TICKET` also works.
The single-use ticket lasts until `undo.expires_at_ms`, at most 60 seconds.
If the process exits or the daemon restarts, the ticket stops working.
Undo restores the original placement when possible. Otherwise the
terminal returns detached. Check `ctmux view` to see its position.
`kill-terminal` is immediate and has no undo.
See [pane placement and undo](../../docs/ctmux-protocol.md#pane-placement-and-undo-in-1532).

## Installation notes

Keep `ctmux` and `ctmuxd` in the same binary directory, or set `CTMUXD_BIN` to
the daemon executable. Cargo does not install a dependency's executables.

Part of [ctl and ctmux](https://github.com/tokn-ai/ctl). See the
[repository documentation](https://github.com/tokn-ai/ctl#readme) for setup,
platform support, and usage.

Licensed under MIT.
