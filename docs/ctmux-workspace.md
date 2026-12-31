# App-owned workspace

The app's workspace answers “which sessions do I want to keep here?” It is
separate from `ctmuxd`'s live inventory and from SSH authorization. A session
can be remembered by several clients. `ctl-agent` stores only its environment ID;
`ctmuxd` continues to own all shells, PTYs, history, checkpoints, and leases.

## Disk format and ownership

The native backend keeps two files under `~/.tokn/ctl` on every platform:

- `hosts.json` (schemas 1 and 2) owns saved remote hosts, reusable gateways, and
  optional host color preferences.
- `workspace.json` (schema 10) owns session membership and presentation state.

Their shared lock file and schema backups live alongside them. The app reads
only this location; old `rmux`, `ctmux`, and Tauri app-data locations are not
imported. VPN profiles and keybindings use `vpns.json` and `keybindings.json` in
the same directory. Global reusable task definitions use `tasks.json` there;
project definitions stay in `<project-root>/.ctl/tasks.json`.

The host catalog contains:

- `hosts`: stable `host_id`, display `name`, named `connection_methods`, and
  `preferred_method_id`. Each method has a stable `method_id`, name, and structured
  SSH `target`. Optional host-level `remote_info` contains the verified remote ID,
  agent version, and bundle metadata;
- reusable `ssh_gateways`, referenced in order by a method's `gateway_route`.
  Route steps may also reference a saved `host_id` and its selected `method_id`,
  or a saved VPN profile. Host links reuse the method's current route and endpoint;
- optional schema-2 `host_colors`, mapping stable host IDs to six-digit `#RRGGBB`
  colors. Appearance preferences can reference local, discovered, or unavailable
  hosts without adding their connection definitions to the catalog. Unset remote
  colors use the stable default. The GUI keeps Local fixed white and ignores any
  saved local color override.

Color overrides use catalog schema 2; catalogs without overrides retain schema 1.
Updated clients read both formats, and resetting every override permits schema-1
output again. Older clients reject schema-2 catalogs and preserve the file rather
than discarding unfamiliar preferences. Host color preferences are independent
of the workspace schema.

The workspace contains:

- `workspace_id`, `schema_version`;
- `sessions`: `(host_id, session_id)`, name, last-known cwd/display cwd, and optional
  `last_known_terminal_size` and `last_seen_at_ms` observations;
- ordered `tabs`, optional `active_tab`, and optional `pinned_tabs`, referencing
  sessions or managed tasks;
- optional `attached_tabs` recording which open sessions to reattach on restart
  and whether each should resize with the window.
- task references, sidebar selection, and task drafts with source scopes and
  original saved-definition revisions;
- loopback-only port-forward definitions and whether each should be restored;
- `host_identities`: observed remote identity pins for hosts referenced by
  sessions, tasks, forwards, or linked gateway routes in the host catalog. Pins
  remain valid without direct workspace references or an available catalog;
  host IDs must be nonempty, unique, and remote. These observations are not host
  definitions.

Schema 10 stores each attached tab once by `host_id` and `session_id`. The
`resize_with_window` flag records whether the tab was following the window
and defaults to `false`. A false value can also mean that another client held
control. The desktop therefore stores explicit **Fixed** and **Scale**
choices separately in local display preferences. An absent or empty
`attached_tabs` list leaves all tabs detached, including the selected tab.
This is a local workspace change. The daemon protocol is unchanged.

Migration from schema 9 saves the original file as `workspace-v9.backup.json`
and preserves tab order, pins, and selection. Older desktop versions cannot
read schema 10. The updated `ctl host` accepts workspace schemas 8 through 10.
Older workspaces did not record attachments, so migration marks only the
selected local session for reattachment. If a remote
tab was selected, all tabs stay offline. Open other tabs once to establish
their attachments for subsequent restarts.

Schema 9 introduced typed references to pinned open tabs. The tab
strip displays pinned tabs first and preserves the order from `tabs` within
each group. Migration saves the original schema 8 file as
`workspace-v8.backup.json`. Existing tabs start unpinned.

Schema 8 imports existing saved hosts and gateways into the catalog before
removing them from the workspace. Import is idempotent across a crash between
file commits. Schema 7 is preserved in `workspace-v7.backup.json`; earlier schemas
receive their corresponding backups. Existing conflicting catalog definitions
are preserved and block migration rather than being overwritten. Host IDs and
all session, tab, task, and forwarding references remain unchanged.

Schema 7 introduced machines with multiple connection methods. Earlier SSH
targets migrate to one `default` method named `SSH`, use the destination as the
initial host name, and move verified environment metadata to the host. Saved
hosts are never merged. The local host has ID `local`, name `Local`, and no SSH
methods or remote identity; it is synthesized rather than saved in the catalog.

Every saved remote host has at least one method and a preferred method that
exists on that host. Method IDs are unique within a host; destinations need not
be globally unique. Method targets exclude runtime host metadata and resolved
gateway copies. The app resolves gateway references and supplies the expected
remote identity when connecting.

Linked host routes are expanded before transport use. The catalog rejects cycles,
missing hosts or methods, and expanded routes longer than eight hops. A referenced
host or method cannot be removed until its dependent route links are removed.
Existing sessions keep their original resolved transport snapshots.

Schema 6 introduced reusable SSH gateways. Schema 5 adds the central Ports
sidebar selection. It preserves the schema 4 port-forward definitions and
creates a recoverable v4 backup during migration.
The Ports sidebar groups saved forwards by host, including stopped forwards,
while runtime status remains owned by `ctld` and is never written to the
workspace. Schema 3 stores saved task definitions in separate shared project/global
catalogs. The workspace keeps `task_definition_scope` and references, while
definitions are loaded as view data and excluded from subsequent workspace
writes. Schema 2 definitions are imported into the global catalog with a
recoverable backup before migration commits. See
[shared task definitions](task-definitions.md) for paths and migration behavior.

An outer opaque `revision` fences stale writers. Runtime status, process names,
runtime command lines, terminal output, output sequences, passwords, and attachment
tokens are excluded. Cached cwd is presentation only: it is not treated as live
shell awareness or used to create a shell automatically.

Remembered terminal dimensions describe the observed pane grid and its pixel
dimensions when available, not the outer application window. Restoring them
does not resize the remote session or claim that it is still running. Older
entries without dimensions retain an unverified display fallback; that fallback
is not saved as an observed size.

Unattached rows show a compact age such as `2h ago`, with the exact timestamp on
hover. Last seen means this app positively observed the session through a
successful create, list, inspection, attachment, or incoming attachment event.
Heartbeats cover quiet terminals. Live observations are coalesced before
publication, and failures retain the latest observed time. Cache restoration,
tab selection, connection attempts, and local disconnects do not refresh it.
Entries without a recorded timestamp omit the age until observed again.

Native commands `load_workspace`, `update_workspace`, `load_hosts`, and
`update_hosts` run filesystem I/O off the UI thread. Writes use an interprocess
lock, revision comparison, a private
same-directory temporary file, file sync, atomic replacement, and directory
sync on Unix. Both files are owner-only on Unix. Malformed or duplicate references,
corrupt/future schemas, symlinks, and oversized files are rejected without
overwriting the existing document. The UI serializes its writes and offers
retry for I/O failures; a revision conflict requires reloading the app.

The first launch migrates the old `ctmux.remote_hosts` WebView value only if no
native workspace exists. It saves hosts into the catalog without contacting them
and removes the legacy value only after both stores save successfully. No earlier
session membership was
stored, so users must explicitly import their previous sessions. Migration
never assumes every session on a remembered host belongs in this workspace.

## Hosts, connection methods, and remote identity

A host represents a named machine, independently of the addresses and gateways
used to reach it. This version supports one remote account/ctl environment per
host. **Add host** asks for an SSH address or existing alias, a display name, and
authentication. It verifies the remote environment, then automatically saves the
named host with an initial `SSH` method in `hosts.json`. Display names may contain
spaces and do not rename SSH aliases. This flow does not write OpenSSH config.
Additional methods and gateway routes use the connection editor in **Host settings**.
A new direct method can explicitly export a managed OpenSSH entry with **Also
save to OpenSSH config**. Export is off by default and unavailable for existing
config aliases or gateway routes; the host catalog remains authoritative for
the saved method.

Concrete aliases in `~/.ssh/config` and its `Include` files appear as hosts in
memory, grouped under **SSH config · Virtual** in host and session pickers,
separately from **Saved hosts**. They stay out of
the sidebar until connected. Referenced hosts remain visible after restart;
connections without remembered work stay visible only for the current run.
Each uses a deterministic `ssh-config:<encoded alias>` ID and delegates
connection settings to OpenSSH. Merely displaying or connecting to one never
persists its definition. Saving a customization promotes it to a saved host with
the same ID. A saved record with that ID overrides the projection. Otherwise,
a saved pure alias method suppresses a duplicate projection only when no
workspace sessions, tasks, or forwards refer to the projected ID. Addresses,
names, and matching remote IDs never cause automatic host merging.

When an alias or saved definition disappears, existing references remain as an
unavailable host. Restoring the definition restores access. Connections to an
unavailable alias are blocked before SSH can interpret it as a DNS hostname.
For a promoted alias, an unavailable original alias method does not disable
other inline methods on the same host. Runtime expected-identity observations
protect remembered sessions even if catalog metadata changes; autosaving those
observations does not overwrite the catalog identity.

Each host row offers **＋ New shell** with the host already selected; the working
directory prompt remains before creation. Remote rows also offer
**Connect/Disconnect**, **Ports**, and **Settings**. Unavailable hosts keep Settings
accessible, with editing and connection controls disabled.

**Remove host** lives in the **Danger zone** in Settings and requires confirmation.
It removes workspace session entries, tabs, port forwards, and saved SSH
credentials, while remote shells keep running. Hosts used as gateway hops must
be removed from dependent routes first. The command palette's removal action
also opens Settings for confirmation. Discovered SSH-config and Tailscale hosts
cannot be removed until saved as customized hosts.

**Host settings** manages the host name, method names, connection settings, and
preferred method. **Connect host** uses the preference; **Connect using** selects
a specific method without changing that preference. There is no automatic
fallback after a failed attempt. Editing settings or changing the preference
does not replace an existing terminal transport. Method verification may open
an SSH connection, but applying the method to remembered sessions requires an
explicit connection. The current selected route is runtime state; after app
restart the preferred method is used for subsequent connections.

Host connection status comes from live OpenSSH master checks across saved and
active methods, refreshed every five seconds and on window focus. It is separate
from remembered remote identity and per-session attachment state. The sidebar
uses the host name's color for status: white for connected or available, gray for
unavailable, yellow for warnings, and red for errors. The host's chosen color dot
is filled only with current
connection evidence and hollow otherwise; Local remains solid white. Hovering or
focusing the name opens a details card with connection, reachability, method,
operation, and session-lookup information. Session reconnects and attachment
failures stay on their own session rows. Session inspection failures can mark the
host name as a warning without changing its confirmed connection or dot fill.
Checks neither start `ctld` nor request authentication.

**Disconnect host** detaches its active terminal view, cancels pending connection
work, pauses forwards, and closes all of the host's saved and active SSH masters.
It retains tabs, session/task membership, credentials, and enabled forward
preferences. Remote shells and tasks keep running. Masters are shared by desktop
windows, so other windows using those routes also disconnect. The pause lives in
the running app and `ctld`, not in `hosts.json` or `workspace.json`. Background
refreshes and forwarding restoration cannot undo it; an explicit connection
resumes the chosen route and its forwards. A failed disconnect remains visible
as an error and can be retried.

**Connect host** discovers an account-owned UUID and the installed agent version
on the same SSH stream used to verify the ctmux service. Bundled installations also
report the app version, bundle ID, Git revision, and target triple. The host details
card shows the last discovered metadata.

All methods saved on a host must verify the same account-owned UUID. Adding a
method retains the existing methods, and verifying a matching UUID never merges
separate hosts. An explicit successful connection updates the selected route for
that host's sessions and tabs while retaining their IDs, ordering, selection,
cwd metadata, and terminal caches. Port forwards and task references continue
to belong to the same stable host ID.

Every subsequent desktop connection checks the expected UUID before sending service
commands. A different UUID at a saved address is rejected without rebinding the saved
sessions. Different SSH accounts normally have distinct ctl data directories and IDs.
An old workspace learns its ID on its next successful **Connect host**. A
different account/environment requires a separate host; matching addresses or
display names are not evidence of shared session ownership.

The identity is `~/.tokn/ctl/remote-id` under the remote user's home directory
on all platforms. `ctlup` keeps runtime bundles under `~/.tokn/ctl/ctlup/store/runtime/`
and records the active bundle in the updater registry. Upgrades leave the
identity file in place.
Concurrent first connections publish one complete UUID file without
overwriting a competing creator. The agent and updater accept trailing LF or CRLF
when reading an existing UUID. Corrupt identity files fail discovery and remain
available for inspection. Copying a ctl data directory copies its identity, so
independent cloned environments must receive separate IDs. Keep the identity file
when moving or restoring the same environment.

CLI and desktop service channels use `ctl-agent connect --identity`, which emits
the stable `ctl-ssh-identity\n` marker, negotiates the identity contract, and then
writes a big-endian 32-bit JSON byte length (at most 8192) and identity JSON before
service bytes. Unpublished older agents require repair for contract negotiation.
See [protocol versioning](protocol-versioning.md). SSH remains responsible for authentication
and host-key verification; the UUID is not an authorization credential. Before
starting the agent, the Unix wrapper emits `ctl-ssh-nf\n` when it is absent so
installation does not depend on the remote shell's diagnostic language.

When SSH verification reports an ctmux protocol-version mismatch, the desktop
offers **Update remote components** using the shared updater and verifies the
same connection again afterward. Attachment errors expose the same action.
Installation preserves running sessions and does not restart an existing daemon;
if it remains incompatible, the flow offers a separate **Force restart**
confirmation warning that all ctmux sessions for the remote account will end,
including sessions used by other clients. **Not now** preserves those sessions.
The agent advertises restart support in identity metadata; older agents default
to unsupported, and the desktop checks this before offering confirmation and
again before sending the command. Automatic remote updates use the configured
publication channel. In a development checkout, explicitly select **Build from
checkout** to include uncommitted changes in a Linux x64 or ARM64 bundle.
Remote installation verifies the selected bundle's own metadata and compatible
contracts without requiring the desktop's revision.
After confirmation, the fixed `ctl-agent restart-ctmux` operation checks the remote
identity, requests shutdown through the owner-only control endpoint, starts the
installed companion daemon, and re-verifies the connection. It never signals
processes by name or removes live sockets; unsupported control endpoints report
an error and require manual restart. Closing the progress dialog cannot undo a
restart already requested. Local attachment errors offer the existing confirmed daemon
restart action.

## Sidebar order

Drag a host heading to move the host and its sessions together, including
Local. Drag a session row to reorder it within its host. The horizontal line
shows the drop position. Press Escape to cancel, or clear the search filter
to enable reordering again.

With a host heading or session row focused, use Shift+↑ or Shift+↓ to move
one position. **Move up** and **Move down** are also in the row menu.
These changes leave open tabs, task order and remote sessions untouched.

The desktop remembers the order on this device using stable host and session
IDs. When you open a new tab from a session, the new session appears directly
below its source on the same host. Other new entries follow the ones you
arranged. Hosts without a stable ID and their sessions keep their order only
in the current window.

## Lifecycle

| Action | Workspace effect | Remote effect |
| --- | --- | --- |
| Launch/restart app | Restore tabs and selection with session status unverified | Reattach previously attached sessions by ID. Remote tabs require an existing verified SSH connection. Enabled forwards restore separately. |
| Add host | Save the verified named host in the catalog | Verify the candidate via SSH |
| Discover SSH config aliases | Project hosts in memory; retain existing references | No connection or write |
| Save projected host settings | Persist a host with the existing projected ID | No connection for metadata-only changes |
| Add/edit connection method | Save the verified method on its host | Verify the candidate via SSH; leave existing terminal transports unchanged |
| Rename host/method or change preference | Save metadata; preserve references | No connection or transport switch |
| Connect host / Connect using | Select the preferred / explicitly chosen method; inspect known entries; resume the selected tab on that host, otherwise its first open tab | Authenticate through that method, inspect known IDs, then attach |
| Disconnect host | Retain entries, tabs, credentials, and forward preferences; pause runtime work | Close shared SSH masters and forwards; keep remote sessions and tasks running |
| Open session | Select/open its tab | Attach through an available connection; a manually disconnected host requires Connect host first |
| Create shell | Persist new membership before attaching | Authenticate and verify the selected SSH host if remote, then create one session |
| Add existing session | Remember selected entries | Authenticate and verify the selected host, then enumerate its sessions; no attachment |
| Refresh known sessions | Update observations; retain missing/unreachable entries | Inspect known IDs only, not full inventory |
| Close tab | Close the tab and keep the sidebar entry | Detach this tab's pane channels and leave the session running |
| Remove from workspace | Forget the sidebar entry and close its tab | Leave the session running |
| Terminate session | Remove the entry after termination succeeds or the host reports it missing | Stop all panes in the session for everyone |
| Restart local ctmuxd | Mark local entries missing | Terminate all local sessions, including other apps' sessions |

An unreachable host is not evidence of a missing session. Successful inspection
or attachment is authoritative for live state; `session_not_found` marks an
entry missing. A session that exits while attached remains remembered as exited.
On the next app restart, saved entries are again unverified until contacted.

Only one root session tab is active per desktop window. Its server-owned view
may attach multiple terminals concurrently. Split-right and split-below update
that shared view, and moving a pane to a new session remembers the new root in
the workspace. Session merging is not exposed in the GUI. Terminal IDs and
layout are runtime metadata, not workspace-owned layout definitions.

Opening a root resolves its current first terminal and restores a fresh
checkpoint. Explicit terminal selection and reconnects use the terminal ID and
can resume cached output; one terminal's cursor is never reused for another.

The compositor refreshes the active view every two seconds, with immediate
updates after local mutations and primary PTY geometry changes. Existing terminal
renderers remain mounted when split geometry changes. Each session has one
split-only view; session tabs provide navigation without nested tab groups.

Protocol 12 gives the view one shared cell canvas and one resize lease. The
controlling client measures the whole canvas viewport; the server divides it
into PTY rectangles with one-cell dividers. Secondary panes never resize from
their own DOM bounds. Other clients display the same geometry through a scrollable
viewport. Input leases and active pane focus stay independent.

Pane controls sit in the workspace footer. Side-by-side panes have equal height.
The desktop shades inactive pane backgrounds and marks the focused side of each
adjacent divider. These cues leave cell positions and application colors intact.
The selected tab and session row follow the focused pane's shell and directory.
If the viewport is too small for the split tree, the daemon preserves the
minimum valid grid and the client scrolls it. New splits use equal proportions.
The daemon retains resized proportions in its shared layout, so the TUI and
desktop render the same unequal rectangles. Resizing uses the actual layout-owner
attachment, independently of which pane has focus or owns input. Keyboard
resizing supports contracts `1.1.16` through `1.1.18`; earlier clients keep the
authoritative rectangles.
Exact mouse dragging requires `1.1.17`. A connection selecting `1.1.16` keeps
keyboard resizing but rejects dragging without disconnecting or changing leases.
Drag a divider with the primary mouse button to resize adjacent panes. Vertical
dividers move horizontally; horizontal dividers move vertically. The pointer
snaps to terminal cells, and the daemon clamps movement at subtree minimum sizes.
The existing line has a wider hit area without changing PTY dimensions. Resizing
does not move focus or remount terminal renderers.

Dragging requires the view's resize lease. **Take resize control** requests it
only if free. By default the owner uses **Resize** to match the grid to the
visible viewport. **Fixed** and **Scale** preserve the grid while retaining
control of pane sizing and zoom. **Release resize control** releases
ownership and stops auto resizing. The toolbar and status row recognize the owner
among all attachments in this GUI window, including saved SSH aliases verified
against the same remote identity. Pane actions and viewport measurements route
through that owner, so selecting another pane or alias does not require acquiring
the lease again. Secondary pane measurements never resize the shared canvas.
Ownership changes update observers as owners release control, detach, or expire,
and when panes move between views. A drag stops on Escape,
pointer cancellation, window blur, disconnection, lease loss, pane exit, zoom,
or a changed layout/canvas. Mouse release keeps the final requested position;
already confirmed movement remains applied. Each confirmed resize is visible
to desktop and TUI clients sharing the view.

Closing a tab, ending a session, or disconnecting its host removes the
corresponding attachment from `attached_tabs`. A temporary connection loss
preserves the last successful attachment for the next launch.

On normal quit, the app waits up to five seconds for the daemon to confirm
detachment so that a quick relaunch can reacquire control. After a crash or
an interrupted detach, the daemon can reserve controls during its reconnect
grace period. A new attachment respects those reservations.

At startup, the app makes one attempt per previously attached open session
using its exact ID. Background tabs keep their place without taking focus.
Remote tabs wait for the initial host status check. The preferred method must
have a live SSH connection matching the expected remote identity. Otherwise
the tab stays offline until you connect explicitly. Startup never prompts for
SSH credentials or switches to another method.

The app requests input and resize control independently. The daemon grants
each lease only if free. If another client owns input, the tab stays read-only.
The default is **Resize** after acquiring resize control and **Scale**
otherwise. **Scale** centers the shared grid and changes only local text size.
**Fixed** centers it at the preferred text size. The desktop remembers either
local choice for each open tab across restarts. Selecting **Resize** clears
the local override. Background tabs wait for a visible measurement before
sending a new grid size.

Connecting a host with no open tabs only refreshes its known entries; it does
not reopen detached tabs or import sessions. A late host inspection cannot
override a newer tab selection, reopen a closed tab, or attach after window close.

If remote creation succeeds but local persistence fails, the shell is not
killed or created again automatically. Its entry stays in memory, attachment
is deferred, and the app asks the user to retry saving. Closing the workspace
window or choosing **Quit ctmux** (Cmd-Q on macOS) waits for queued writes,
including the latest active tab, before detaching. A failed save or an ongoing
shell creation pauses both actions. Closing just the workspace leaves separate
preview windows open. Quit closes them after the save succeeds.

An exit that bypasses the workspace, such as a force quit, can lose the
latest pending change. Atomic replacement preserves the previously saved
workspace.

Saved membership does not make terminal processes durable across a remote
`ctmuxd` or machine restart. After app restart, attachment is fresh and uses a
checkpoint; no old attachment token or keyboard input is replayed.

## Verification

Run the frontend suite and native persistence/transport tests:

```sh
pnpm desktop:test
cargo test -p ctmux-app -p ctl-agent
```

The opt-in live test targets the repository's Docker/Podman fixture at
`ctmux@127.0.0.1:2222`. It starts two independent native client processes. The
first creates two temporary sessions and persists only one; the second loads
that workspace, inspects only its known ID, and attaches from a fresh
checkpoint. The parent cleans up only its two recorded test sessions, even
when a child fails. Configure and verify SSH host trust first (an isolated
known-hosts file can be supplied through a test-only `ssh` launcher).

```sh
CTMUX_WORKSPACE_TEST_IDENTITY=/absolute/path/to/private-key \
  cargo test -p ctmux-app \
  workspace::remote_test::docker_workspace_survives_client_restart \
  -- --ignored --exact --nocapture
```

## Terminal prefix shortcuts

Keyboard Shortcuts includes a terminal prefix and individually editable prefix
bindings, saved alongside direct app shortcuts in `keybindings.json`. Existing
files retain their direct bindings. The default prefix is literal Ctrl+B on all
platforms; if a legacy shortcut already uses it, the prefix stays disabled until
explicitly configured. A prefix can be Ctrl+letter or Alt+letter; blank disables
it and `default` restores it. Explicit conflicts are rejected before saving.
The ctmux preset uses V/S for splits; the tmux-style preset uses %/double quote.
Both presets retain direct app shortcuts.

With a terminal focused, press the prefix then:

| Key | Action |
| --- | --- |
| V / S | Split right / below |
| Arrow | Focus the adjacent visible pane |
| Ctrl + Arrow / Alt + Arrow | Move a shared divider by one / five cells; requires resize ownership |
| Z | Zoom/unzoom the focused pane in the shared view; requires resize ownership |
| M, then arrows | Swap the focused pane with neighbors in the shared layout |
| ! | Move the pane to a new session |
| N / P | Next / previous session tab |
| C | Create a new shell in the current target |
| : | Open the command palette |

Press the prefix twice to send its bytes to the focused terminal, subject to its
input lease. Escape cancels the pending sequence or move mode; Enter also exits
move mode. Unknown keys cancel a pending sequence without sending partial input.
A floating hint overlay shows bindings without changing the terminal dimensions.
Dialogs, nonterminal inputs, composition, and window blur do not retain a pending
prefix. Pane focus and shared zoom preserve existing renderers, while moves use the
server view revision to reject concurrent layout conflicts. Focus and resize
arrows can repeat for 500 ms. Resizing a divider unzooms the shared view when it
moves, clamps at subtree minimum sizes, and retains proportions through canvas
resize and reconnect. Direction refers to divider movement, so right/down can
shrink the focused pane when it is the last child of its split. Command-palette
actions provide the same four resize directions. Tmux-style windows within a
session remain deferred.


## Local terminal persistence

The desktop saves each opened pane under `~/.tokn/ctl/ctmux/desktop/sessions`,
including background tabs and interactive task terminals. The Rust client
batches output writes and serializes access with a cross-process lock.

- `current.json` records the latest screen, dimensions, parser state, sequence
  and committed file ranges. Readers ignore uncommitted bytes.
- `rows-*.jsonl` stores the bounded scrollback with styles and wrapping.
- `history-*.jsonl` stores the recent lines from a checkpoint and subsequent
  output while requested history is in flight. Older `history.jsonl` records
  remain readable.

Opening a saved pane shows its local preview while the desktop requests a
fresh checkpoint. The preview includes at most 64 logical lines or 16 KiB
of scrollback, whichever comes first. If the daemon is offline, scrolling
near the top, searching or selecting all loads the remaining local history
for that checkpoint. A deferred read does not indicate a history gap.

With `ctmux` 1.5.36 or later the desktop keeps four screens or 256 rows of
scrollback in a live xterm pane, whichever is larger, up to the daemon's
limit. Scrolling near the top requests a larger window. Find and Select All
request all available rows. While you review output, the pane keeps room
for incoming rows. After you return to the bottom and finish searching or
selecting, the next write restores the live budget. Older daemons keep the
full buffer. See [desktop scrollback performance](xterm-scrollback.md).

During synchronization, the desktop keeps the previous
verified row file for the same pane and history generation. If the app exits,
the next launch can still show those rows with the latest screen. The short
checkpoint preview may overlap the saved rows, so only output received after
the checkpoint is appended to that view. The history stays marked incomplete.

The client can read a verified suffix from a deeper local file. If the
same checkpoint and history generation return, a shallow transfer can keep
a deeper valid projection. A local archive fallback flags incomplete
coverage if older rows were deferred. A live daemon archive still uses
its own history independently of viewer demand.

An exact match can reuse the saved rows immediately. Otherwise the client
checks the incoming history, replays intervening output and verifies the
resulting screen and sequence. It syncs the new file, atomically replaces
`current.json` and then removes obsolete files. An explicit clear, empty
history, generation change or session rewind invalidates the old preview.
Configured disk limits still apply during the transfer.

Closing the app leaves live caches on disk. When saving an archive, the
desktop prefers a daemon snapshot and can fall back to the local cache.
Read-only archives are stored separately and loaded in pages.
