# Daemon hotreload investigation

Local ctmuxd supports executable replacement on macOS, Linux and Windows.
Unix keeps the daemon PID. Windows transfers control to a new daemon PID
while a small console host keeps the original pseudoconsoles alive.
This document records the command, the implementation boundaries, and the
experiments behind [Proposal 0018](proposals/0018-daemon-hotreload.md).

## Reload a running ctmuxd

Run `ctlup hotreload ctmuxd` to activate the ctmuxd executable from the
selected installed runtime. The command uses the default local ctmux endpoint.
On Windows, use `ctlup hotreload ctmuxd --local-wsl` for the independent
Local WSL endpoint. Use `--socket PATH` for a custom socket or pipe and add
`--json` for a machine-readable receipt. The running daemon and the selected
replacement must both support hotreload.

The command verifies the selected executable against its installed manifest
and pins the running daemon's PID, instance ID, and generation. On successful
activation the replacement reports the same instance ID, the next generation,
and the verified build and digest for the reload ID. On Windows the receipt
also links the old PID to the new one. PTYs, shell
processes, panes, and logical attachments survive. Client transports reconnect
using their attachment tokens and applied output cursors.

If native work cannot finish within the preparation deadline, ctmuxd reopens
admission before closing client transports. A later failure that returns to the
old image resumes its workers and admits client reconnects. Hotreload reports
failures through the control endpoint. Cooperative restart remains a separate
operation.

Hotreload preserves floating and detached panes. While a pane is pending
[undo](ctmux-protocol.md#pane-placement-and-undo-in-1532), hotreload reports
busy. Restoring the pane or letting the 60-second window expire resolves
this condition. A cold or cooperative restart ends the undo window. The
workspace omits closed panes and the daemon keeps tickets only in memory.

## Windows console ownership

On first pane creation for an endpoint, `ctmuxd.exe` launches a private
`--internal-pty-host` process from its own installation. The host owns each
`HPCON` for its lifetime. It holds the original input, output and process
handles. The daemon reads, writes and waits on its own
[duplicated handles](https://learn.microsoft.com/en-us/windows/win32/api/handleapi/nf-handleapi-duplicatehandle).
The host never reads or forwards terminal traffic. It has no public endpoint,
session registry, terminal parser, history or attachment state.

The private host protocol starts at version 1. Its anonymous control pipes
carry a version handshake, create, resize and close. Create carries resolved
launch settings and returns a slot with handle references. A successor can
duplicate these resources without sending another create request. The host
keeps its installation leased until the last controller closes the request
pipe. Updating host code therefore takes effect on the next fresh endpoint
start. A daemon started before host support cannot transfer its existing
consoles. Let those sessions end before switching that endpoint to this model.

Windows hotreload requires `ctmux_control` 1.2.5 (build 5) on both daemons.

1. The current daemon verifies the selected executable, retains the installation
   and pauses admission. It drains active mutations and disconnects clients.
2. It interrupts blocked reads and waits for committed output boundaries.
   Child exit processing and writes are fenced while it captures the registry,
   compact terminal state, attachment leases and reconnect deadlines. A WSL
   pane keeps the same working-directory observer through a duplicated file.
3. The replacement validates the private checkpoint and duplicates host
   control, terminal and process handles. It stages readers and waiters
   without consuming output or sending terminal input. Input and output
   stay in the kernel pipes during the pause, subject to normal backpressure.
4. The replacement creates additional [owner-only pipe instances](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)
   on its own runtime. The old daemon retains both original listeners, so
   other launchers cannot take either name. A failed stage or bind disposes
   of the candidate and resumes the old owner with its original listeners.
5. After the candidate confirms both binds, the old process sends one commit
   byte and exits. Only then can the replacement start terminal I/O and
   accept clients. A post-commit failure cannot roll back to a second reader.

Run `cargo test -p ctmuxd --test windows_hotreload` on Windows to exercise
rollback, two reloads, older client negotiation, a second shell and host
shutdown. The test uses a private workspace and a Windows Job Object.
Add `-- --wsl` to use a default WSL distribution with `/bin/sh` and verify
working-directory changes. On test volumes without SQLite file locking,
pass `--no-workspace` after the `--` separator to test the in-memory path.

Applications embedding `ctmuxd::run` keep their consoles in-process on
Windows and advertise hotreload as unavailable. This keeps the daemon from
relaunching or replacing an embedding application.

## Recover sessions on startup

Ctmuxd saves open workspaces during normal use. On a cold start after a daemon
restart, a crash, or a machine reboot, it restores the workspace before serving
client requests. Each endpoint has a private `<key>.history` directory under
`ctmux/workspaces` in the persistent ctl data directory. On first startup,
ctmuxd migrates any old inline workspace into the new history store.

Recovery retains session and pane IDs, names, split layouts, floating bounds
and stacking order, detached members, last known working directories, and
bounded styled scrollback. A session with only detached panes can be opened
and docked after recovery. Each pane starts a fresh
shell and marks the restored history. A visible managed task returns as an
ordinary pane with a stopped-task notice. Its original command needs an explicit
rerun from the task interface. A missing working directory uses the default
directory and displays a notice. Attachments to restored panes start with a
fresh terminal checkpoint.

The daemon batches writes while output changes and commits explicit closures
before acknowledging them. A crash or power loss can lose output since the most
recent saved checkpoint. A cooperative restart commits the current workspace
before stopping the old processes. A clean termination signal also flushes
pending changes before exiting.

`journal.sqlite3` commits workspace metadata and pending terminal history
updates together. The application journal tracks each pane's generation and
row position, so overlapping writes retain each committed row once. The
daemon periodically appends committed rows and updated visible history to
bounded JSONL segments. Archived sessions use a compact `.jsonl.zst` file that
contains the pane layout and final styled lines, including the visible tail.
Archived sessions open in the read-only viewer. Retention limits are reported
as a history gap when older output has been discarded.

If a verified hotreload fails and the original daemon confirms that it can
recover, interactive ctlup can offer a restart. The user must type confirmation
before the original daemon stops its jobs. Noninteractive and JSON invocations
report the hotreload failure.

## Large pane checkpoints

The legacy handoff limits each serialized pane to 64 MiB and the entire
checkpoint to 256 MiB. These bounds limit temporary file and memory use during
staging and restore. The legacy JSON includes an object for every retained
emulator cell, so a pane with ordinary dimensions and several thousand rows
of scrollback can reach the encoded size limit.

When the verified replacement supports the compact private handoff, the
running daemon writes length-framed pane sections. Terminal grids use ASCII
records and literal UTF-8 text. A style applies until the next change. Long
runs of blanks are stored as counts, and trailing default blanks are implicit
in the row width. Styled blanks and wide characters retain their original
appearance and occupancy. Retained history text, checkpoint payloads, and
PTY journal bytes are framed separately from the JSON metadata. The reader
bounds each section before allocation and restores one pane at a time. The
running daemon verifies the terminal and descriptor state before exec.

The replacement can read either private format. For a replacement with only
legacy support, the running daemon stages the legacy format. A daemon running
the legacy writer still applies its original limits when handing off to a
newer executable.

## Agreed behavior

The user allows a brief automatic reconnect between clients and the daemon.
SSH transports, VPN tunnels, existing TCP forwarding streams, PTYs, and shell
processes must remain alive. An old daemon retained as a resource worker does
not satisfy hotreload. Fresh Touch ID on the next protected credential use is
allowed after replacement; hotreload itself must not request credentials.
The user accepts the same daemon PID when the entire old program image is replaced.

The preferred Unix investigation is `exec` with complete runtime export/import.
Exec retains PID and child relationships but replaces the executable image,
threads, and userspace state. It preserves only descriptors not marked
close-on-exec. This does not create a new kernel process/PID. These properties
are documented by [Apple execve](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/execve.2.html)
and [Linux execve](https://www.man7.org/linux/man-pages/man2/execve.2.html).

## Current implementation evidence

| Resource | Current owner or behavior | Required preservation |
| --- | --- | --- |
| Private SSH transport | External OpenSSH master; stable target-derived mux path and ctld-held local mux-client lease | Same master, lease FD, mux socket identity, endpoint policy, and connection correlation |
| Shared SSH master | External master plus optional ctld-held anchor pipe | Preserve anchor FD and lifetime semantics |
| VPN tunnel and SOCKS sessions | Shared Docker/Podman container with renewed interest | Same immutable container ID and uninterrupted acknowledged heartbeat interest |
| Private and shared Unix TCP forwards | Ctld TCP listeners, OpenSSH mux channels, pipes and async copy tasks | Preserve definitions, last use, listener and channel descriptors, buffered bytes, offsets and half-close state |
| Proxy routes | Separate long-lived processes running ctld code | Coordinated helper exec; unsupported old helpers cause refusal |
| Native authorization | Ctld-owned Objective-C LAContext | Do not pretend it survived; require fresh authorization for later protected reads |
| Terminal work | Ctmuxd-owned PTY/ConPTY, shell child, reader and waiter | Original PTY, child identity and correct exit observation |
| Terminal runtime | In-memory AVT state, history/journal, registry, leases and timers | Complete versioned export/import, not a displayed-screen checkpoint |
| Client IPC/attachments | Daemon request and attachment tasks | Automatic reconnection with safe transport supersession |

Ctld's [shutdown path](../ctl/daemon/src/lib.rs) aborts request tasks, cancels
forwards, shuts down VPN renewal and shared relays, and drops anchors/listeners.
The existing [ctld lifecycle](../ctl/daemon/src/lifecycle.rs) transfers a restart
request to this destructive owner loop. Private master startup uses
`ssh -f -M -N` and `ControlPersist=300`. A committed private master retains one
local mux-client lease; this suspends idle expiry without opening a remote
session. The lease must survive exec and retain the same socket identity;
dropping it restores the finite orphan timeout. [Shared anchors](../ctl/daemon/src/ssh_config_master.rs)
hold a remote `cat` channel open. Closing an anchor changes lifetime policy even
when other channels temporarily keep the master alive.

VPN [renewal](../ctl/daemon/src/vpn_container.rs) runs every two seconds; current
[heartbeat](../ctl/daemon/assets/vpn/heartbeat.sh) expiry defaults to 15 seconds.
The [watchdog](../ctl/daemon/assets/vpn/watchdog.sh) terminates tunnel/SOCKS when
all interests expire. Passive listing is not adoption and does not renew interest.
Import must resume the same container, without settings/secret replay or an
engine restart. A proven cutover deadline or temporary renewal by the verified
new-code updater is needed; an assumed 15-second startup margin is insufficient.

Ctmuxd's [cooperative restart](../ctmux/daemon/src/server.rs) calls `kill()` on
every terminal and clears managed-task associations. Its [session runtime](../ctmux/daemon/src/session.rs)
owns the reader and waiter threads, direct I/O handles, terminal state and
attachments. Windows delegates pseudoconsole ownership to the private host.

## Why descriptor handoff alone is insufficient

Descriptors preserve kernel resources, not Tokio futures or bytes already read
into userspace. [TCP relays](../ctl/daemon/src/shared_forwarding.rs)
currently use opaque `tokio::io::copy` futures. Replace them with explicit,
checkpointable directional buffers, write offsets, and half-close state before
attempting reload with active streams.

The PTY reader can consume bytes into a thread-local buffer before appending them
to the terminal journal. It must acknowledge quiescence only after those bytes
are committed. A waiter can reap a child before publishing its exit status;
that transition must likewise be committed before export.

The Unix daemon uses an owned-descriptor adapter to support master inheritance.
It uses `portable-pty` for shell launch and manages its own writer because the
`portable-pty` Unix writer injects newline and VEOF on drop.

Passing FDs to a different PID does not transfer parenthood. A new daemon cannot
portably reap the predecessor's shell children with `waitpid`; retaining the old
reaper would violate the selected requirement. [Apple wait](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/wait.2.html)
documents child ownership, and [Linux SCM_RIGHTS](https://kernel.googlesource.com/pub/scm/docs/man-pages/man-pages/+/cd95675fc3e38b6175ecd568cca4c4694d3db76d/man7/unix.7)
transfers references to open file descriptions, not process parenthood.

## Clean implementation boundaries

Runtime restoration separates terminal state, native resource ownership, and
the workers that use them. Ctmuxd follows these boundaries for terminal state,
PTYs and children. A future ctld implementation needs the same separation for
connection policy, external resources, and in-progress relay work.

| Boundary | Owns | Responsibility |
| --- | --- | --- |
| Semantic runtime state | Terminal parser/buffers, registries, histories, policies, logical identities and deadlines | Each component exports/imports its own complete, versioned state and validates it |
| Native resource adapter | PTYs, child identity, listeners, sockets, pipes, FIFOs and descriptor ownership | Quiesce at acknowledged boundaries, prepare inheritance and adopt resources exactly once |
| Reload coordinator and bootstrap | Candidate verification, admission gate, preparation generation and activation outcome | Orchestrate export/exec/restore before normal startup, without domain-specific mutation replay |

AVT owns its state format; the session manager owns its registry/attachment format;
relay actors own their buffer/half-close format. A top-level manifest composes
these exports and native descriptor roles. It does not serialize arbitrary Rust
memory, mutexes, futures, or public client DTOs. Keep native ownership operations
in an audited adapter rather than exposing raw descriptors to domain commands.

The coordinator uses a single admission/quiescence boundary. Creation, rename,
split and other ordinary operations should not each learn a second hotreload
execution path. New workers are rebuilt around imported semantic state; no old
thread or task implementation is retained.

Complete snapshots are substantial work even with this separation. Compatibility
tests must cover each component's future behavior, so a parser or lease change
cannot quietly make an older checkpoint incomplete. The first implementation
gate stays a small isolated PTY replacement proof; a passing proof establishes
the OS/adapter boundary, not complete daemon support.

## Complete checkpoint requirements

For ctld, preserve endpoint mappings and socket identities, correlations,
ownership policy, private mux-client leases, shared anchors, forwarding definitions and active relay
buffers, child identity, VPN descriptors/interests, and target pause/manual
disconnect/authentication-required state and generations. Quiesce resource-bearing
operations at an exportable boundary; finish or refuse protected credential reads,
credential mutations, per-attempt authentication work, and unsupported master/proxy
startup states. Neither interactive prompts nor noninteractive native operations
may be partially checkpointed or aborted as an export shortcut.

Native [AuthenticationContext](../ctl/keychain-client/src/native.rs) contains a
retained LAContext; its destructor invalidates it. Apple documents reuse without
another prompt when a [previously authenticated context](https://developer.apple.com/documentation/security/ksecuseauthenticationcontext)
is supplied.
Application scope IDs, timestamps, a preserved PID, and device-unlock reuse
duration do not reconstruct this object. After exec, invalidate the corresponding
approval records and rebuild watches. Preserve live connections, but let a later
protected read report authentication-required through the normal explicit flow.
Do not serialize plaintext credentials as a shortcut. Sleep/lock, credential
revision, trust/configuration changes and manual disconnect still apply.

For ctmuxd, export:

- Original root/session/view/terminal IDs, names, creation times, layout,
  geometry and revisions, automatic-name allocation, and task/run associations.
  Preserve SessionManagerInner's logical instance ID, which managed-task mutations
  pin, separately from the executable generation.
- Both complete AVT buffers and scrollback, wrapped rows, cell attributes and
  occupancy, active buffer, cursor/saved contexts, tabs, charsets, margins,
  modes, parser state and reflow/scrollback configuration.
- Partial UTF-8 input, input-mode/control parser fragments, alternate-screen
  observers, physical/logical history and generations, output journal/chunks,
  raw sequence offsets, and geometry checkpoints at their exact boundaries.
- Logical attachment identities/tokens/generations, input and layout leases,
  disconnection/expiry deadlines, lifecycle/exit status and child birth identity.
- Shell state/revisions, reporter FIFO descriptors/path and notification state.

AVT [dump_buffer](../ctmux/avt/src/terminal.rs) iterates the visible buffer view,
not complete scrollback; inactive alternate-buffer content is not fully dumped.
The dedicated [AVT runtime checkpoint](../ctmux/avt/README.md#runtime-checkpoints)
preserves both buffers, history, and parser state. The daemon checkpoint combines
it with the decoder's partial UTF-8 input, physical and logical history,
journal, session registry, attachments, and shell reporter state.

Rebuild mutexes, channels, notification caches and the Tokio runtime from semantic
state. Do not try to serialize their old task identities. Re-register inherited
handles with the new event loop and restore close-on-exec before launching children.
Bootstrap must also restore the intended signal mask/dispositions, including child
exit handling: exec resets caught handlers but can preserve ignored/blocked signals.

## Ownership and activation

Use a stable logical owner identity, separate executable generation, unique
reload ID, pinned verified executable/build, and explicit state-schema negotiation.
Status must identify the actual active build even when its PID is unchanged.
Preserve per-connection correlation IDs; a reload ID identifies the update
transaction and is not a new connection correlation.

The present [startup lock](../ctl/ipc/src/daemon_startup.rs) is released when
startup is ready, so it is not a daemon lifetime fence. Ctld's SocketGuard
unconditionally unlinks the pathname on drop. Introduce lifetime ownership and
generation/inode-aware endpoint cleanup before a reload path can safely coexist
with launchers and stale cleanup. Inherit the live listeners and lock; do not
unlink/rebind a live endpoint as a shortcut.

```mermaid
flowchart LR
  A[Serving old image] --> B[Verify candidate and resources]
  B --> C[Quiesce and export state]
  C --> D[Exec verified new image]
  D --> E[Import and resume resources]
  E --> F[Report new build; clients reattach]
  B -->|Refused| A
  C -->|Abort or exec returns error| A
```

The staged operation should:

1. Observe the existing owner without starting one; verify replacement integrity,
   signing, named contracts, checkpoint compatibility and every active resource.
2. Establish a bounded preparation plan tied to owner/build/generation. Freeze
   mutations and park all readers/writers/waiters at acknowledged boundaries.
3. Export bounded state through private, nonpersistent descriptors and an explicit
   FD-role manifest. Tokens and relay buffers are sensitive even without passwords.
4. Establish safe VPN heartbeat coverage. Retain listeners, anchors, PTYs, pipes,
   resource sockets and lifetime lock through the exec boundary. No unrelated
   descriptor or secret belongs in the inheritance set.
5. Exec without ordinary shutdown, killing children, EOF injection, or socket/FIFO
   cleanup. Bootstrap the replacement before normal bind/setsid/new-registry paths.
6. Validate and import all resources, restore descriptor flags, start exactly one
   reader/writer/waiter per resource, resume renewal, then accept clients.
7. Verify actual new executable/build and reload ID. Client transports may reconnect;
   replay uses client-applied output cursors, never input or uncertain mutations.

Complete ctld activation must inventory old `--proxy-route` code images too.
Each helper needs the same buffered-stream safety and supported exec path.
The inventory must be authoritative and scoped to the selected logical broker
and endpoint, using private helper registration/control established at creation.
Current helpers have no such contract; process-name/path scans cannot prove
complete takeover, and untracked legacy active helpers make preparation unsupported.
Multi-process preparation must detect unsupported helpers before activation;
partial activation must report each resource's build/generation explicitly, not
be called successful hotreload or complete rollback. An already-replaced helper
cannot be atomically reverted by restoring only the broker.

The ctmuxd lifecycle client exposes `inspect_hotreload`, `prepare_hotreload`,
and `PreparedHotreload::activate`. Preparation owns an expiring stream to the
running daemon. Activation sends the request once and verifies the outcome on
a new connection using the reload ID. A missing acknowledgement triggers status
inspection. Future ctld and remote adapters have their own control contracts.

## Failure boundaries

Before exec, candidate or export failures leave the old owner available. If exec
returns an error, restore flags and unpark existing tasks without recreating work.

After successful exec, the old userspace image no longer exists. An import failure
may deliberately exec back to the previous verified binary while all descriptors
and compatible rollback state are intact. This needs a minimal bootstrap that
cannot run destructive guards before validation. It is not arbitrary-crash
rollback: a fatal replacement crash can close the last PTY/socket owner and lose
live work. A checkpoint file cannot keep those resources alive. The selected
no-old-worker requirement rules out promising a retained owner's safety net.
Linux also documents rare exec failures after the old image has been torn down;
the kernel can terminate the process before replacement bootstrap. Those are
not returned exec errors and belong to the same unrecoverable boundary. See
[Linux execve notes](https://www.man7.org/linux/man-pages/man2/execve.2.html).

No timeout, unsupported state, lost acknowledgment or incompatible binary may
silently fall back to cold restart. Inspect uncertain results by reload ID and
active executable generation. Legacy current owners lack export/exec cooperation;
their first transition requires an explicitly chosen bootstrap restart or refusal.

## Platform boundary

macOS/Linux exec is the first feasibility target. New macOS code must satisfy
the normal [Keychain signing/access rules](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains);
keeping the PID is not an entitlement bypass.

Windows uses [a separate console host](#windows-console-ownership).
`HPCON` stays in the creating process. Only the daemon is replaced during a
reload. [ClosePseudoConsole](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)
can terminate attached applications, so a staged replacement may release its
duplicates but cannot close a console before commit.

## Proof gates and implementation order

### Implemented isolated experiment

The [A/B examples](../ctmux/daemon/examples/README.md) and
[integration tests](../ctmux/daemon/tests/exec_hotreload.rs) implement the first
OS-boundary experiment. They create a private PTY and controlled shell, replace
two distinct executable images in place, export a consumed partial record, and
resume the original stream and shell. Actual executable fingerprints, shell
PID/birth identity/parent/TTY, shell-owned counter, stable synthetic IDs, exact
history and inherited-descriptor counts are verified. The updated image reaps
the original child with exit code 37.

The tests exercise two and six replacements, plus a returned exec error followed
by successful live-shell I/O and later replacement. The initial OS proof passed on
aarch64 macOS and in a fresh aarch64 Linux musl container, using Rust 1.99.0.
The Linux run used a cached Alpine image with networking disabled, offline
dependencies, read-only repository/registry mounts and temporary build output.
Clean default Cargo test selection also built the example executables correctly.
Complete daemon state and multithreaded quiescence remain future work.
No live ctld/ctmuxd was touched.

The experiment uses standard descriptors 0/1 as PTY carriers to stay within safe
Rust APIs. This is an isolated proof technique, not the production resource API.
Its argument checkpoint contains synthetic data only; production must use a
private bounded state transport and a typed inherited-resource manifest.

### Implemented emulator and observer export gate

AVT now owns opaque, serde-compatible `VtState` and standalone `ParserState`
checkpoints. Version 1 covers both buffers and scrollback, cell occupancy and
attributes, wrap links, active and saved cursor contexts, charsets, tabs,
terminal modes and margins, dirty lines, resize policy, deferred history cleanup,
and unfinished control parser state. Import validates the version and invariants
before constructing a mutable emulator. `StateLimits` bounds dimensions,
aggregate lines/cells, and scrollback capacity; callers must additionally bound
encoded input before deserialization, which can allocate first.

The [13 AVT state tests](../ctmux/avt/tests/runtime_state.rs) cover uninterrupted
processing compared with prefix → serialized export/import → suffix processing.
Coverage includes all parser states and split CSI/OSC/DCS controls,
both active and inactive buffers, saved state, mode-dependent behavior,
resize/reflow, and pending scrollback cleanup. Invalid imports and configurable
limits are checked separately from valid continuation.

[Ctmux-core observer exports](../ctmux/core/README.md#terminal-observer-checkpoints)
preserve input modes and alternate-screen tracking, including their own pending
control prefixes. `TerminalInputModesState` and `AlternateScreenState` each have
independent representation version 1. Ctmuxd uses the shared alternate-screen
observer without changing its client protocol.

The A/B proof composes these exports with the byte decoder's pending UTF-8 state
in private proof schema 2. Exec boundaries alternate between an unfinished CSI
parameter sequence and an incomplete UTF-8 character. An uninterrupted replay of
the consumed raw output provides a reference for imported emulator/observer state
and continued processing. This exercises state transfer through actual program
image replacement while the original shell remains alive; it does not export a
production session manager or replace multithreaded reader/waiter quiescence.

The composed proof passes on aarch64 macOS and Linux musl, including six image
replacements and returned-exec recovery. AVT/core tests, the daemon observer
regressions, strict workspace Clippy, and formatting checks also pass. The test
driver allows 60 seconds for a whole actor run to accommodate debug image hashing
and snapshots on virtualized Linux; individual actor I/O deadlines remain five
seconds. These tests remain isolated from production daemons and connections.

### Implemented single-terminal runtime checkpoint

Ctmuxd can encode and restore the private state of one terminal at a committed
output boundary. The checkpoint includes the emulator, terminal observers,
incomplete UTF-8, the retained raw journal and its absolute cursor, physical
scrollback and logical history, both frozen delivery checkpoints, and the latest
shell metadata. Restore validates the encoded size, emulator and journal limits,
and the sequence boundaries used by clients. The tests compare restored state
with uninterrupted processing through journal eviction, incomplete controls,
and deferred primary-history clearing during alternate-screen resize.

The bytes can contain terminal output and unredacted shell metadata. A future
handoff coordinator must protect the private transport that carries them and
wait for the PTY reader to commit all bytes already read before exporting.

### Implemented Unix PTY worker handoff

The Unix daemon still uses portable-pty to launch the shell with its controlling
terminal. Its own master descriptors handle I/O and resizing. The reader sleeps
in `poll` while idle and acknowledges a pause after committing any read already
in progress. The waiter observes child exit without consuming it, then passes
the same pause barrier before reaping. A successful pause leaves pending output
and any unconsumed exit status with the kernel. Dropping the pause resumes the
original workers.

An isolated same-PID exec test uses these daemon workers and a real terminal
checkpoint. It leaves part of a UTF-8 character and numbered output queued in
the original PTY, restores the backscroll and parser state, and verifies replay,
input, resize, and the exit code from the original shell. The fixture claims one
master descriptor at startup and marks its copies close-on-exec. A failed exec
test verifies the original workers resume and drain the same queued bytes.
Both tests pass on aarch64 macOS and Linux.

### Multi-pane daemon exec fixture

The fixture runs the ordinary ctmuxd accept loop with the data and control
listeners. It creates and splits a session over IPC, closes existing client
transports at the cut, then starts the replacement on the same listening
descriptors. Both pane clients reconnect with their original tokens and
applied output cursors. The fixture verifies stable view and daemon identities,
shell and job identities, retained leases, exact replay, and a PTY size set by
the shell. It passes on aarch64 macOS and Linux.

The private manager checkpoint stores view topology, terminal checkpoints,
managed run associations and completed outcomes, and suspended attachments.
Reconnect deadlines use the same host's monotonic clock, so time spent in exec
counts toward grace. Shell reporter handoff keeps the original FIFO, partial
record, and pending report so the original shell hooks can continue writing.

The production coordinator closes mutation admission and waits for already
admitted native work before going further. Each permit stays with its native
operation if the connection or asynchronous joiner goes away. When admission
drains, ctmuxd suspends attachments through ordinary transport teardown and
parks workers before exporting state and enabling descriptor inheritance.

### Isolated proof and remaining coverage

The isolated Unix PTY proof established the following sequence.

1. Executable A owns one PTY and child with numbered output and nonce input.
2. Quiesce at a committed boundary and exec distinguishable executable B.
3. B adopts the same PTY/child, reports its own build with the same daemon PID,
   continues output/input, and reaps the original child with its actual exit code.
4. Repeat reload, test child exit around the boundary, failed exec and incompatible
   imports; verify no descriptor leaks, duplicate readers, respawn, or EOF injection.
5. Run the proof on both macOS and Linux before integrating a daemon command.

The inherited-FD/child adapter is a safety boundary. Startup must only claim
descriptors from a verified handoff and check their correspondence with the
saved state before starting workers.

Ctld still needs checkpointable forwarding and helper streams, VPN interest
adoption, unchanged master identity, credential policy, and actual broker and
helper image replacement before advertising hotreload.

Final tests must cover continuous output, partial writes, partial UTF-8/CSI/OSC/DCS,
alternate-screen transitions, wrapped history, resize boundaries, multiple viewers,
lease contention, managed tasks, child exit, sleeping clients, stale generations,
concurrent reloads, mismatched descriptors/state, interrupted acknowledgments,
pre-exec abort, safe exec-back and repeated update. A screen that looks the same
or an installed new binary alone does not demonstrate hotreload.

The local `ctmux_control` contract advances to `1.1.2` (build 2) for hotreload
inspection and activation, retaining `1.0.1` (build 1). The `ctmux` data contract
and the ctld contracts are unchanged. The private checkpoint schema has its
own version.
See [protocol versioning](protocol-versioning.md#ctmuxd-hotreload).
