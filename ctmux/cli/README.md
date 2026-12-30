# ctmux-cli

Installs the `ctmux` command for persistent terminal sessions and shared views.
It includes the interactive terminal UI.

Once the packages are published, install the client and its companion daemon:

```sh
cargo install --locked ctmux-cli ctmuxd
ctmux new -s work
ctmux --resume
ctmux ls
ctmux ls --unused
ctmux clients work --json
ctmux state work --json
ctmux attach -t work
```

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

With ctmux protocol 1.5.31, `ctmux events [SESSION] --json` streams one JSON object
per line, starting with a snapshot. Omit the session for the entire host or
use `--terminal ID` to follow a pane through moves. The default topic is
`status`. Use `--topic lifecycle` for membership alone or add layout and
attachment counts with `--topic status,layout,presence`. The subscription
takes no leases and does not count as a viewer. See
[watch live activity](../../docs/program-status.md#watch-live-activity).

Attaching claims free input only. With ctmux 1.5.32, press **Ctrl+B I**
or use `:take-input` to request input from the current writer. The writer
can type to decline during the five-second countdown. Older writers get
the same window without a prompt. Press **Ctrl+B I** to decline an incoming
request, cancel your pending request or reclaim input lent to an agent.
The CLI initiates acquisitions only. The
[agent API](../client/README.md#choosing-how-to-take-input) also offers
fixed-duration and idle-timeout loans. In interactive `--raw` mode,
**Ctrl+G** declines a pending request or reclaims lent input.
Raw mode treats forwarded stdin bytes as typing, so an automatic terminal
reply can also decline a pending request.

`ctmux --resume` opens the existing-session picker, or creates one shell when
no sessions exist. `--socket PATH` and `--prefix Ctrl+a` still apply; resume
cannot be combined with another subcommand. Over SSH, use
`ctl -H HOST ctmux --resume`.

Inside the TUI, Ctrl+B then s opens the session manager. Enter attaches, `n`
creates, `r` renames, and `x` confirms whole-session termination. Leave a new
name blank and press Enter for an automatic name such as `session-1`. Ctrl+B
then d detaches while work keeps running. Rename requires ctmuxd 1.1.20.

Mouse selection keeps its position by default; press `y`, Enter, Alt+W, or
Ctrl+W to copy. Configure copying on release and what follows a copy in
`~/.tokn/ctl/ctmux/config.json`; see [selection settings](../../apps/tui/README.md#selection-settings).

Keep `ctmux` and `ctmuxd` in the same binary directory, or set `CTMUXD_BIN` to
the daemon executable. Cargo does not install a dependency's executables.

Part of [ctl and ctmux](https://github.com/tokn-ai/ctl). See the
[repository documentation](https://github.com/tokn-ai/ctl#readme) for setup,
platform support, and usage.

Licensed under MIT.
