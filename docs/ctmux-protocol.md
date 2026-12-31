# ctmux published protocol 1.5.36

The protocol is independent of local IPC and future remote transport. Internal build
11 introduced length-prefixed JSON frames. Each frame begins with a four-byte
unsigned big-endian payload length.

The maximum encoded frame size is 8 MiB.

### Raw output and history frames in 1.4.24

After negotiation selects 1.4.24 or later, attachment output and history pages use
binary frames. The four-byte length includes the entire payload below, including
the tag and excluding the length itself. Starting with 1.5.30, a history page
can also use a [compact or compressed body](#compact-history-pages-in-1530).

| Tag | Payload after the tag |
| --- | --- |
| `0x01` | Eight-byte unsigned big-endian `sequence_start`, then the raw PTY bytes. The receiver derives `sequence_end` by adding the number of PTY bytes. |
| `0x02` | Eight-byte unsigned big-endian `offset`, a continuation byte (0 for final, 1 for more), a one-byte snapshot ID length, the UTF-8 snapshot ID (1–255 bytes), then the raw history bytes. When the continuation byte is 1, `next_offset` is `offset` plus the number of history bytes. |

The daemon caps live output at 64 KiB of PTY bytes per frame. The selected
contract raises the history page limit to 64 KiB of snapshot bytes. Empty final
history pages are valid. Offsets, renderer acknowledgements, and presentation
credit still count the same bytes. All other messages, including handshakes,
checkpoints, and client requests, continue to use JSON. A 1.4.24 reader also
accepts the JSON form of output and history pages. Earlier selected contracts
use JSON for both messages and retain the 16 KiB history page limit.

### Read-only archives in 1.4.25

After negotiating 1.4.25 or later, open a one-shot connection and send `archive_session`
with a `session` root ID or name. The daemon captures current history and the
visible primary grid for each pane. It sends a JSON `archive_ready` response
with `compressed_bytes`, then binary frames with tag `0x03` followed by raw zstd
bytes. Each chunk contains 1 to 256 KiB of data. The declared total ends the
transfer. The request opens no attachment and leaves the session running.
An endpoint without durable storage replies with `archive_unavailable`.

The zstd stream contains a versioned JSONL header with the session layout and
pane metadata, then one `line` record per final styled logical line in pane
order. Line replacements and clears are already applied. Older negotiated
contracts keep their existing message shapes and features.

### Background screen updates in 1.4.27

Every attachment transport starts in `stream` mode, including a resumed one.
With 1.4.27 or newer a viewer can send `{"type":"set_delivery_mode","mode":"state"}`
to allow coalescing independent screen overwrites. Sending the same request
with `"mode":"stream"` flushes pending bytes and restores normal streaming.
This hint has no success reply and changes no input or layout leases. A
previously written delta can still arrive after the switch back. Clients
negotiating older contracts omit the hint. A daemon that understands the
hint but selected an older contract rejects it with `invalid_request`.

In `state` mode the server can still send any ordinary `output` frame.
It may replace a range of screen writes with one binary `screen_delta`.
After the four-byte frame length the payload is tag `0x04`, unsigned
big-endian `sequence_start` and `sequence_end` (eight bytes each), then the
replacement VT bytes. The JSON form is invalid.

- The range covers at most 64 KiB of contiguous raw output. The replacement
  is nonempty and shorter than the range. The daemon only sends it when the
  saving exceeds the eight extra header bytes and the viewer has acknowledged
  the exact start. The original journal stays available to other viewers.
- The 1.4.27 wire format restricts replacement paints to
  carriage return or an absolute `CSI row;column H`, optionally `CSI 2 K`
  to erase the line at column one, and printable ASCII ending before the
  right margin. A group uses one addressing form. Repeated paints of a row
  use the same position and erase behavior. Only digit runs may change,
  and the width must stay fixed unless the line is erased. Final paints
  retain their execution order so the cursor ends in the same place.
- A client requires the negotiated contract, prior opt-in, a contiguous
  start and a replacement that fits the grid. It applies the full replacement
  before acknowledging `sequence_end`. A delta has no resumable interior.
  Invalid frames close the stream without advancing the applied cursor.
  Reconnect uses the last compatible applied boundary or a fresh checkpoint.

### Styled screen updates in 1.4.28

The header, raw offsets and acknowledgements stay the same. Receivers accept
the earlier format and a second form starting with an absolute `CSI row;col H`.
This form permits additional absolute positions, single-column text and
semicolon-separated SGR. The text subset is printable ASCII, Braille patterns,
`·`, `•`, `›` and `✓`. No print may reach the last column. SGR supports
reset, bold, faint, italic, underline, blink, inverse, strikethrough, their
resets and default, basic, bright, indexed and RGB foreground/background
colors. Switching between bold and faint requires a reset. Use at most 32
parameters per SGR. A final position or style change can stand alone.

The daemon compares AVT's visible cells and styles with the viewer's last
screen at an acknowledged offset. It groups eligible redraws for at most
200 ms, restores the final cursor and active style, and preserves whether the
last operation printed a glyph for `REP`. A viewer negotiating 1.4.27 with
this daemon can request state delivery and receives ordinary output.

The sender requires a known parser boundary, compatible modes and the same
grid at both ends. It streams line feeds, bells, OSC, mode changes, question
marks, partial sequences, unsupported glyphs and uncertain baselines. No
delta crosses a changed wrap boundary. A geometry change or journal gap uses
normal checkpoint recovery. Switching delivery mode never requests history.

### Program status in 1.5.29

After negotiating `1.5.29` or later, `shell_state_response.shell_state`,
`attached.shell_state` (also on resume) and `shell_state_changed.state`
include `program_status`. A supporting daemon sends an empty `records` array
when the terminal has no reports. All earlier contracts omit the entire field.
Clients negotiating an earlier contract can keep processing OSC 7501 locally.

```json
{
  "program_status": {
    "records": [
      {"state":"working","app":"build","progress":65},
      {"state":"blocked","id":"publish","kind":"permission","message":"Publish?"}
    ],
    "completion_count": 3
  }
}
```

- `records` holds up to 64 unique IDs, least recently updated first. Omitted
  `id` means the root. Every record requires `state` (`idle`, `working`,
  `blocked`, `done` or `error`). A clear removes records from the next
  snapshot. It has no wire state of its own.
- Optional `app`, `id`, `title`, `message`, `kind` and `progress` follow the
  [program reporting rules](program-status.md#reporting-rules). The wire
  stores `title` and OSC `msg` as decoded UTF-8. Resolve missing `app` from
  the nearest ancestor at display time. `kind` applies only to `blocked`.
  `progress` is a whole percentage for `working` or `blocked`.
- `completion_count` is a wrapping unsigned 32-bit change token. It advances
  when a record transitions to `done` or `error`, including when a later
  report replaces that result in the same PTY read. Compare it for inequality
  only within one live attachment. The initial value is a baseline on every
  attach or resume. A changed token may represent several completions.
- The daemon observes the live PTY independently of viewers and publishes
  complete snapshots at the existing shell revision and `observed_sequence`
  boundaries. Raw output, credit, journal replay, leases and visibility of
  command text are unchanged. Any viewer can read the program's untrusted
  display text. Local extension reports never enter this contract.

### Event subscriptions in 1.5.31

After negotiating 1.5.31 or later, send one `subscribe_events` request
on a dedicated connection. For example, a watcher for all terminals in the
session named `work` can ask for program activity and layout revisions.

```json
{"type":"subscribe_events","scope":{"kind":"session","session":"work"},"topics":["status","layout"]}
```

The daemon resolves a session name or ID once. A session feed includes its
current and future members, even when zoom hides them. A rename retains
the subscription. Scope `{"kind":"terminal","terminal_id":"<id>"}` follows
one terminal through promotion, pane moves and merges. Scope
`{"kind":"host"}` includes all sessions on the connected daemon and can
start empty. A missing target returns `session_not_found`. Older contracts reject
the operation and retain their existing attachment and inspection behavior.

Select one or more distinct topics. Every subscription includes terminal
membership. `lifecycle` alone selects only membership. `status` adds OSC
7501 records, `layout` adds view revisions, and `presence` adds per-terminal
attachment counts. The daemon filters before queueing. Observers create
no attachments, acquire no leases and do not affect session usage. They
receive no PTY output, history, shell metadata or desktop extension reports.
Program titles and messages remain untrusted display text.

Every JSON response carries `type: "event"`, an `event` discriminator and
a connection-local `seq` starting at one and increasing by one per frame.
The CLI's newline-delimited JSON omits the outer `type`. For example, the
fourth frame following a single-terminal baseline could be

```json
{"type":"event","seq":4,"event":"program_status_changed","terminal_id":"<id>","record":{"id":"publish","state":"blocked","kind":"permission"},"completion_count":0}
```

| Event | Meaning |
| --- | --- |
| `snapshot_begin`, `snapshot_end` | Replace the selected scope atomically with the enclosed entries. Each terminal occupies its own frame. Changes during delivery follow the end marker. |
| `terminal_snapshot` | Insert a terminal on startup or on entry into the scope. Carries `terminal_id`, `session_id`, `session_name`, and the selected `program_status` and `presence` fields. An empty status has zero records. |
| `program_status_changed` | Replace one `record` for `terminal_id`, make it newest and adopt `completion_count`. Resolve inherited `app` from the current records. |
| `program_status_removed` | Delete every ID in `ids` for `terminal_id`. A null ID denotes the root. Reasons are `clear`, `expired`, `evicted` and `reset`. |
| `terminal_moved` | Update `session_id` and `session_name` for a `terminal_id` that remains in scope. Retain the terminal's other state. |
| `terminal_removed` | Drop a `terminal_id` on exit (`reason: "exited"`, nullable `exit_code`) or on leaving the watched session (`reason: "moved"`). From 1.5.32, an undoable close uses `reason: "closed"`. |
| `session_renamed` | Update `session_name` for the given `session_id`. |
| `view_changed` | Current `session_id`, `view_id` and `revision`, once per selected view during a snapshot and again on layout changes. Fetch `get_view` on a separate connection when needed. Compare revisions within one view. |
| `presence_changed` | Replace the terminal's `presence` with counts of `connected` and `reconnecting` attachments. |
| `gap` | Discard the previous baseline. A new snapshot follows. Intermediate changes may have been lost. |
| `scope_ended` | The selected terminal exited, closed or its session no longer exists. The daemon closes the stream. |

The daemon captures accepted changes before shell snapshots coalesce.
An identical report for the newest record produces no event. Slow readers
have a bounded queue of 256 matching events. The daemon takes a new
snapshot on overflow. Sequence numbers and terminal output offsets cannot
resume a subscription. A transport failure can lose changes. Reconnect with
a fresh request and treat its snapshot as a new baseline. Close the socket
to cancel. Any additional request on this stream is invalid.

### Internal build 7 attachment reconnect

Internal build 7 adds an opaque `attachment_token` to `attached` and a corresponding
`resume_attachment` request. The token rebinds a replacement transport to the
same logical attachment during a bounded reconnect grace, preserving its input
and layout leases. These earlier integer-only builds were unpublished development formats.

Internal build 8 adds renderer-applied presentation flow control. Internal build 9 pairs
every terminal checkpoint with a bounded normalized-history snapshot captured
at the same raw sequence.

Published contract `1.1.14` sends a small recent history tail with the live screen, followed by
client-requested byte pages from one pinned physical-history snapshot. Every
geometry transition and saved-history clear replaces the authoritative screen
and history manifest. History synchronization does not delay screen acknowledgement.

## Sessions, views, and terminals

Internal build 10 separates three identities:

- A **session** is the named root returned by `list_sessions`.
- Each session binds to one distinct, server-owned **view**.
- Each **terminal** owns its PTY, process, history, attachments, and input
  lease. The view owns the layout (resize) lease. It belongs to exactly one view.

Creation allocates a session, view, and initial terminal with distinct IDs.
`SessionInfo` includes `session_id`, `view_id`, and `terminal_id`. Its size and
output sequence describe the selected terminal, not an aggregate across a view.
Listing selects the first terminal in view order. Attachment and shell
inspection select the requested terminal. The root name and creation time remain stable
when terminals move or the first terminal exits.
Contract 1.1.20 adds explicit root renaming; it preserves those identities and
the creation time while changing the authoritative name.

`attach_session`, `resume_attachment`, `get_shell_state` and `capture_pane` accept a root name,
root ID, or terminal ID. A root selector opens the first terminal in layout order.
Clients must pin subsequent reconnects to the returned `terminal_id`, because
layout order and ownership may change. Output and input ownership remain scoped to that
terminal; layout ownership spans its entire view. The historical `session_ended` stream event indicates the attached
terminal's exit; other terminals in the root may still be running.

Internal build 11 makes `resize` and the layout lease view-wide. An attachment to any
member terminal may acquire the one layout lease; input leases remain independent.
The resize owner supplies the full canvas size. The daemon allocates integer cell
rectangles and resizes placed PTYs. Detached members keep their last size. Horizontal
splits divide columns, vertical splits divide rows; dividers consume one cell.
Remainder cells go to earlier children. The minimum is two columns and one row
per terminal. Resize requests smaller than the layout minimum use the minimum
canvas, which smaller clients can scroll. Splits that cannot fit are rejected.

`panes` entries contain `terminal_id`, `left`, `top`, `columns`, and `rows`.
Their coordinates are relative to `canvas_size`. Clients retain their own
active pane. Observers display the
shared grid through a viewport and must not resize individual PTYs to fit.
Desktop and TUI clients can render the same coordinates without pixel-dependent
layout calculations. Geometry stream events continue to describe each PTY's own
allocated size, while `get_view` supplies the complete canvas geometry.

Each of the following view and terminal requests uses a fresh connection.

| Request | Effect |
| --- | --- |
| `get_view { session }` | Return the root's complete `view_snapshot` |
| `send_pane { terminal_id, data, if_idle? }` | Write to a live terminal by exact ID with [1.5.34](#pane-input-in-1534) |
| `capture_pane { session, lines?, join_wrapped? }` | Read one terminal's rendered text with [1.5.33](#pane-capture-in-1533) |
| `rename_session { session, name }` | Rename the root in place; requires negotiated 1.1.20 |
| `split_terminal { terminal_id, axis, command, working_directory, terminal_size }` | Create a terminal beside the target in the same view |
| `update_view { session, expected_revision, layout }` | Replace arrangement with exactly the same terminal membership; reject stale revisions |
| `promote_terminal { terminal_id, name }` | Move one of a root's multiple terminals to a new session/view |
| `merge_sessions { source, destination }` | Join destination and source layouts in a horizontal split; remove source root/view |
| `edit_pane { terminal_id, action, source?, destination? }` | Move, float, detach, dock, close or recover a terminal with [1.5.32](#pane-placement-and-undo-in-1532) |
| `kill_terminal { terminal_id }` | Terminate only that terminal, including one pending undo |
| `kill_session { session }` | Terminate every terminal owned by the root; prevent new splits or moves into it |

`edit_pane` returns `pane_edited { receipt }`. Other successful layout edits
return `view_snapshot { view }`. Terminal termination returns `success`. Rename returns `session_renamed { session }` with the updated
`SessionInfo`. Names retain the existing 1–64 byte ASCII letters, digits,
`-`, `_`, and `.` rule and must be unique. Closing and task-managed roots
reject renaming. Clients pin the root ID before editing; a failed mutation is
never automatically replayed. Attached observers receive the new name through
existing `view_snapshot` events with an advanced view revision, allowing clients
to reject snapshots from before the rename. Renaming to the current name is a
no-op; it does not advance the revision.
A snapshot includes `session_id`, `session_name`, `view_id`,
`revision`, `layout`, `canvas_size`, cell-coordinate `panes`, and terminal metadata. Revisions increase on changes to
layout, canvas size, membership (including exit), or root name. Layout nodes use `kind`:

```json
{
  "kind": "split",
  "axis": "horizontal",
  "children": [
    { "kind": "terminal", "terminal_id": "terminal-a" },
    { "kind": "terminal", "terminal_id": "terminal-b" }
  ]
}
```

`horizontal` places children side by side and `vertical` stacks them.
Splits without weights divide space equally. Contract `1.1.16` adds optional
positive `weights`, one per child, for proportional allocation (see below).
Sessions provide tab-like navigation. A grid contains terminals and splits.
Contract 1.5.32 also permits a `layers` root. Legacy `tabs` input decodes recursively into horizontal
splits, preserving terminal IDs and child order. The server
validates unique and complete membership, at most 64 terminals, and at most 16
levels of nesting. Pane focus is client-local; layout and membership are
server-owned. Membership transfers are atomic under the registry lock and keep
terminal IDs, processes, history, and existing attachments intact.

Exiting terminals are removed from their view; redundant one-child groups
collapse. The last exit removes the session and view, retaining the existing
daemon idle-exit behavior once all pending closes expire. The persistent
[workspace](daemon-hotreload.md#recover-sessions-on-startup) restores layouts
on a cold start with fresh shells. Task-managed roots retain one terminal
and reject splits, transfers and pane edits.

Internal build 12 removed tabbed views; build 13 adopted the ctmux checkpoint/history
format names. Published `1.0.13` is the first contract. Handshakes negotiate the
highest explicit shared contract, with advertisements retained separately from
the selection. See [versioning policy](protocol-versioning.md). Unpublished older
daemons need replacement; this does not migrate their running sessions.

### Pane input in 1.5.34

After negotiating `1.5.34` (build 34) or later, a client can send one `send_pane`
on a fresh connection. The daemon returns `pane_sent` or an error and closes
that connection. The client checks the selected contract before sending any
input. It never falls back to attaching, taking a lease or retrying a write.

```json
{"type":"send_pane","terminal_id":"term-1","data":"cargo test\r","if_idle":true}
```

```json
{"type":"pane_sent","receipt":{"terminal_id":"term-1","bytes_written":11}}
```

- `terminal_id` must match a live terminal on this daemon. Session names and
  root IDs never resolve to a pane here. Floating and detached terminals
  remain writable. An absent, closed or terminating target returns
  `session_not_found`.
- `data` is a JSON string containing 1–65,536 UTF-8 bytes after decoding.
  Control bytes, including carriage return, must be explicit. Unsupported
  versions and out-of-range input return `invalid_request` before lookup.
- `if_idle` defaults to false. A one-shot write uses the same per-terminal
  writer as attached input. It neither claims nor releases a lease. When
  `if_idle` is true, the daemon checks input ownership under the lock held
  through the write. Any owner, including one in reconnect grace, causes
  `input_lease_held`. Read-only viewers alone do not block it. This check
  says nothing about the program's state or a pending prompt.
- The receipt confirms the entire PTY write and flush. A write error or lost
  reply may mean partial or complete delivery. Clients check both the ID and
  the UTF-8 byte count and must avoid automatic replay. A receipt contains
  no input text. The PTY itself may echo input into output and history.

A one-shot send neither vetoes a [pending handoff](#input-handoff-in-1535)
nor extends an idle loan. The `if_idle` guard checks the current owner after
applying any due timeout, including a return to the lender.

The attached `input` message still requires the attachment's input lease.
A send creates no attachment, checkpoint, history transfer or program-status
report. Any resulting PTY output follows the usual output path.

### Pane capture in 1.5.33

After negotiating `1.5.33` (build 33), send `capture_pane` on a fresh
connection. The daemon sends one `pane_captured` reply or an error and closes
the connection. The request opens no viewer, takes no input or layout lease
and makes no changes to the PTY. Earlier contracts remain available. A
client negotiating an earlier contract should report capture as unavailable.

```json
{"type":"capture_pane","session":"term-1","lines":2,"join_wrapped":true}
```

```json
{"type":"pane_captured","capture":{"session_id":"s-1","view_id":"v-1","terminal_id":"term-1","next_sequence":62000,"terminal_size":{"columns":80,"rows":24,"pixel_width":0,"pixel_height":0},"buffer":"primary","row_count":2,"truncated":true,"text":"tests passed\n$"}}
```

- A session name or ID selects the first terminal in layout order. Use a
  terminal ID to follow a split, floating or detached pane across moves.
  Terminals pending undo are unavailable until restored.
- Without `lines` the source is the active screen. With `lines` the primary
  buffer also includes in-memory scrollback. The `alternate` buffer always
  exposes just its own screen. The optional count is an unsigned 16-bit
  integer. Values outside 1–10,000 receive `invalid_request`. Capture reads
  neither the durable archive nor a client's scroll position.
- The daemon reads the current grid after redraws and erasures. It skips
  blank rows below the last text, then selects the most recent physical
  rows. `row_count` counts selected rows. `join_wrapped` defaults to false.
  When true, it joins adjacent selected rows across soft wraps, preserving
  spaces at the wrap. Other rows lose trailing ASCII spaces. Indentation
  and interior blank lines remain.
- `text` is UTF-8 without terminal styling or control sequences. LF separates
  rows, with no final separator. An empty capture has zero rows and empty
  text. The plain CLI adds one newline to nonempty text. `--json` prints
  the inner `capture` object.
- Text is bounded to 1 MiB including separators. The daemon examines at
  most 2,097,152 cells. It keeps whole recent rows and sets `truncated` if
  the row, text or scan limit omits older rows from the selected source.
  A screen-only capture ignores scrollback when computing this flag.
  The flag says nothing about history already evicted or cleared.
- `terminal_size`, `buffer`, text and `next_sequence` reflect one PTY output
  boundary. The sequence is the next raw byte offset. A resize can change
  the grid without advancing it. Capture after an event reads the current
  screen, which may have changed since that event.

Captured text can include echoed input and application data. Treat it as
sensitive, untrusted output. For status alone use `get_shell_state` or
[subscribe to events](#event-subscriptions-in-1531).

### Pane placement and undo in 1.5.32

After negotiating `1.5.32` (build 32), send a one-shot `edit_pane` on the
daemon that owns both terminal IDs. For example, this request places the
test runner below the log in another view.

```json
{"type":"edit_pane","terminal_id":"tests","action":{"kind":"move","anchor_id":"log","side":"below","percent":50},"source":{"view_id":"dev-view","expected_revision":3},"destination":{"view_id":"logs-view","expected_revision":5}}
```

```json
{"type":"pane_edited","receipt":{"terminal_id":"tests","session_id":"logs","view_id":"logs-view","revision":6}}
```

The receipt identifies the resulting owner, or the previous owner for
`close`. Use `get_view` for the layout. A cross-session move commits both
layouts under one registry lock. It advances each surviving view once,
removes an empty source, releases any source layout lease on the moving
terminal and preserves its input lease, attachments, process, status and
history. It cannot steal the destination resize lease. Focus stays local.

The optional `source` and `destination` guards pin a view ID and revision.
Pass the active owner's `attachment_token` inside the corresponding guard
when the view has a layout lease. Keep credentials private. An unguarded
move resolves both stable IDs at commit time and requires unleased views.
A stale guard, invalid anchor, task-managed terminal, terminating root,
invalid bounds or impossible geometry rejects the placement before
publication. An unchanged placement keeps its revision. Placement changes
clear shared zoom on the affected views.

| `action.kind` | Other action fields and effect |
| --- | --- |
| `move` | Split the tiled `anchor_id` on `side` (`left`, `right`, `above` or `below`). `percent` from 1 to 99 gives the moving pane's share, subject to integer sizing and minimums. |
| `float` | Supply `bounds` as below. Position the terminal above the grid and raise it to the top of the stack. |
| `detach` | Remove the rectangle for everyone. Keep the terminal in the session with its last PTY size. |
| `dock` | Place a floating or detached member to the right of the whole grid. Start a grid if needed. |
| `close` | Revoke attachments, remove public membership and return `receipt.undo`. |
| `undo` | Supply the same `terminal_id` and the close `ticket`. The daemon consumes the ticket on success. |

A view with floating or detached members uses one outer `layers` node.

```json
{"kind":"layers","tiled":{"kind":"terminal","terminal_id":"editor"},"floating":[{"terminal_id":"tests","bounds":{"left":15,"top":15,"width":70,"height":70}}],"detached":["log"]}
```

- `tiled` is a grid or `null`. Divider paths start at the grid. The grid
  can be rearranged with `update_view` if the floating and detached lists
  stay identical. Splits and swaps target tiled terminals.
- `floating` is ordered back to front. The four integer percentages measure
  position and extent from the top left of the canvas. Each extent must
  be positive and fit within 100%. Round to the nearest cell, enforce a
  two-column, one-row minimum and clamp the origin to fit.
- `terminals` contains every member once in grid, floating, then detached
  order. `panes` contains only placed rectangles in paint order. A session
  may have zero rectangles. It remains addressable, including through
  status events and archives. A pure grid keeps its original wire shape.

A close returns `"undo":{"ticket":"<opaque>","expires_at_ms":<unix-ms>}`
only to the caller. Keep this bearer credential in memory. The daemon
allows up to 64 concurrent pending closes for 60 seconds each, measured
with a monotonic clock. Natural exit, explicit termination or a daemon
restart can end recovery earlier. The original split or floating position
returns if the surviving layout still matches and the caller can resize
it. With a conflicting edit, lease or smaller canvas, undo restores a
detached member so the current placement stays intact. If the root vanished,
undo recreates its IDs and chooses a new name if the old one is in use.
A new attachment needs a fresh token.

An invalid, expired or already used ticket returns `session_not_found`.
Clients can discard that ticket and offer the previous close. A transport
error leaves the outcome unknown.

`terminal_removed` reports `closed` immediately with a null exit code. The
terminal's scoped stream ends. An undo emits a new `terminal_snapshot`
to matching active subscriptions. A move within scope emits `terminal_moved`
when the owner changes. Placement changes use `view_changed`. No ticket
appears in an event, archive or workspace.

Contracts through `1.5.31` retain the previous request and layout shapes.
They receive the grid, or a single member at canvas size when there is no
grid. Layered archives omit the optional layout for these readers. A
1.5.31 observer receives `moved` for a close, indicating departure from
scope. Older clients cannot issue `edit_pane`.

## Connection lifecycle

Every connection starts with `handshake { protocol, client_name, client_version }`,
where `protocol` advertises the internal build, latest published version, and
explicit `supported_versions` set. The daemon replies with
`handshake_accepted` or a structured error. One command follows a successful
handshake.

Most commands receive one response and close.
[`subscribe_events`](#event-subscriptions-in-1531) opens a one-way metadata stream.
`attach_session` creates a
logical attachment and changes the connection into a bidirectional stream.
`resume_attachment` rebinds a replacement stream to an existing logical
attachment:

- daemon to client: `attached` (including a complete `shell_state` snapshot),
  an optional checkpoint/history pair, replayed `output`, then live `output`
  or negotiated `screen_delta`,
  replacing `checkpoint`, requested `history_page`, `lease_status` and `shell_state_changed`.
- client to daemon: `input`, `resize`, `set_view_zoom`, `resize_pane`,
  `resize_divider`, lease acquire/release, [`request_input`, `respond_input` and
  `input_for_lease`](#input-handoff-in-1535), `heartbeat`, `set_delivery_mode`,
  `presentation_applied`, `history_request`, `history_delta_request`,
  `history_zstd_request`, `history_received`, `request_checkpoint`, or `detach`.
- daemon to client: `heartbeat_ack`, `detached` after an explicit detach is
  processed, and `session_ended` when the child exits.

Explicit `detach` is complete after the client receives `detached`; the daemon
then closes the logical attachment immediately. Transport loss instead
suspends it for the negotiated reconnect grace and never kills the session.
Creating a session carries its initial working directory separately from the
optional command, so the daemon's own process directory is never observable as
session state. Its name is also optional; an omitted name receives a
daemon-assigned unique name. The exact automatic naming policy is an
implementation detail rather than a version-7 wire guarantee.

`kill_session` is a one-response command that explicitly terminates the
selected session and therefore ends every attachment. It is distinct from
`detach`, transport EOF, and client exit, all of which preserve the session.
Only explicit `detach` releases leases immediately; unexpected EOF retains
them until resume or grace expiry.

`attach_session` includes the attaching terminal size and requests for input
and layout leases, plus independent `request_command_line` and
`request_running_command` privacy requests.
Requesting an unheld layout lease is an explicit resize: the daemon applies
that size to the shared canvas before sending `attached`. Without that request, an attach
never resizes the view; the size only lets the daemon report when a checkpoint
was made for another layout. Requesting command-line state never grants access
by itself; daemon policy may redact it.

The terminal size in `attached` is an authoritative PTY-layout fact, not an
instruction to resize a client viewport. Later layout changes arrive as
replacing `checkpoint` stream messages so every attached renderer can adopt
the authoritative reflow without gaining layout ownership.

`get_shell_state` is a one-response command for a noninteractive current-state
lookup. It returns `shell_state_response` with the resolved `session` and the
same complete `shell_state` model used by an attachment. Editable command-line
and running-command visibility remain subject to daemon policy.

## Attachment liveness

`handshake_accepted` advertises a heartbeat interval and an attachment-liveness
timeout. A standard interactive client sends `heartbeat { nonce }` at the
advertised cadence; `ctmuxd` replies with `heartbeat_ack { nonce }`. Under
selected contract `1.2.22`, the reply also carries
`session_history: { session_id, retained_bytes }`. The session ID identifies the
terminal's current owning session, including after a pane move. `retained_bytes`
sums the current retained history of every member terminal, including hidden
panes, whether or not the client has downloaded it. It counts the UTF-8 text of
complete logical lines, with trailing whitespace removed and one LF per line;
styles, live grids, transport framing and a wrapped prefix continuing into the
live grid are excluded. This is the full retained physical-history window,
without the separate normalized-preview byte cap. Clearing history and eviction
can reduce it. The daemon reads cached text counts, refreshing changed terminals
without producing a checkpoint or transferring their history. Earlier selected
contracts omit `session_history` and retain byte-identical heartbeat replies.
Client-local heartbeat RTT uses a monotonic clock and the echoed nonce; no
cross-machine clock synchronization is required. Any valid
post-attach client message also demonstrates client liveness.

The client's peer-silence deadline is independent of outbound writes. A blocked
input or heartbeat write cannot postpone detecting a silent daemon. Incoming
activity renews that deadline even while an outgoing write remains blocked.

If no client activity reaches `ctmuxd` before the timeout, it closes that
transport generation. The logical attachment remains resumable only for its
bounded grace; expiry releases its leases. It does not kill the PTY, shell,
journal, or checkpoint state. This makes a laptop sleep, client crash, or
half-open network path unable to pin input or layout ownership forever.

The initial `attached` reply and later presentation use a separate five-minute
delivery deadline. `ctmuxd` sends only a bounded presentation window beyond the
last `presentation_applied` sequence, so a slow renderer applies backpressure
without turning queue capacity into a transport failure. Heartbeats and control
messages continue while presentation is paused. The delivery deadline still
keeps a client that stops reading entirely from retaining leases indefinitely.

The deadline has priority over a late client frame: an expired attachment
cannot revive itself with a late heartbeat, input, resize, or lease request.
Clients also treat a peer that remains silent for the advertised timeout as a
lost connection and reconnect by session ID, attachment token, and renderer-
applied output sequence.

## Presentation flow control

`attach_session` and `resume_attachment` advertise a non-zero
`presentation_window_bytes`. The daemon charges raw output against that window,
with a minimum charge per frame so fragmented PTY reads cannot create an
unbounded event count. A checkpoint blocks later output until the renderer has
applied it.

Screen deltas consume window credit for the entire original byte range.
After a renderer completes a checkpoint, output or screen delta, the client sends
`presentation_applied { sequence }`. This is delivery credit, not a state hash:
it proves only that the presentation event finished. A client that could not
adopt a checkpoint or geometry may replenish delivery credit while keeping its
own reconnect cursor unset. Heartbeats, detach, input, and lease control remain
independent of presentation credit.

When the child exits, the daemon continues accepting presentation acknowledgements
and pinned history page requests until all final output and requested snapshot
bytes have been sent. It then sends the final shell state and
`session_ended`; the last output frame need not be acknowledged before closure.
This drain keeps the attachment's existing liveness deadline fixed, so a renderer
that stops applying output cannot retain an ended session indefinitely by sending
heartbeats. A stalled attachment closes when that deadline expires.

## Attachment leases

Every `attach_session` creates one logical attachment. Input and layout are
separate attachment-bound leases:

- `request_input_lease` and `request_layout_lease` claim each unheld lease as
  part of the attach operation. They never displace another attachment.
- `acquire_lease` and `release_lease` adjust one capability after attaching.
  The daemon replies with `lease_status`, whose `owned_by_client` field is
  relative to that attachment; other attachment identities are not exposed.
- Contract `1.1.17` also sends changed layout ownership to affected attachments
  after acquire/release, detach, reconnect-grace expiry, and topology changes.
  These unsolicited `lease_status` frames contain `notification: true`.
  Direct replies omit this field (default `false`), so an ownership notification
  cannot acknowledge a pending lease request. Earlier contracts receive only
  direct replies. Clients resolve the status against the terminal's current view;
  notifications can coalesce intermediate changes.
- `attached` contains the initial input and layout lease statuses.
- `input` requires the input lease, and `resize` requires the layout lease.
  An unauthorized command receives a structured error but does not terminate
  the shell session.
- A successful resize that changes the PTY's geometry sends a replacing
  `checkpoint` and new history manifest to every live attachment. It changes neither input
  ownership nor a client's viewport, scroll position, or selection.
- Explicit detach and reconnect-grace expiry release any leases owned by that
  attachment. Transport EOF, write failure, and attachment-liveness expiry
  first preserve them for bounded reconnect. None terminate the PTY or child
  process.

`attached.attachment_token` is random, session-scoped, memory-only, and never
exposes the daemon-private attachment ID. `resume_attachment` with a valid
token immediately supersedes the previous transport generation, including a
half-open one, and returns the same token and current lease status. An invalid
or expired token receives `attachment_resume_rejected`. Output recovery remains
independent: the client must still supply only its renderer-applied
`resume_from`, and input is never replayed.

The two requested leases are intentionally independent. A desktop client can
retain input while a separate client owns layout, and a viewer can attach
without requesting either capability.

### Input handoff in 1.5.35

An agent should attach with `request_input_lease: false` and choose an
explicit request. `acquire` transfers input until release, detach, expiry of
the attachment or another successful handoff. `borrow` temporarily transfers
input and remembers the previous writer. The following are alternative
requests on an attached connection.

```json
{"type":"request_input","expected_revision":0,"request":{"mode":"acquire"}}
```

```json
{"type":"request_input","expected_revision":0,"request":{"mode":"borrow","timeout":{"idle_ms":30000}}}
```

```json
{"type":"request_input","expected_revision":0,"request":{"mode":"borrow","timeout":{"duration_ms":60000}}}
```

Use the last observed `input_control.revision`, or zero if absent, as
`expected_revision`. A free pane grants immediately. When another attachment
owns input, the daemon reserves one request per terminal and starts a
five-second countdown. The current writer keeps input during the countdown.
Other requests receive `busy`. Repeating the same request from the requester
keeps the existing deadline. Passive attach, reconnect, `acquire_lease` and
layout operations never initiate a handoff.

The direct reply is `lease_status` for `input`. Changes also reach other
negotiated attachments as `lease_status` with `notification: true`. These
snapshots can coalesce. `attached.input_lease` and `lease_status.status` carry
the same optional `input_control` object. A pending reply is an acknowledgement.
Wait for `owned_by_client: true` before sending input.

```json
{"type":"lease_status","lease":"input","notification":true,"status":{"held":true,"owned_by_client":true,"input_control":{"revision":0,"pending":{"request_id":2,"request":{"mode":"borrow","timeout":{"idle_ms":30000}},"requester":"agent","by_client":false,"remaining_ms":4998}}}
```

`requester` is an untrusted client display label. `by_client` identifies
the requester to itself. The current writer may send `allow` to grant
immediately or `decline` to keep input. Only the requester may send `cancel`.
The daemon checks the request ID and role for every response.

```json
{"type":"respond_input","request_id":2,"decision":"decline"}
```

Nonempty user input from the current writer automatically declines the
pending request and the same bytes reach the PTY. A transport interruption
or replacement involving either participant cancels a pending request.
If the countdown ends without a conflict, the daemon grants input.

During a loan, `borrowed` carries `timeout`, `lent_by_client` and a snapshot of
`remaining_ms`. Choose exactly one timeout from 1 to 4,294,967,295 milliseconds.
Both clocks start at grant. Only the borrower's nonempty user input restarts
`idle_ms`. A `duration_ms` deadline stays fixed. Output, terminal replies and
heartbeats leave both clocks unchanged. An active loan rejects further
requests except `acquire` from the lender, which reclaims input immediately.
Lender typing is rejected and never replayed. The borrower can return input
with `release_lease` for `input` or detach. Otherwise the loan times out.
Transport loss preserves the loan during reconnect grace and keeps the
original deadline. Expiry of the borrower's attachment also releases input.
If the lender has detached or expired, or the pane was free when borrowed,
return leaves input unheld.

Moving, floating or hiding a pane keeps its attachments, handoff and loan
deadline. Closing a pane for undo revokes the attachments. Undo restores
the terminal without its previous owner, pending request or loan.

On grant and return the ownership revision changes. Bind each queued input
to the revision observed when accepting those bytes. The original `input`
frame represents revision zero. Use `input_for_lease` for later revisions
and for automatic terminal replies. Set `terminal_reply: true` only for
generated replies. The default is false. Old input cannot be delivered
after a loan returns to the same writer.

```json
{"type":"input_for_lease","revision":3,"data":[108,115,13]}
```

`input_control.outcome` describes a refusal or ended turn for the affected
client. Possible values are `busy`, `unavailable`, `stale`, `declined`,
`owner_active`, `cancelled`, `reclaimed` and `timed_out`. A stale request
or response leaves the current negotiation intact. A stale input frame
from a current writer gets `invalid_request`. A non-owner gets
`input_lease_required`. Neither closes the attachment.

Only the requester and daemon need 1.5.35 to start a handoff. A connected
writer on a contract through 1.5.34 has the same five seconds to veto
`acquire` or `borrow` by typing. It receives no prompt or unsolicited input
status and cannot explicitly answer. Every nonempty `input` frame from
that writer counts, including automatic replies it cannot mark separately.
Silence grants the request. A writer still attaching or waiting to reconnect
keeps input and the requester receives `unavailable`.

Older clients keep their original input frames, passive acquisition and
lease status shape. They receive `invalid_request` for the three new
operations. After a transfer their writes receive `input_lease_required`
until they own input again. A loan returns to a surviving older lender
on release or timeout. A client that cached a lost lease can refresh it
with `acquire_lease` for input.

## Shell awareness

Shell-awareness metadata is optional, advisory session state beside the raw VT
journal. It never replaces raw output, terminal checkpoints, or the client's
own viewport and selection state. The daemon must not infer a directory,
command line, shell, or prompt from rendered terminal text.

An attached client always receives a complete `shell_state` in `attached`. It
starts as an explicit revision-zero unknown snapshot; OS observations can fill
cwd and process details even without shell integration. Each later
`shell_state_changed` is a complete replacement snapshot, not a patch. Its session-scoped `revision` increases
strictly; clients ignore an update that is not newer than their current
revision **within the same attachment**. The initial snapshot of a new
attachment is authoritative even when its revision matches a locally cached
snapshot, because input-lease visibility can make its command metadata more
restricted. When an attachment that requested editable command-line or
running-command metadata newly gains the input lease while the corresponding
value exists, `ctmuxd` emits an otherwise unchanged newer snapshot. This lets a
previously redacted client converge without weakening the monotonic revision
rule.

`observed_sequence` is the raw-output **next offset** when the daemon observed
the state: all raw bytes below the offset have reached the daemon. It is useful
only for correlation and display ordering; it is never a resume cursor. A
client may defer presenting a state change until it has rendered raw output
through that offset.

The state contains:

- `shell`: a descriptor with `shell_type` (`bash`, `zsh`, `fish`, `pwsh`,
  `cmd`, `sh`, or `unknown`), an optional integration-format version, and
  advertised reporting capabilities. A trusted shell integration can report a
  new descriptor; the shipped integrations intentionally do not pass their
  private reporter capability to arbitrary command descendants.
- `cwd`: the unmodified, shell-reported working directory, falling back to the
  root shell's OS-observed physical cwd when no report supplies it. A client may
  send it back to the same daemon for an operation such as creating a new session in
  the current directory, but it is not portable across hosts and grants no
  filesystem authority.
- `cwd_display`: an optional daemon-derived presentation of `cwd`. The daemon
  replaces its own user-home prefix with `~`; clients fall back to `cwd` when
  reading a snapshot from an older daemon. Clients must not use this display
  value as an operational filesystem path.
- `cwd_source`: optional `shell_integration` or `process`, absent when cwd is
  unavailable or a snapshot comes from an older daemon.
- `process`: optional native observation containing the root `pid`, optional
  bounded `name`, and `foreground`. The latter is tagged with `state`:
  `unknown`, `shell` (the root shell's group owns the tty), or `child` with a
  verified descendant's `pid` and optional `name`. Names are nonempty, at most
  256 UTF-8 bytes, with no control characters; no arguments or environment are
  collected. This is independent of integration capabilities and command-text
  visibility. Shell-group ownership does not establish prompt state; builtins
  and jobs running without job control cannot reliably be distinguished.
- `prompt_phase`: `unknown`, `at_prompt`, `editing`, or `running`.
- `current_command_line`: an optional editable buffer with an optional cursor
  measured in Unicode scalar values, not terminal columns or UTF-8 bytes.
- `running_command`: an optional non-editable title summary while
  `prompt_phase` is `running`. It is nonempty, at most 256 UTF-8 bytes, and
  contains no control characters. It is not parsed as a process identity or
  command invocation.
- `program_status` carries the terminal's [OSC 7501 records](#program-status-in-1529)
  under `1.5.29` or newer.
- `tui_hint`: `unknown`, `inline`, or `alternate_screen`. The final value is a
  terminal-parser observation, not a claim that an application is or is not a
  TUI. Some TUIs do not use the alternate screen, and some ordinary programs
  do.

`cwd_source` and `process` are additive, default-absent protocol-9 fields.
Older clients ignore them, and newer clients accept older snapshots. Native
observations continue without attachments. OS failures produce absent/unknown
details rather than failing the session; process exit clears live identity.
Physical cwd can differ from logical `$PWD`, and names can be truncated by the
OS. Snapshots are best-effort observations, not guarantees of liveness.

Shell integration reports use a daemon-private, per-session reporter sink and
cannot be submitted through a normal client protocol command. The current Unix
implementation uses a unique mode-`0600` FIFO supplied to a session child as
`CTMUX_SHELL_STATE_PIPE`; future platforms can provide an equivalent private
sink. Shipped shell integrations copy the pathname into a non-exported shell
variable, remove `CTMUX_SHELL_STATE_PIPE`, and open/write/close the FIFO for
each report. Commands executed by that shell therefore inherit neither the
environment variable nor a reporter file descriptor. Reporter records never
pass through the raw PTY journal, so their separate command-buffer copy cannot
enter terminal replay or future journal persistence. Reports remain untrusted
advisory input: shell-awareness state must never authorize operations or
control lease ownership. The daemon assigns both `revision` and
`observed_sequence`.

The live command buffer and short running-command summary can contain secrets.
They are deliberately absent from `session_info` and `list_sessions`. An
attachment must explicitly request each value and currently own the input
lease; the daemon may return `command_line_redacted: true` with
`current_command_line: null` and/or `running_command_redacted: true` with
`running_command: null` under its visibility policy. `get_shell_state`
redacts both because a one-shot query has no input-lease identity. The shipped
integrations clear editable text when a command starts, and ctmuxd clears both
active-text forms when a session ends. This is metadata-channel redaction, not
a guarantee that typed characters are secret from ordinary terminal viewers:
shell line editing often echoes them into the canonical raw PTY output journal.
Daemon shell-awareness state is memory-only. The desktop workspace explicitly
retains only last-known cwd/display-cwd for presentation; it does not persist
editable text, running commands, or live prompt state. See `ctmux-workspace.md`.

FIFO report version 2 retains the version-1 record shape: exactly nine
NUL-delimited fields. The first field is `ctmux-shell-v2`; fields seven through
nine are phase-exclusive active text. During `at_prompt` or `editing`, they
mean `command_line_present`, `command_line`, and `cursor_scalar_offset` just
as in version 1. During `running`, they mean `running_command_present`,
`running_command`, and an empty cursor field. `unknown` reports no active
text. `ctmuxd` continues to accept `ctmux-shell-v1` records with their original
editable-command semantics, so installed v1 integrations remain compatible.

An attachment recovering from bounded output-broadcast lag may miss state
updates. After sending a recovery checkpoint, the daemon sends its latest
complete shell-state snapshot again. This lets clients converge without a
separate shell-state replay cursor.

## Stream sequences

Sequences are byte offsets in the raw PTY output stream. An output frame owns
the half-open range `[sequence_start, sequence_end)`, where
`sequence_end = sequence_start + data.len()`. A
[screen delta](#background-screen-updates-in-1427) carries its raw end explicitly.

The first output byte has sequence zero. Offsets never move backwards within
one running terminal. [Cold recovery](daemon-hotreload.md#recover-sessions-on-startup)
can preserve the session and terminal IDs while starting a fresh PTY and
sequence. Discard the old renderer cursor on a rewind.

The daemon selects a starting point from the optional `resume_from` byte offset.

- With no offset, a fresh attach receives a current checkpoint and history.
- Within the raw journal, replay starts at the requested byte unless a
  [replacement boundary](#pty-geometry-transitions) requires a checkpoint.
- Before the start of the raw journal, the daemon sends a compatible
  checkpoint with paired history and sets `history_gap`. Replay starts at
  the checkpoint's `sequence` (`replay_from`), which can be later than
  `earliest_sequence`.
- An offset beyond the next sequence is rejected.

## PTY geometry transitions

Every changed PTY geometry creates an authoritative checkpoint and paired new
history manifest. This replaces the client grid rather than asking a renderer
with incomplete history to reconstruct remote reflow. A resize does not grant
input ownership or change another client's viewport.

The daemon orders replacement after earlier raw output has been applied and
before later output is sent. Several resizes can share a raw byte sequence;
the daemon's internal replacement revision distinguishes these boundaries.
Each replacement has a fresh `snapshot_id`, invalidating previous history jobs.
The `pty_geometry_changed` variant remains in the protocol for presentation
adapters, but internal build 14 daemon geometry delivery uses checkpoints.

AVT defers reflow of a hidden primary buffer while alternate screen is active.
If geometry changes there, returning to primary also replaces the checkpoint
and history manifest, after the primary buffer adopts the current geometry.

A resume at or before the latest geometry or history-clear boundary receives a
checkpoint. When its boundary remains replayable, the daemon uses that exact
checkpoint; otherwise it replaces from a newer one and reports `history_gap`.
A renderer that cannot adopt the authoritative checkpoint must leave its
reconnect cursor unset.

## Checkpoints

When a client has no previous sequence, its requested sequence is older than
retained raw output, or the request crosses a PTY geometry boundary, `attached`
includes a terminal checkpoint and a terminal-history snapshot with the same
`sequence`. A fresh attachment captures the current screen rather than waiting
for the periodic journal checkpoint. The client restores the live checkpoint
and small recent history tail, then processes output from `replay_from` forward
while fetching full history pages. A checkpoint and history snapshot are
invalid unless both are present and their sequences match.

The daemon sets `history_gap` if `replay_from` exceeds the requested offset or
the checkpoint's paired history is truncated. A checkpoint can skip missed
redraws while preserving every scrollback row. Conversely, older rows can
fall out of the history window while the raw journal still covers the
requested offset. Use the manifest's `truncated` field to identify that
window limit when a manifest is present. The live screen can still be
complete. Clients must expose unresolved discontinuities and avoid inventing
missing lines.

The version-1 checkpoint format is:

```text
format:         ctmux_vt_state
format_version: 1
sequence:       raw stream position represented by the checkpoint
terminal_size:  PTY dimensions used to generate it
payload:        VT restore stream for terminal and parser state
input_prefix:   raw bytes that must follow payload before later output
```

`input_prefix` exists so an incomplete UTF-8 sequence at a checkpoint boundary
is completed by later raw output without changing the checkpoint's parser
state. It is part of the checkpoint format, not an additional output record.

Contract `1.1.18` (build 18) guarantees each terminal's application-requested
`modifyOtherKeys` level in this restore stream. Its bounded observer accepts
levels 0, 1, and 2, tracks fragmented controls, and resets on RIS or keyboard
mode reset. The daemon prepends `CSI > 4 ; level m` before mouse/paste restoration
and the emulator dump, preserving any unfinished parser prefix at the end.
Geometry checkpoints retain the level captured at that exact raw boundary.
Earlier negotiated contracts omit only the captured generated keyboard preamble;
the remaining checkpoint and raw-output bytes retain their historical meaning.
The checkpoint format stays at version 1; no JSON field or operation is added.

The TUI enables per-pane mode-aware key encoding and answers `CSI ? 4 m` with
`CSI > 4 ; level m` only when `1.1.18` is selected. Mode 1 uses tmux's selective
legacy policy; mode 2 encodes modified ordinary keys as
`CSI 27 ; modifier ; codepoint ~`. Local prefix/prompt/copy commands are consumed
before application input. Query replies still require the pane's input lease,
and replayed checkpoint queries produce no replies. Host Kitty keyboard
negotiation is client-local and does not enable an application's mode by itself.

The version-1 terminal-history format is:

```text
format:          ctmux_logical_lines
format_version:  1
sequence:        raw boundary shared with the checkpoint
generation:      identity reset by RIS or erase-saved-lines
revision:        monotonic snapshot revision within daemon memory
retained_bytes:  normalized UTF-8 bytes retained, including line separators
truncated:       whether older lines in this generation were evicted
lines:           recent completed logical lines at manifest.first_line
```

History lines are the daemon emulator's normalized text after terminal controls
have been interpreted. Soft-wrapped physical rows are merged into logical
lines. Alternate-screen output is excluded. The snapshot is bounded by bytes,
physical rows, and emulator cells; its completed transfer is a full replacement,
not an incremental patch. Version 1 does not preserve style runs in historical lines.

The emulator strips trailing whitespace from each complete logical line before
history storage; hard line breaks do not pad stored lines to the terminal width.
This also strips explicitly written trailing whitespace, which the normalized
text does not distinguish from unused cells. Leading and interior spaces remain,
including the column offset preserved by a bare LF (without CR). Soft-wrapped
rows are joined before trailing whitespace is stripped.

`terminal_size` in a checkpoint is authoritative for its restored parser
state. A graphical client must reset or recreate its terminal model at those
dimensions before applying `payload` and `input_prefix`; it must not apply a
checkpoint restore stream into an unrelated live grid. The checkpoint
supersedes every geometry transition represented when that checkpoint was
captured; a later live resize can legitimately share its raw sequence boundary
when no output was produced between the two operations.

If a live attachment falls behind its output broadcast buffer, `checkpoint`
is sent with its paired history as a stream message and clients restore both
before accepting later output. A recovery checkpoint also provides the current PTY geometry, so it
supersedes any queued geometry transition it already covers. A client must
reject a checkpoint or history format/version it does not support.

## Paged history projection (published contract 1.1.14)

Contract `1.0.13` remains supported with complete inline history and no paged
manifest. Paged messages and lease-free checkpoint recovery are sent only when
`1.1.14` or later is selected. Paged history was introduced in internal build 14.

`attached` and `checkpoint` include `history_manifest` whenever they carry a
checkpoint/history pair. Delta-only resumes omit all three. The manifest is:

```text
snapshot_id:     opaque ID of this attachment's frozen transfer snapshot
sequence:        raw boundary shared with checkpoint and recent history
generation:      saved-history clear/reset epoch
revision:        rolling history window revision
scrollback_limit: physical rows retained by the paired terminal emulator
total_rows:      physical primary-scrollback rows selected for transfer
deferred_rows:   available rows before the selected suffix (1.5.36, omitted if zero)
total_bytes:     byte length of canonical JSONL
total_lines:     completed normalized logical lines, after the 4 MiB cap
first_line:      start index of the inline recent logical tail
truncated:       earlier source history was discarded
content_hash:    lowercase SHA-256 hex of all canonical JSONL bytes
```

Each canonical row is a compact JSON object with `text` and `wrapped`, followed
by a newline. Text preserves physical row padding and wrapping. Rows above the
live grid include a partial wrapped prefix which still continues on screen;
normalization excludes that prefix from completed logical history. Alternate
screen checkpoints retain the primary rows captured before switching buffers.
When alternate-screen resize reduces the physical row budget, only the newest
captured primary rows remain and `truncated` becomes true. Contracts through
`1.1.20` retain plain text; `1.2.21` also preserves the styles described below.

### Styled history (published contract 1.2.21)

Each physical row may include a `styles` array. An absent or empty array means
all-default styling, preserving the original `{text, wrapped}` encoding. Spans
have `start` and `length` measured in Unicode scalar values in `text`, not UTF-8
bytes or terminal cell columns. They are nonempty, ordered, nonoverlapping, and
within the row; uncovered characters use default styling.

```json
{"text":"界red","wrapped":false,"styles":[{"start":1,"length":3,"style":{"foreground":{"kind":"indexed","index":1},"bold":true}}]}
```

A style has optional `foreground` and `background` colors. Colors are tagged
`{"kind":"indexed","index":0..255}` or
`{"kind":"rgb","red":0..255,"green":0..255,"blue":0..255}` objects. Boolean
`bold`, `faint`, `italic`, `underline`, `strikethrough`, `blink`, and `inverse`
attributes default to false and are omitted when false. Text remains
control-free; clients validate the spans and
generate only the SGR sequences needed to restore these typed attributes.
Search and copied text contain no styling escape sequences.

Style data participates in canonical JSONL bytes, byte count, and SHA-256. If
styles exceed the 16 MiB encoded-history bound, this contract retains the newest
contiguous suffix that fits and marks history truncated. The manifest's row
count, logical lines, recent tail, and hash all describe this same suffix. Even
an oversized newest row produces an empty truncated history window rather than
blocking the live checkpoint. Earlier selected contracts retain their original
plain row bytes and history window; the daemon caches their encoding separately.
The inline logical tail remains plain text while physical history synchronizes.
Live checkpoints, raw output, history format version 1, and other operations
retain their existing shapes and semantics. All earlier major-1 contracts remain
supported.

The inline recent tail is bounded by 64 logical lines and 16 KiB of encoded
line content. With an explicit row budget in 1.5.36, the encoded preview
array is capped at 1 KiB. A short preview does not imply that older history
is missing. Clients display the screen immediately and acknowledge it
independently of history transfer.

`history_request { snapshot_id, offset, max_bytes }` is valid only on an
attachment stream and requires no lease. `offset` is a JSONL byte offset;
`max_bytes` must be nonzero. The cap is 64 KiB under contract 1.4.24 or later
and 16 KiB under earlier paged-history contracts. The reply is
`history_page { snapshot_id, offset, data, next_offset }`. Chunks may split JSON
rows or UTF-8 characters; assemble them before decoding. `next_offset: null`
marks the final chunk. Validate byte count, row count, and content hash before
replacing the local projection. Snapshot-relative offsets are not permanent
line identities, and hashes verify content rather than infer overlap.

One snapshot, at most 16 MiB encoded, is pinned per attachment. Successful page
access renews its two-minute idle expiry. A new checkpoint replaces the pin and
cancels any queued request for its previous manifest; clients cancel that
previous job when adopting the new checkpoint. Requests for expired or replaced
IDs return `history_snapshot_expired { snapshot_id }`; ignore expiration for a
job already superseded by another manifest. Invalid offsets or
zero page sizes return `invalid_request`. At most one page request is pending.
History pages follow bounded output/control turns so neither screen delivery nor
background history starves the other.

`request_checkpoint` queues a fresh authoritative screen/history replacement
without acquiring a lease. It waits for pending presentation credit and
in-flight output acknowledgements while input and heartbeats remain responsive.
Use it after expiry or loss of a coherent local replay baseline.

Normal child exit retains its pinned history transfer until complete within
the existing fixed drain deadline, then delivers `session_ended`. Explicit
detach, transport loss, or deadline expiry can interrupt backfill; clients must
show the incomplete-history state rather than treat the recent tail as complete.

### On-demand scrollback in 1.5.36

After negotiating `1.5.36`, a viewer can include `history_rows` on
`attach_session` or `resume_attachment`. This optional integer selects the
newest 1 through 10,000 physical primary rows, subject to the daemon's usual
row and encoded byte limits. Omission at open keeps the full transfer.
A compatible raw resume can still omit the checkpoint. Its budget applies
when a checkpoint is next needed.

A viewer can send `{"type":"request_checkpoint","history_rows":256}`
without an input or layout lease. This sets the depth for that attachment
and requests a fresh screen with its matching history. A recovery request
without `history_rows` keeps the current depth. Invalid bounds and use of
the field under earlier contracts return `invalid_request`. The setting has
no effect on other viewers, PTY geometry, terminal storage or archives.

`history_manifest.deferred_rows` counts transferable rows before the
selected suffix. An absent field means zero. The row count plus this value
cannot exceed `scrollback_limit`, which remains the terminal's capacity.
`truncated` describes source retention and the encoded byte bound. Both
flags can apply to one window. The logical preview, counts, JSONL digest,
pages, delta and `history_received` all refer to the selected rows. An
acknowledged window completes the transfer, including at child exit.
With a row budget, the daemon limits the uncompressed preview to the
newest complete logical lines that fit the 1 KiB array. The physical
rows in the pages still include styling, padding and soft wraps.

For example, a viewer can fetch 64 of 10,000 rows and receive
`total_rows=64` and `deferred_rows=9936`. With no intervening output a
request for 256 rows can copy those same 64 verified rows and transmit
192 older rows. The replacement has a new `snapshot_id` even at the same
byte offset. A new attachment must verify its own baseline. Earlier
contracts retain their existing frame shapes and full-window behavior.

### Incremental history in 1.4.26

The client sends `history_received { snapshot_id, content_hash }` after
validating a full snapshot, a reconstructed delta, or an exact local cache
hit. A matching acknowledgement marks the current snapshot complete and
retains its bytes as the next baseline on that attachment transport.
Each side keeps one verified baseline. A new transport can fetch a full
snapshot to establish its baseline.

A later manifest may include a `delta` with `baseline_hash`, `literal_bytes`,
and `copies`. Each copy has a `baseline_offset`, `target_offset`, and positive
`bytes` length. Copies are ordered by their nonoverlapping target byte ranges.
Their source ranges can reuse unchanged encoded JSONL rows anywhere in the
baseline. The literal stream fills the gaps in target order. This supports
appends, row replacements, and removal of rows from the front of the bounded
window. The manifest still describes the complete target, including its byte
count, row count, and hash. A checkpoint offering a delta omits the inline
recent scrollback and sets `first_line` equal to `total_lines`. The live screen
still arrives immediately.

A client with the matching baseline requests literals using
`history_delta_request { snapshot_id, baseline_hash, offset, max_bytes }`.
The daemon replies with the same binary `history_page` shape. Page offsets refer
to the literal stream for a delta request. A zero-length literal stream needs
only reconstruction and acknowledgement. The client validates copy bounds, the
completed target hash, and row metadata before making reconstructed history
available.

A missing or stale baseline, an unavailable or invalid delta, or a delta that
would cost more than a full snapshot uses the existing `history_request`
transfer. The daemon sends `history_delta_unavailable { snapshot_id }` for an
unusable delta request against the current pin. The client can request the
full bytes of that same snapshot. Superseded or expired pins retain the
existing `history_snapshot_expired` behavior. Earlier contracts continue to
transfer full snapshots.

### Compact history pages in 1.5.30

The selected contract permits compact pages for both `history_request` and
`history_delta_request`. A client can also allow Zstandard for one page by
sending `history_zstd_request { snapshot_id, offset, max_bytes, baseline_hash? }`.
Omit `baseline_hash` for a full snapshot. Include it to request the literal
stream of an incremental transfer. The same pin, expiry, fallback and
acknowledgement rules apply. The desktop, TUI and CLI request Zstandard over
SSH. Earlier contracts retain their original requests and page formats.

All three page tags use the [same header](#raw-output-and-history-frames-in-1424).
The length prefix counts the encoded wire payload. The 64 KiB page limit,
`max_bytes`, `offset` and `next_offset` count decoded bytes in the requested
stream. When the continuation byte is 1, add the decoded page length to
`offset`. Decode each page independently before assembling the stream.
Snapshot hashes, byte counts and delta copy ranges still use canonical JSONL.

| Tag | Body after the snapshot ID |
| --- | --- |
| `0x02` | Original bytes, including an empty final page. |
| `0x05` | Compact records that expand to the exact original bytes. |
| `0x06` | A single Zstandard frame of the original bytes with a declared content size and no trailing data. Only allowed in response to `history_zstd_request`. |

An encoded body must be smaller than its decoded bytes. The daemon tries
level 1 Zstandard on opted-in pages of at least 1,024 bytes and uses it
only if it beats both raw and compact sizes. A request can therefore
receive different encodings on successive pages.

Each compact record begins with a two-byte unsigned big-endian header.
Read both bytes before scanning for LF, since either header byte can equal
LF. A header of `0xffff` copies the following bytes verbatim through the
next LF or the end of the page. This preserves fragments even when a
page boundary splits a UTF-8 character or an escape sequence.

For other headers, bit 15 is the wrapped flag and the low 15 bits count
trailing ASCII spaces. The remaining record contains the original JSON-escaped
text without surrounding quotes or trailing spaces, optionally a NUL followed
by the original JSON styles array including brackets, then LF. Rebuild
`{"text":"…","wrapped":false}` with the indicated spaces restored inside
the string, `true` for a wrapped row, and `,"styles":[…]` before the closing
brace when present. Append LF. Preserve the original escaping and style
bytes, including styles on padded cells.

## Deliberately deferred

- disk-backed journals;
- disk-backed shell-awareness metadata;
- durable command-line visibility and authorization policy;
- process restart policies and generations;
- Windows named-pipe transport.

## Shared pane zoom (published contract 1.1.15)

Internal build 15 adds the attached `set_view_zoom { terminal_id }` operation.
A terminal ID zooms that member of the attachment's view; `null` restores the
saved split layout. The attachment must own that view's layout lease. Input
ownership is independent, and zoom never takes another client's lease. Invalid
targets and denied ownership produce nonfatal control errors.

`view_snapshot` adds optional `zoomed_terminal_id`. The saved `layout` and
`panes` retain each placed terminal's ordinary rectangle. `terminals` reports
each actual PTY size, including detached members. A detached member cannot
be zoomed. When zoomed, clients render only that terminal at
`(0, 0)` with the full `canvas_size`. Membership always comes from `terminals`,
so hiding a pane does not close its attachment or discard copy state.

Zoom enlarges the selected PTY; hidden PTYs retain their dimensions until
unzoom. A canvas resize while zoomed resizes the selected PTY. Unzoom reflows
the saved splits into the current canvas. Layout/membership mutations clear
zoom before reflow, and exit of the zoomed terminal clears zoom. Detach and
reconnect retain shared zoom. Geometry checkpoints continue to replace live
screen/history boundaries; frozen local copy selections remain independent.

The mutation is acknowledged with a `view_snapshot` on its attachment stream.
New-contract attached clients also receive coalesced view snapshots after shared
geometry/zoom changes. Clients use view revisions to discard stale updates.

Contracts `1.0.13` and `1.1.14` remain implemented. Their snapshots omit the zoom
field and their attachment streams do not receive unsolicited view snapshots.
They retain the ordinary split grid and all terminal membership; while a newer
owner has zoomed a PTY, older viewers clip that PTY's output to its split region.
They cannot request zoom. New clients disable zoom after negotiating an older
contract.

## Shared pane sizing (published contract 1.1.16)

Internal build 16 adds split `weights` and the attached `resize_pane` request.
Keyboard resizing uses `resize_pane { request_id, terminal_id, direction, amount }`.
Weights are relative
positive integers; an omitted or empty list retains the historical equal split.
A nonempty list must match the number of children. For example:

```json
{
  "kind": "split",
  "axis": "horizontal",
  "weights": [30, 69],
  "children": [
    { "kind": "terminal", "terminal_id": "terminal-a" },
    { "kind": "terminal", "terminal_id": "terminal-b" }
  ]
}
```

Allocation reserves one cell per divider, clamps children at their recursive
minimum sizes, and divides the remaining cells proportionally. Integer residual
cells go to earlier children deterministically. Pane rectangles are authoritative
for every client; clients do not allocate from weights themselves. Canvas resizing
retains the saved ratios, subject to minimum sizes and integer rounding.

`request_id` is a client-generated opaque string of 1–256 UTF-8 bytes.
`direction` is `left`, `right`, `up`, or `down`; `amount` is a positive `u16` cell
count. The attachment must own the view-wide layout lease, and `terminal_id` must
identify a live member of that view. The nearest ancestor split with the requested
axis supplies the divider after the selected child, or the preceding divider if
that child is last. Left/up moves that divider negatively; right/down moves it
positively. The two adjacent subtree minima limit movement. Other siblings keep
their current extents. A layout with no matching divider, or a divider already at
its limit, produces an unchanged successful result.

A changed resize atomically clears zoom, reflows all member PTYs, and increments
the view revision. Invalid requests and unchanged movements retain layout and
zoom. Reflow failure restores the previous layout and zoom. Proportions survive
split, terminal removal, session merge, and reconnect within the daemon lifetime;
new splits begin equal and redundant one-child nodes still collapse.

The reply is `pane_resize_result { request_id, outcome }`, where `outcome` is
`{ "kind": "applied", "view": ... }` or
`{ "kind": "rejected", "code": ..., "message": ... }`. Applied includes the
current snapshot for an unchanged movement. Clients correlate the request ID
instead of treating unrelated view broadcasts as acknowledgements. Rejection is
nonfatal. Shared view broadcasts continue to notify other attached viewers.

Contracts `1.0.13`, `1.1.14`, and `1.1.15` remain supported. Their view snapshots
omit weights while retaining authoritative unequal pane rectangles. Contract
`1.1.15` retains zoom and view broadcasts. Earlier contracts cannot request pane
resizing or supply weights. New clients disable resizing after negotiating an
earlier contract.

One-shot `update_view` remains an arrangement operation, not a resize path. Updates
with matching split axes and child counts preserve the existing positional weights,
including updates from clients that cannot send them. Changing explicit weights or
restructuring a weighted node ambiguously is rejected; clients must use the attached
resize operations to change proportions. This prevents arrangement updates from
bypassing resize ownership or silently restoring equal sizes.

### Exact divider dragging (published contract 1.1.17)

Internal build 17 adds `resize_divider` and unsolicited layout lease notifications.
Clients require negotiated `1.1.17` before sending a divider request. Connections
selecting `1.1.16` retain keyboard pane resizing and receive only direct lease
replies; they never send the new operation to a build-16 daemon. Unsupported
dragging is rejected locally without disconnecting or changing ownership.

Mouse dragging uses `resize_divider { request_id, view_id, expected_revision,
split_path, boundary, position }` on the layout-owner attachment. The same
`pane_resize_result` acknowledges it. `split_path` is a list of child indices
from the layout root to a split; an empty path selects the root split. `boundary`
selects the gap after that split's child, from zero through `children.length - 2`.
The path is limited to the existing 16-level nesting bound. View identity and
revision must match before mutation; this also prevents a moved attachment from
editing a different view whose revision happens to match.

`position` is the absolute canvas cell coordinate of the gap: x for a horizontal
split, y for a vertical split. It identifies the gap cell, not its visual center
at an additional half cell. The daemon clamps movement at adjacent subtree
minimum sizes and preserves other sibling extents. An unchanged position returns
the current view and retains zoom; actual movement uses the same atomic reflow
and rollback as keyboard resizing. Invalid paths, boundaries, stale snapshots,
and denied ownership are nonfatal rejections.

Clients serialize drag requests with at most one in flight and coalesce pending
motion into the latest absolute position. They advance the expected revision
from correlated confirmations. Changed topology, canvas, view identity, or zoom
cancels the gesture; clients must not retry an old path against a new topology.
All pane geometry remains daemon-confirmed. A local pointer preview does not
resize PTYs or alter another client's rendering.

The divider directions and default Ctrl-arrow/Alt-arrow increments follow tmux's
[resize command](https://github.com/tmux/tmux/blob/master/cmd-resize-pane.c) and
[key bindings](https://github.com/tmux/tmux/blob/master/key-bindings.c).
