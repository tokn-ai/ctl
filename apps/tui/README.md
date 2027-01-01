# ctmux TUI

A terminal client for the same sessions and server-owned split views used by
the desktop app. Sessions are the navigation layer; there are no nested windows
or tab groups.

## Run

The main entry point is `ctmux`; it embeds this TUI as a library.

```sh
cargo build -p ctmux-cli -p ctl-cli -p ctmuxd
cargo run -p ctmux-cli -- workspace            # browse local and saved hosts
cargo run -p ctmux-cli                         # create a session and open the TUI
cargo run -p ctmux-cli -- --resume             # pick existing work; create if empty
cargo run -p ctmux-cli -- new -s work
cargo run -p ctmux-cli -- new -As work         # attach if it exists, otherwise create
cargo run -p ctmux-cli -- new -ds background   # create detached, including in scripts
cargo run -p ctmux-cli -- attach -t work
cargo run -p ctmux-cli -- attach -rt work      # read-only
cargo run -p ctmux-cli -- ls
cargo run -p ctmux-cli -- kill-session -t work
```

`new-session`, `attach-session`, and `list-sessions` accept the short aliases
`new`, `attach`/`a`, and `ls`/`list`. Existing `attach NAME`, `kill NAME`,
and `new --name NAME` syntax is retained. `attach` without a target selects the
newest running session; it never creates one. `new -A` requires `-s NAME`.

Use `-c DIRECTORY` with `new` to set its initial directory, and
`-- PROGRAM ARGS...` to run a specific program. Global `-S PATH`/`--socket PATH`
selects the local endpoint; `--prefix Ctrl+a` changes the TUI prefix.

Install `ctmuxd` beside `ctmux`, or set `CTMUXD_BIN`. They must use matching
protocol versions; the client does not restart or upgrade an existing daemon.

```sh
cargo install --path ctmux/daemon
cargo install --path ctmux/cli
```

The standalone `ctmux-tui [SESSION]` launcher remains available. It retains its
original behavior: open the first session, or create one when none exist.
`ctmux attach --raw NAME` (and `attach --from SEQUENCE`) uses the original
single-terminal presenter with Ctrl+] detach. `ctl ctmux` also retains its
transport-based presenter and detached creation behavior, including over SSH.
`ctl shell` uses this same TUI over its selected local or SSH connection, with
the banner, pane controls, reconnect handling, and history browser. Use
**Ctrl+B d** to detach. `ctl shell --plain` opens an ordinary shell.

`ctmux --resume`, `ctl ctmux --resume`, and `ctl shell --resume` open the session
manager before attaching when running sessions exist on the chosen endpoint.
They create one shell when the list is empty. Resume cannot be combined with
another ctmux subcommand; standalone `--socket` and `--prefix` still apply.
Ordinary `ctl shell` still creates a new session, and `--session NAME` retains
attach-or-create behavior. `ctl shell --resume` cannot be combined with `--session`,
`--plain`, or `--cwd`.

Startup authentication and route preparation follow the selected transport's
connection policy before the ctmux request timer starts. Protocol exchanges,
initial checkpoint/lease preparation, and view confirmation each have their own
five-second deadline. Quiet runtime connection preparation also remains bounded
to five seconds. Timeout errors report the selected endpoint, operation, and
phase. Authentication and protocol errors retain their existing recovery policy;
mutations are not automatically replayed after an uncertain response.

Migration: standalone `ctmux new` now attaches by default. Scripts that used it
to create background sessions must add `-d`.

## Workspace

`ctmux workspace` (also `ctmux --workspace`) opens an overview without
creating a shell. With `ctl` installed beside `ctmux`, it starts
`ctl workspace` to use your saved hosts and their preferred connection methods.
You can also run `ctl ctmux workspace`. A standalone `ctmux` installation or
an explicit `ctmux -S PATH workspace` browses just the local endpoint.
`ctl -H build workspace` limits the overview to the selected host.

The local endpoint opens first. Saved hosts and the Windows WSL endpoint
wait for you to connect. A connection error stays on that host's row.
Select it and press **Enter** to retry. Selecting another host keeps the
previous host's session list live.

| In the overview | Action |
| --- | --- |
| ↑ / ↓, Page Up / Page Down, Home / End | Move through hosts and sessions |
| Tab / Shift+Tab | Jump between host headings |
| ! | Jump to the next session with an approval request, question or error, including in a folded host |
| Enter | Connect, fold or expand a host, or open the selected session |
| Space | Show [actions](#actions) for the selected host or session |
| / | Filter by host, session, displayed directory or activity. Use arrows and Enter to open a match |
| + | Name a new shell on the selected host. Leave the name blank for an automatic name |
| Esc | Cancel search or naming, or leave the overview |
| r | Refresh details on the selected host |
| ? | Open the [shortcut guide](#shortcut-guide) |
| q | Quit the overview and leave sessions running |

The overview groups panes into sessions. **◆** marks a program waiting for
you, **!** an error, **●** work in progress, **✓** a reported completion and
**○** an idle or editing prompt. **·** means activity is unknown. Reports
come from [OSC 7501](../../docs/program-status.md). The overview also shows
the foreground process name or prompt phase when available. It never asks
for editable or running command text.

Each open host uses one read-only event stream for session changes and
program reports. Browsing takes no input or resize leases and adds no
viewers. Opening a session with an alert focuses the reporting pane when
visible. Otherwise ctmux remembers the pane you left during this visit.
A compatible daemon without event subscriptions uses an explicit
snapshot instead. Directory and process lookups are limited to visible
sessions. Remote results are cached until you refresh the host or detach
from the individual session.

In focus, the terminal occupies all but one status line. Type normally.
**Ctrl+B d** detaches and returns to the workspace. The same prefix works
for the existing pane and session commands below. Use `--prefix Ctrl+a`
with `ctmux workspace` or `ctl workspace` to choose another prefix.

## Actions

Press **Space** on a workspace, session manager or pane switcher row. In a terminal,
press **Ctrl+B** then **Space**. A plain space still goes to the shell.
While editing a search, spaces are part of the query. In the session
manager and pane switcher, press **Tab** to keep your matches and enable row actions.

To rename, type `rename` in the menu and press **Enter**. Edit the existing
name or press **Ctrl+U** to clear it, type the new name and press **Enter**.
You can rename a session from the workspace without attaching to it.

- Type or paste words to filter the list. The displayed shortcuts apply
  outside the menu. Use **↑** and **↓**, click a row or scroll to select,
  then press **Enter** to run it. **Esc** goes back.
- **View session details** shows the host, full session ID and information
  available when you opened the menu. **Esc** restores the filtered list.
- **Open and split** attaches to the chosen session before splitting the
  focused pane. **Terminate session** affects every pane and requires a
  separate **y** confirmation. Read-only attachments hide editing actions.

The terminal status line shows the host and session, with pane information
and the reported working directory when space permits. Press your prefix
to see the available shortcuts. **Esc** cancels the prefix.

## Shortcut guide

Press **?** in the workspace or **Ctrl+B** then **?** in a terminal.
The guide starts on the current view, including copy mode. It shows your
configured prefix. The command `list-keys` opens the same guide.

- Use **Tab** and **Shift+Tab**, **←** and **→**, or click a tab to switch
  between Workspace, Terminal, Copy mode and Commands. Workspace appears
  when you launched from the overview.
- Press **/** to search across tabs. Try `split`, `resize` or `undo-close`.
  A single key is case sensitive, so `r` and `R` show different bindings.
  **Enter** keeps the results on screen. **Esc** clears the search and
  restores your previous scroll position.
- Scroll with **↑** and **↓**, **Page Up** and **Page Down**, or the mouse
  wheel. **Home** and **End** jump to the ends of the list outside text entry.
- Press **Esc**, **q** or **?** to close the guide. Input stays in the guide
  while it is open. Running sessions continue in the background.

## Keys

The default prefix is **Ctrl+B**. Change it with `--prefix Ctrl+a` or
`--prefix Alt+a`. Prefix settings are local to this invocation.

| After prefix | Action |
| --- | --- |
| Space | Search [actions](#actions) for the current session and pane |
| `%` | Split right |
| `"` | Split below |
| Arrow keys | Focus an adjacent pane; repeat without a prefix for 500 ms |
| Ctrl + Arrow | Move the adjacent divider by one cell; repeat for 500 ms |
| Alt + Arrow | Move the adjacent divider by five cells; repeat for 500 ms |
| `o` | Cycle to the next pane |
| `;` | Return to the last focused pane; repeat to toggle |
| `q` | Show pane numbers for one second; `1`–`9` selects a pane |
| `P` | Open the [pane switcher](#pane-switcher) for this session |
| `{` / `}` | Swap the focused pane with the previous / next pane, wrapping |
| `!` | Move the focused pane into a new flat session and follow it |
| `z` | Zoom/unzoom the focused pane; requires the view resize lease |
| `c` | Create and select a session |
| `n` / `p` | Next / previous session |
| `l` / `L` | Return to the last session, restoring its remembered pane |
| `s` / `w` | Open the [session manager](#session-manager) |
| `r` | Redraw the terminal |
| `A` | Browse retained session archives |
| `[` | Browse history and select text in copy mode |
| Page Up | Open history one page back |
| `]` | Paste the local copy buffer into the active pane |
| `I` | Take or release input, decline an incoming request, cancel your request or reclaim input you lent |
| `R` | Take or release the view's resize lease |
| `x` | Terminate the active pane; `y` confirms |
| `d` | Detach to the workspace or exit a direct launch. Sessions keep running |
| `?` | Open the [shortcut guide](#shortcut-guide) |
| `:` | Open the command prompt |
| Esc | Cancel prefix |

Use `c`, `n`, `p`, and `l` to create or switch sessions directly. Uppercase
`I` controls input and `R` controls who can resize the view.

Pane numbers start at **1**, matching the status row. While numbers are shown,
digits select a pane and any other key or paste dismisses the overlay locally.
Use the pane switcher or `select-pane -t NUMBER` for panes above 9. Numbers do
not resize PTYs or change history; ordinary geometry refreshes preserve the
displayed mapping, while changed membership, order, or zoom visibility cancels it.
Returning to a pane preserves its frozen copy selection. Returning to a session
reattaches normally and restores its remembered pane when it still exists.
Missing previous targets report an error without closing the current session.
Press the prefix twice to send it to the active pane. Other keys, including
Ctrl+C, are forwarded to the active PTY. The TUI supports conventional xterm
keys, modified arrows, function keys, Unicode input, and bracketed paste.

After a prefix plus an arrow, further focus or resize arrows repeat
when pressed within 500 ms of the previous repeatable key. Any other key ends
repetition and follows ordinary input handling, including copy mode keys.
Commands such as detach and split always require a fresh prefix. Ctrl, Alt,
and Shift remain part of the binding: Ctrl/Alt arrows resize, while Shift arrows
have no prefix binding. Outside a prefix or repeat window, modified arrows go
to the active PTY.

## Pane switcher

Press **Ctrl+B** then uppercase **P**, choose **Browse panes** in Actions,
or run `list-panes` in the command prompt. The list stays open until you
choose a pane or dismiss it. Lowercase **p** still goes to the previous
session.

Use **↑** and **↓**, **Page Up** and **Page Down**, **Home** and **End**,
the mouse wheel or a click to move the highlight. **\*** marks the focused
pane. **Enter** focuses the highlighted pane and **Ctrl+B ;** takes you back.
Switching away from a zoomed pane clears shared zoom and requires resize
ownership. Browsing leaves zoom, focus and copy selections intact.

- Press **/** to search by name, terminal ID, layout, displayed folder or
  activity. For example, `backend auth` finds a pane in a backend folder
  waiting for authentication. Use `#12` to find pane 12. Matches ignore case.
- Press **Enter** from search to switch, or **Tab** to keep the results
  and use **Space** for actions. **Esc** clears the search and restores
  your previous selection. **Esc** again closes the switcher.
- Choose **Space** then **View pane details** to see the full terminal ID,
  size and available folder and activity details. The list uses the current
  view and cached shell reports. It opens no extra connections.
- **Enter** on a detached pane opens its actions. Choose **Dock pane for
  everyone** to put it back in the shared grid. The same action is available
  with **Space** on a floating pane. Read-only clients can inspect panes
  and switch focus but cannot dock them.

The highlight follows the terminal ID through layout changes. If the pane
disappears, use the arrows to choose another before pressing **Enter**.

## Session manager

Press **Ctrl+B s** or **Ctrl+B w**, run `list-sessions` in the command prompt,
or launch with `--resume`. The manager lists running sessions on this host.
The **>** marker follows your selection. **[current]** marks the attached
session, shortened to **\*** on narrow screens. Wider screens also show
the short ID, terminal size, and time since creation.

| In the manager | Action |
| --- | --- |
| ↑ / ↓, click, mouse wheel | Select a session |
| Page Up / Page Down | Move one page |
| Home / End | Jump to the first or last session outside text entry |
| `/` | Search by name or any part of the full session ID |
| Enter | Open the selected session, including while searching |
| Tab during search | Keep the results and enable session actions |
| Space outside text entry | Show [actions](#actions) for the highlighted session |
| `n` or `+` | Create a session. Leave the name blank for an automatic name |
| `r` | Edit the selected session’s name |
| `x` then `y` | Terminate all panes in the selected session for everyone |
| Esc | Cancel a dialog, clear search, or leave the manager |
| `q` outside text entry | Return to the attached session or exit an unattached manager |

Search is local and case-insensitive. Separate words with spaces to match
all of them. For example, type `/build`, press **Tab**, then press **r** to
rename the highlighted result. Press **/** again to edit the filter. Clearing
the search restores your previous selection and scroll position.

The manager tracks sessions by ID through list refreshes. If the selected
session disappears, choose another row before opening, renaming, or
terminating it. Editing and confirmation stay tied to the original ID.
Read-only clients can search and open sessions. Terminating the attached
session returns to the manager without creating a replacement.

Rename requires ctmux 1.1.20 and preserves running processes and every
session, view, and terminal ID. Use 1–64 ASCII letters, digits, dots,
hyphens or underscores for a session name.
When creating a session, blank or whitespace-only names, including
`new-session -s ''`, let ctmuxd assign a unique name such as `session-1`.

## Command prompt

Press **Ctrl+B :** to enter a command in the existing bottom row. The pane grid
keeps its full height, and output and history synchronization continue. Prompt
input stays local, including while a pane is in copy mode or reconnecting.
Enter submits; Esc, Ctrl+C, or Ctrl+G cancels. Cancelling preserves the focused
pane and its frozen copy selection.

Left/Right, Home/End, Backspace, and Delete edit the line. Ctrl+A/E moves to the
start/end, Ctrl+B/F moves left/right, Ctrl+U/K clears before/after the cursor,
and Ctrl+W deletes the preceding word. Up/Down recalls commands from this
invocation's history; Tab completes a command name. Pasted text edits the line
without submitting it, and terminal control characters are filtered.

The first command set uses familiar tmux names and aliases:

| Command | Action |
| --- | --- |
| `split-window` / `splitw [-h\|-v]` | Split right with `-h`; default or `-v` splits below |
| `select-pane` / `selectp -L\|-R\|-U\|-D` | Focus an adjacent pane |
| `select-pane -t NUMBER` | Focus a one-based pane number in the current session |
| `last-pane` / `lastp`, or `select-pane -l` | Return to the last focused pane |
| `display-panes` / `displayp` | Show temporary pane numbers for selection |
| `resize-pane` / `resizep -L\|-R\|-U\|-D [N]` | Move the adjacent divider by `N` cells, default 1 |
| `resize-pane -Z` | Toggle shared pane zoom |
| `swap-pane` / `swapp -U\|-D [-d]` | Swap with the previous / next pane; `-d` keeps focus in the original slot |
| `list-panes` | Open the [pane switcher](#pane-switcher), including floating and detached panes |
| `move-pane -L\|-R\|-U\|-D PANE` | Place the focused pane left, right, above or below a tiled pane in this session or `SESSION:PANE` |
| `float-pane [LEFT TOP WIDTH HEIGHT]` | Float and raise the pane at whole canvas percentages |
| `detach-pane` | Hide the focused pane for all clients while its process runs |
| `dock-pane [PANE]` | Dock a floating or detached member in the grid |
| `close-pane` / `undo-close` | Close with a 60-second undo window, or restore the most recent close in this TUI |
| `break-pane` / `breakp [-d] [-n NAME]` | Move to a new flat session; `-d` stays in the original session |
| `new-session` / `new [-s NAME]` | Create and select a session |
| `switch-client` / `switchc -n\|-p\|-l\|-t NAME` | Next/previous/last session, or select an exact name or ID |
| `list-sessions` / `ls` | Open the session manager |
| `rename-session [-t NAME_OR_ID] NAME` | Rename the selected root, preserving running work; requires ctmux 1.1.20 |
| `kill-session [-t NAME_OR_ID]` | Confirm termination of every pane in the selected root |
| `kill-pane` / `killp` | Open the existing pane termination confirmation; `y` confirms |
| `copy-mode [-u]` | Open history, optionally one page back |
| `paste-buffer` / `pasteb` | Paste the local copy buffer into the focused pane |
| `refresh-client` / `refresh` | Redraw the terminal |
| `detach-client` / `detach` | Detach this client |
| `list-keys` / `lsk` | Open the shortcut guide |
| `take-input` / `acquire-input` | Request the focused pane's input or reclaim it from a borrower |
| `release-input` | Give up input |
| `allow-input` / `decline-input` | Answer another client's request |
| `cancel-input` | Withdraw your pending request |
| `take-resize` / `release-resize` | Request or release the view's resize ownership |

A normal attach takes input only if the pane is free. With ctmux 1.5.35,
an explicit `take-input` on an occupied pane starts a five-second countdown.
The current writer can type or paste to decline without losing that input,
press **Ctrl+B I** to decline without typing, or use `allow-input` to grant
immediately. Without a conflict, the requester gets input when time runs out.
Press **Ctrl+B I** while waiting to cancel. Repeating `take-input` leaves
the original countdown in place. Substitute your configured prefix for
**Ctrl+B**.

[Agents](../../ctmux/client/README.md#choosing-how-to-take-input) can also
request a timed loan. The TUI shows the requested duration or idle limit.
Once granted, typing while input is lent has no effect. Use **Ctrl+B I**
or `take-input` to reclaim it immediately, or wait for return or timeout.
The TUI only initiates lasting acquisitions. An older writer sees no
prompt but can still decline by typing during the five seconds. If the
writer stays quiet, control passes to the requester.
Resize requests still require a free layout lease.
Read-only attachments retain local navigation, copy and help.

For example, enter `resize-pane -R 5` or `new-session -s "build-logs"`.
Each submission accepts one command with literal quoted or escaped arguments.
Unsupported commands, flags, command sequences, and shell expansion syntax
report a local error. The prompt does not execute a shell fallback. Sessions
remain flat, as with the prefix controls above.

## Program status

The bottom row follows the focused pane's [OSC 7501 reports](../../docs/program-status.md).
It shows the program, an action such as `needs approval` and any percentage.
Input requests take priority over ongoing work, results and idle records.
`ctmux state TERMINAL_ID --json` lists all reports for that pane.
Desktop extension reports stay in their desktop client.

## Scrollback and copy mode

The bottom status row shows the focused pane's connection and retained history:
`connected | history 1,240 lines`, with `(syncing)`, `(limited)` or `(incomplete)` when needed.
The live count covers retained physical scrollback rows and excludes the current
screen. In copy mode, `history 201–240 / 1,264` identifies the rows currently
visible in the frozen snapshot, which also includes its captured screen. Soft
wraps count as separate physical rows. The count describes the retained window;
the remote does not keep unlimited history. The row stays outside the PTY grid
and scrollback. Copy mode keeps its selection and captured screen fixed.
With [ctmux 1.5.36](../../docs/ctmux-protocol.md#on-demand-scrollback-in-1536)
each viewer initially fetches two screens or 64 rows, whichever is larger.
Approaching the oldest loaded rows requests more. Search requests the full
retained window. A resize, clear or reconnect can break the link to a frozen
snapshot. Reopen copy mode to see the new snapshot in that case.
When authentication or configuration requires user action, automatic retries
stop. The pane shows `disconnected` and retains the error with `automatic retries
stopped`, including after temporary local action notices expire.
An inconclusive SSH control-master observation keeps retrying instead. A failed
background check shows `Connection check failed` while pane streams remain
connected; `Disconnected` describes an interrupted pane stream. A successful
refresh or reattachment clears the connection notice.
While the focused pane is disconnected, the footer shows `Enter to reconnect`
before the error so the action stays visible in narrow terminals. Plain Enter
retries attachment to the existing pane immediately, clearing this client's
old retry blocker or backoff. It leaves an already pending attempt running and
never creates a shell. For `ctl`, this explicit action also permits host
authentication and can resume a manually disconnected host. The TUI releases
the terminal for authentication when needed, then restores the existing pane.
Once connected, Enter goes to the running program. In copy mode, prompts, and
pickers, Enter retains its existing copy or submit action.

Press **Ctrl+B [** to inspect a frozen snapshot of the active pane's visible
screen and its retained scrollback. The snapshot stays inside that pane; other
panes remain visible and continue updating. Each pane keeps its own copy mode,
so prefix commands can change focus without discarding a selection.
It includes the requested daemon history and locally scrolled rows up to
the negotiated terminal limit. If you start copying while a page is in
flight, the TUI freezes the live rows and adds verified rows above them.
The selection stays on the same text. Copy mode also works in a read-only attachment. If local retention evicts rows, the older
checkpoint prefix is dropped too, keeping the displayed history contiguous.

Copy mode preserves terminal foreground and background colors and text
attributes, including painted blank cells. Selection reverses the selected
cells while keeping their original colors; copied text contains no formatting
codes. With ctmux contract `1.2.21`, paged history also retains these styles
after attachment or reconnect, including in the desktop terminal. Older daemons
and existing text-only archives remain readable using default text styling.

- Arrows or `h/j/k/l` move; Page Up/Down move a page.
- Mouse wheel or trackpad scrolling focuses the pane under the pointer and opens
  history when the application has not requested mouse reporting, moving five rows per event. Scrolling back to the bottom returns to
  live output unless a selection is active. Keyboard-opened history stays open.
  Shift+Page Up also opens history; ordinary Page Up in the live view goes to
  the running program. Esc or `q` returns to live output.
- `g` / `G` jump to the first / last line; Home/End or `0` / `$` move within a line.
- `/` searches forward, `?` backward; Enter runs a case-sensitive literal search.
  `n` repeats and `N` reverses direction, wrapping at the history boundary.
- Emacs copy keys: Ctrl+Space starts a selection, Ctrl+G clears it without
  leaving history, Alt+W or Ctrl+W copies, and Ctrl+C cancels. Ctrl+B/F/P/N moves
  the cursor (Ctrl+B remains the default prefix; a configurable prefix frees it),
  Ctrl+A/E moves within a line, Alt+V pages up, and Ctrl+V or Space pages
  down. Alt+`<`/`>` jumps to the top/bottom; Ctrl+R/S opens backward/forward search.
- Existing vi shortcuts remain: `h/j/k/l`, `g/G`, `v` to select, and `y` or Enter
  to copy. Space follows the Emacs default and pages down.
- Esc or `q` returns to the live view. Esc while entering a search cancels the prompt.

By default, copying with `y`, Enter, Alt+W, or Ctrl+W keeps the highlight and
scroll position.
Keyboard navigation extends a selection started with `v` or Ctrl+Space until
it is copied. A retained selection's endpoints stay fixed after copying or
releasing a mouse drag, even while scrolling or moving the cursor. Click in
history or press Ctrl+G to clear the selection without returning to live output.

Live-pane snapshots preserve physical screen rows; copying and searching
join soft wraps without adding newlines. Full-screen applications show their
active alternate buffer without exposing the hidden shell screen. Archived logical lines scroll
horizontally with the cursor. Click a live pane to focus it, or drag with the
left button to select text; by default, release keeps the selection without
copying it. Selection settings below can enable copying on release and choose
what happens after a copy.
A drag stays with the pane where it started, even when the pointer crosses a
divider. Dividers and the fixed status row are excluded from pane hit testing,
including when a shared canvas is larger than the window.
New output, reconnects, and resizing do not change the frozen selection.
Keyboard input and host paste are consumed locally in the focused copy pane;
prefix commands remain available to focus other panes, split, or detach.

Applications that request mouse reporting receive pane-relative button, drag,
wheel, or motion events according to their requested tracking mode. These
reports require the pane's input lease. Shift requests local selection/history
instead when the host terminal delivers the modified mouse event. Read-only
clients always browse locally. Mouse and bracketed-paste modes survive daemon
checkpoints and reconnects. Pixel-coordinate mouse reporting is not supported.

Copied text is kept in this client's buffer. **Ctrl+B ]** pastes it using the
active pane's input lease and bracketed-paste setting. Copy also requests the
host clipboard through OSC 52; terminal support and permissions determine
whether that request succeeds (including over SSH). Selections above 100 KB
stay in the internal buffer without sending a clipboard request.

### Selection settings

The TUI reads `~/.tokn/ctl/ctmux/config.json` at startup. The default settings are:

```json
{
  "selection": {
    "mouse_release": "select",
    "after_copy": "keep-selection"
  }
}
```

| Setting | Values |
| --- | --- |
| `mouse_release` | `select` keeps a completed drag selected; `copy` also copies it on release. |
| `after_copy` | `keep-selection` preserves the highlight and scroll position; `clear-selection` clears the highlight while staying scrolled; `exit-copy-mode` returns pane history to live output or closes the archive copy view. |

`after_copy` applies to both explicit copy keys and copying on mouse release.
A click without a selection never copies or exits history, regardless of these
settings. For example, set `mouse_release` to `copy` and leave `after_copy` as
`keep-selection` to copy automatically without jumping to live output.

These client-local settings are shared by the TUI in `ctmux`, `ctmux-tui`, and
`ctl shell`, including local and remote sessions, resume pickers, and TUI
archives. A remote `ctl shell` uses the configuration on the client machine.
They do not affect plain/raw presenters, detached commands, or the desktop's
native terminal viewer. Cmd+C remains controlled by the outer terminal.

Set `CTMUX_CONFIG_FILE` to use another configuration path. A missing default
file uses the defaults. Unknown keys are ignored. A missing explicit override
or an invalid selection setting reports the path and error before a new session
is created. Reopen the TUI after changing selection settings.

## Shared views and rendering

The bottom row is a session/status bar; the remaining terminal area is the
requested view canvas. One attachment owns the view-wide resize lease. Other
clients preserve the server's dimensions, clipping their viewport and following
the active pane's cursor when the shared canvas is larger than their terminal.
Input ownership is independent for each pane. Lease requests never displace
another client.

**Ctrl+B z** toggles shared pane zoom. The daemon resizes that pane to the full
canvas above the status row and preserves the split layout. Hidden panes keep
running with their attachments, input leases, and copy selections. Unzoom restores
the split geometry for the current canvas. Focus navigation unzooms first; a
client without the resize lease cannot change shared zoom. Splitting or changing
the layout clears zoom, and exiting the zoomed pane clears zoom. Its final
screen remains visible until dismissed, as with other ended panes.
Zoom survives detach and reconnect, and the status row shows `ZOOM`.

Zoom supports negotiated ctmux contracts `1.1.15` through `1.1.19`.
Older daemons remain usable with their existing split controls; attempting zoom
reports that it is unavailable.

**Ctrl+B Ctrl+Arrow** moves a divider by one cell; **Ctrl+B Alt+Arrow** moves it
by five. The daemon chooses the nearest split in that direction's axis, using
the divider after the focused child or the preceding divider for the last child.
Left/up moves the divider left/up, and right/down moves it right/down. This can
shrink the focused pane when it is the last child. Subtree minimum sizes limit
movement; a divider at its limit stays put.

Resizing requires the view resize lease and negotiated ctmux contract `1.1.16`
through `1.1.19`.
A successful movement unzooms the view and saves its new proportions. The TUI
and desktop see the same rectangles; canvas changes, detach, and reconnect
retain the proportions. Daemon restart still ends these in-memory views.
Clients selecting an earlier contract can view unequal panes and rearrange
compatible layouts without resetting proportions, but cannot resize dividers.
In both the TUI and desktop, drag a divider with the left mouse button to resize
its adjacent panes. Mouse dragging requires `1.1.17` and the view resize lease;
**Ctrl+B R** requests that lease when it is available. Dragging a divider keeps
the current pane focused and preserves its copy selection. A drag that starts
inside a pane continues to select text or report mouse input to its application.

The TUI waits for each resize confirmation and combines intervening pointer
movements, including the final mouseup position. Output and routine view refreshes
keep the drag active. Esc cancels remaining movement; disconnecting, changing the
view, losing resize ownership, or resizing the host terminal also ends the drag.
Already confirmed pane sizes remain in effect.

### Rearranging panes

**Ctrl+B {** and **Ctrl+B }** swap the focused terminal with its previous or
next neighbor in layout order, wrapping at either end. Split trees and slot
proportions stay fixed, so the desktop sees the same rearrangement. Focus follows
the terminal; `swap-pane -U -d` or `swap-pane -D -d` keeps focus in the original
slot instead. Swapping clears shared zoom.

**Ctrl+B !** moves the focused terminal into a new flat session and follows it.
`break-pane -n "build-logs"` names that session; `break-pane -d` leaves this client
in the original session. The running process, terminal identity, history, and
input attachment survive the move. Following the pane also retains its copy
selection. The client requests resize ownership in the session it keeps
displaying; another client's ownership
is never displaced. A session with one pane cannot be broken out.

These TUI commands require ctmux `1.1.19` and the source view's resize lease.
The daemon checks attachment ownership, view identity, revision, and pane
membership together. Older daemons remain usable and report pane moves unavailable;
no unsupported frame is sent. Existing CLI and desktop arrangement operations
retain their previous behavior.

Output, input, local controls, and resizing continue while a move awaits
confirmation.
Connected source observers remove a moved pane without treating it as an exit;
actual exited panes still retain their final output until dismissed.

Press **Ctrl+B P** for one-based member numbers and terminal IDs.
With ctmux 1.5.32, `move-pane -D logs:1` moves the focused
terminal below the first tiled member of `logs` and follows it. Omit `logs:`
to move inside the current view. A different client's resize lease on
either view blocks the move.

`float-pane` raises the focused terminal over the grid. The default is
centered at 70% of the canvas. For example, `float-pane 10 5 60 80` places
its top left corner 10% from the left and 5% from the top. `detach-pane`
hides it for all clients. **Ctrl+B d** disconnects only this TUI.
`dock-pane 2` places member 2 beside the grid. With no argument, it docks
the focused floating pane or the first detached member. This also works
when the last visible pane has been detached.

`close-pane` removes a pane for everyone and keeps the process alive for
up to 60 seconds. `undo-close` (alias `undo`) restores it, including when
the session disappeared. A conflicting layout change can leave it detached.
Tickets live in this TUI until used, expired or the client exits.
`kill-pane` terminates the process without an undo window.

Each pane has its own bounded VT emulator. The renderer uses authoritative pane
rectangles and the server's reserved separator cells, without taking rows or
columns away from PTYs for borders. It handles colors, attributes, wide cells,
alternate screens, cursor visibility and cursor-key mode. Daemon checkpoints
reset the emulator before replay, and split UTF-8 bytes survive chunk boundaries.

An attachment controller handles heartbeats, backpressure and ordered rendering
acknowledgements. A disconnected pane reconnects using its attachment token and
a fresh checkpoint; if the token expired, it opens a new attachment with the
user's current input and layout lease preferences. Releasing a lease remains in
effect across reconnects. The last screen stays visible until the replacement
attachment supplies its checkpoint, and copy-mode selections remain frozen.

Reconnects and periodic topology/session refreshes run beside rendering and
input handling, so stalled background requests do not block local controls.
Switching sessions or detaching cancels pending recovery work. Topology and session lists
refresh every two seconds and after local changes. While the TUI owns the host
terminal, `ctl` connection preparation displays errors through the TUI rather
than printing progress or asking for authentication in the terminal. Sleep and
screen locking revoke reusable Keychain approval. With ctld 1.1.16 on macOS,
active `ctl` TUI shells register their exact host routes until the TUI closes.
After full wake and unlock, ctld requests one grouped native authorization for
exact saved-credential bindings of those live shells' configured routes, using
remembered successful selectors or passive exact-binding discovery. Fresh native
consent grants access; metadata alone does not. DarkWake and
closed or inactive hosts do not start authentication. The native authorization
runs independently of short pane and refresh request timeouts; successful
authorization resumes authentication-blocked shells for that host automatically.

A successful explicit `ctl` connection in another terminal also notifies matching
open shells, including when the new connection reuses a ready master. The
watching TUI then retries quietly without needing session reselection. Configuration
failures and manual disconnects remain blocked; the notification grants no
credential access or authentication UI.

Quiet reconnects never open authentication prompts. A canceled or failed wake
authorization stops without repeated prompts until another sleep/wake cycle or
an explicit Connect action. Configuration failures and manually disconnected
hosts remain blocked until explicit user action. In a disconnected `ctl` pane,
**Enter to reconnect** permits authentication for the existing host and session.
The TUI temporarily stops its input reader and restores the host terminal so
password and confirmation prompts, Touch ID, and gateway/VPN preparation can
run under the normal interactive connection policy. It then restores the same
TUI and reconnects the existing pane without creating a shell. Rejected or
canceled authentication leaves the pane disconnected until another explicit
retry. Automatic recovery never requests authentication. Alternatively, run
`ctl host connect HOST` in another terminal or detach and reconnect. Older
brokers retain these explicit recovery paths. The grouped wake policy applies to `ctl` TUI shells;
desktop embedded terminals keep their own Connect host flow. Detaching
releases leases without terminating the session. Normal exit, errors, and Unix
termination/hangup signals restore the host terminal mode and alternate screen.

## Modified keys

On Unix, `ctmux-tui` and `ctl shell` request unambiguous key events from host
terminals supporting the Kitty keyboard protocol, including shifted characters
reported by the active keyboard layout. Other terminals keep their
usual input. The request is local to the host alternate screen and is restored
on detach, errors, and handled termination signals.

With negotiated ctmux `1.1.18`, applications can request modified-key reporting
per pane using `CSI > 4 ; 1 m` or `CSI > 4 ; 2 m`. Mode 1 follows tmux's selective
policy and keeps familiar Ctrl-letter and Alt encodings. Mode 2 distinguishes
modified ordinary keys, including Ctrl+I versus Tab, Ctrl+Shift+A versus Ctrl+A,
and Ctrl+Enter versus Enter, using `CSI 27 ; modifier ; codepoint ~`.
Cursor and function keys retain their existing xterm sequences. Applications
query the level with `CSI ? 4 m` and reset it with `CSI > 4 ; 0 m`.
Checkpoint restoration preserves the requested mode across attach, resizing,
and reconnect. Shells that do not request it retain legacy input; older daemon
contracts also keep legacy encoding and do not answer the new mode query.

Host terminals must supply distinct events for these shortcuts to be distinct.
The TUI consumes prefix, command-prompt, and copy-mode keys locally, ignores
key releases, and does not implement full Kitty application reporting. GUI
modified-key reporting and xterm-only host negotiation remain future work.
Rendering shares the daemon's `avt` terminal emulation capabilities; it is not
full tmux feature parity.

## Validate

```sh
cargo test -p ctmux-tui
cargo test -p ctmux-tui --test terminal_process
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

Fast tests check the key state machine, pane models, and renderer. Daemon-backed
handler tests check shared sizing, read-only viewing, reconnect, and input leases.

`terminal_process` launches the real `ctmux-tui` binary inside a host PTY on
Linux and macOS. It sends terminal bytes through the input decoder and checks the rendered
screen, covering modifier handling, repeated pane navigation, paste, copy mode,
mouse scrolling, the bottom status row, shared pane resizing, divider dragging,
detach, and host terminal loss. Drag cases check nested splits, held gestures
across view refreshes, frozen copy selections, mouseup targets, cancellation,
ownership, and actual PTY dimensions.
Command cases check the fixed footer, local editing and paste, frozen copy
selections, pane/session operations, ownership, errors, and reconnect controls.
Keyboard cases check application byte sequences, per-pane modes, checkpoint
restoration, reconnects, and local controls with enhanced host input.
Navigation cases check labelled pane selection, last-pane toggling with frozen
copy selections, last-session focus restoration, vanished targets, and session
picker identity during refresh.
Reconnect cases cut live streams repeatedly, stall metadata requests, expire
resume tokens, and check controls, actual shell input, and released leases.
These tests need permission to bind local Unix sockets and open PTYs.

The reusable test framework lives in `tests/support`: `TestDaemon` owns an
isolated daemon and controlled shell fixtures; `Tui` drives the host PTY; `Screen`
is a snapshot parsed from captured ANSI output. `Tui::spawn` accepts a command for
testing other launchers. `TestProxy` cuts or holds selected connections at wire
barriers while forwarding the others. The `ctl-cli` tests reuse these fixtures
to exercise SSH authentication retries inside the real TUI. New cases belong in
`tests/cases` and are registered in
`terminal_process.rs`.

Wait for observable screen conditions with `wait_screen` rather than fixed
startup delays. Failures report child status, the visible screen, and a bounded
raw transcript. Each fixture has private sockets and storage; teardown closes
the TUI and cooperatively stops its daemon and shell processes, including during
test unwinding. Exact repeat deadlines stay in the fast key-state tests; process
tests check repetition with batched keys and expiry with scheduling slack.

## Exited sessions and archives

An exited pane keeps its final output and exit code visible until you press a
key. That key dismisses only the ended pane; when the whole session has ended,
it exits the TUI attachment. A confirmed missing session behaves the same way.
Connection failures remain reconnectable and are not treated as confirmed exits.

Dismissing an ended or confirmed missing session saves a client-local archive
for seven days. Archives retain the session identity, per-pane end message,
and text available in this client's buffers. Output the client never received
cannot be recovered. Transport failures alone do not archive a session.

Use `ctmux archives` to list local TUI archives and `ctmux archive SESSION_ID` to
browse one read-only. **Ctrl+B A** opens the archive list; select a session and
pane, then press Enter to inspect/search/copy its output. No daemon connection
is needed for archives. The desktop **Archived** browser uses its own local store.
Copying in a TUI archive keeps the current view, selection, and scroll position
by default; it follows the same [selection settings](#selection-settings).

Set `CTMUX_ARCHIVE_DIRECTORY` to override the client storage directory.

Archives live in `~/.tokn/ctl/ctmux/tui/archives/`
(or `~/.tokn/ctl/ctmux/desktop/archives/` for desktop text archives). They expire
after seven days and are removed when listing the store. No daemon flags or protocol changes are
needed. `ctl ctmux archives` also lists this client's TUI archive metadata.
