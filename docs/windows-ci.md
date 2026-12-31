# Windows support and CI

Windows client support and Windows SSH target support are separate: the client
platform determines local IPC and process handling; `--remote-platform windows`
selects the command understood by a Windows SSH server. The default remote
platform is Unix, even when the client runs on Windows.

## Supported paths

| Path | Windows behavior | Native CI coverage |
| --- | --- | --- |
| Local `ctl exec` | Runs a program with inherited streams and preserves its exit status | Binary stdin/stdout/stderr and nonzero exit status |
| `ctl ssh` / `ctl scp` | Uses system OpenSSH and its configuration | Real `ssh -G` checks alias settings and explicit overrides |
| Remote `ctl exec` | Uses system SSH; `--remote-platform windows` selects cmd.exe command construction | Authenticated loopback stdin/stdout/stderr and exit status |
| Local `ctl ctmux` / `ctmux` | Named-pipe transport and ConPTY sessions | Auto-start, attachment, reconnect, resize, final output and exit status |
| Windows shell profiles | Command Prompt by default, Windows PowerShell, pwsh, WSL and MinGW Bash | The terminal fixture starts each profile. WSL requires `-IncludeWsl` |
| Built-in `local-wsl` | A separate Windows terminal daemon launches the default WSL distribution | Host enumeration, plus session isolation and Linux splits with `-IncludeWsl` |
| Local `ctl task` | Named-pipe transport, background Job Objects and managed ConPTY tasks | Auto-start, lifecycle, logs, recovery and descendant cleanup |
| Local `ctld` | Owner-only named pipe, daemon lifecycle and available local VPN services | Detached startup, status without a container engine, cooperative restart/stop and pipe reuse |
| Local desktop app and `ctlup install app` | Portable per-user x64 and ARM64 installs, with bundled native daemons | Native build, ZIP validation, install, and repair in disposable homes |
| Local SSH forwards | ctld owns loopback listeners and native OpenSSH connections | Authenticated binary transfers, configuration aliases and proxies, enable/update/disable, failure isolation and owner cleanup |
| Remote ctmux | `ctl-agent.exe connect` routes to `ctmuxd.exe` | Authenticated loopback auto-start, reconnect and both destination selectors |
| Remote tasks | `ctl-agent.exe connect --service task` routes to `ctl-taskd.exe` | Authenticated loopback lifecycle, log streams, working directory and persistence across channels |

`--host` / `-H` selects a saved ctl host by name or ID. `--destination` selects an
IP address, DNS name or OpenSSH `Host` alias directly without reading or changing
the ctl catalog. Both retain OpenSSH configuration; when an alias is selected, an
explicit hostname override changes `HostName` while retaining the alias's
identity, user, port and proxy settings.
The Windows SSH fixture covers saved hosts, temporary aliases, colliding names,
and a corrupt catalog. A missing saved `--host` is rejected before SSH starts.

Windows clients use direct SSH for remote connections. `ctld` runs as a local
owner on Windows and serves daemon lifecycle and local VPN operations as their
dependencies permit. Local forwarding uses ctld-owned listeners and native SSH
streams. OpenSSH control-master connection management and remote-listener
discovery return an explicit platform diagnostic; ordinary direct SSH commands
remain available. macOS Keychain operations remain macOS-only.
The desktop backend and `ctld` participate in the whole-workspace Windows checks.

## Native CI gate

The [CI workflow](../.github/workflows/ci.yml) runs the same whole-workspace Rust
checks on native platforms through the shared
[check entry point](../scripts/ci/check.mts):

```sh
node scripts/ci/check.mts quality
node scripts/ci/check.mts rust
```

The quality command checks workspace formatting and runs Clippy over every
workspace target with warnings denied on Linux and Windows. The test command
links and executes workspace tests on Linux, macOS and `windows-2025`, collecting
failures across all test binaries. Windows uses the MSVC Rust toolchain and Node
24. New workspace crates enter these checks automatically; there is no package
allowlist or separate Windows test command.

Native dependencies and adapters are gated at their actual platform boundary.
The macOS Keychain framework and notification adapter remain macOS-only, while
its session revocation/resume state machine runs in the shared test suite.
Shell/FIFO and Unix socket tests stay Unix-only; Windows runs its native named
pipe, Job Object and ConPTY integration tests alongside the shared suites.
Compilation alone does not establish runtime support, and WSL does not exercise
these Windows paths.

A separate Windows job builds executables and runs
[ctld lifecycle](../scripts/ci/windows-ctld.ps1),
[task](../scripts/ci/windows-tasks.ps1),
[terminal](../scripts/ci/windows-ctmux.ps1) and
authenticated [SSH](../scripts/ci/windows-ssh.ps1) fixtures using PowerShell.
The SSH test requiring server setup is explicitly invoked with `--ignored` by
its fixture, rather than counted as covered by ordinary `cargo test`.

## Native desktop packaging and installation

The desktop installation matrix runs on native `windows-2025` x64 and
`windows-11-arm` ARM64 runners. The ARM64 runner is a
[GitHub-hosted Windows runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners),
so the ARM64 binary and installation fixture execute on ARM64 rather than relying
on a cross-build result.

[windows-app.ps1](../scripts/ci/windows-app.ps1) invokes an explicitly ignored
Rust integration fixture that supplies a disposable home to the updater. The
ordinary CI job exercises the development app installation used by
`ctlup dev --app` and checks that repair preserves the pinned checkout. The
script also runs native activation, storage, and Job Object build-cancellation
tests before the ignored fixture. It leaves `HOME`, `USERPROFILE`, the active app and normal daemon
owners untouched. To run the fixture locally after installing frontend dependencies:

```powershell
./scripts/ci/windows-app.ps1 -Target x86_64-pc-windows-msvc
# On native Windows ARM64:
./scripts/ci/windows-app.ps1 -Target aarch64-pc-windows-msvc
```

The [bundle workflow](../.github/workflows/bundles.yml) builds release executables
for both architectures and assembles `ctmux-<bundle>-<target>.zip`. The archive has
one `ctmux` directory containing `ctmux-app.exe`, `ctld.exe`, `ctmuxd.exe`,
`ctl-taskd.exe`, resources and a `portable.json` file inventory. The packaging
validator checks native PE architecture and file hashes. CI then supplies the
exact ZIP to the updater's install/update/repair fixture, avoiding a second desktop
build:

```powershell
./scripts/ci/windows-app.ps1 -Target x86_64-pc-windows-msvc -Archive path/to/ctmux-bundle-x86_64-pc-windows-msvc.zip
```

The same artifact includes the architecture's standalone `ctlup-<bundle>-<target>.exe`,
checksum and source-bound updater metadata. Release attachment validates both the
portable package and matching updater before advertising that desktop target.
Open the installed GUI through `<home>/.tokn/ctl/apps/ctmux.lnk`. The shortcut
opens the verified app payload under `~/.tokn/ctl/ctlup/store/desktop/` directly.
The updater selects the new payload for future launches and keeps builds in use
by existing processes. The fixture deletes the selected payload and checks that
`ctlup update app` restores it from the cached archive. See the
[desktop install guide](component-updates.md#install-or-update-the-desktop-app).

The script reports whether the WebView2 Evergreen Runtime is installed, using
Microsoft's documented
[runtime detection locations](https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution).
A missing runtime is a GUI launch prerequisite diagnostic; the fixture validates
installation without opening a GUI or installing system software. It does not
establish interactive rendering, keyboard or accessibility behavior.

## Windows background commands

Use the constructors in `ctl_core::process` for unattended console programs.
For commands that support interactive and batch modes, apply
`configure_background` only on the unattended path. Redirecting standard I/O
or setting OpenSSH batch mode alone can still cause Windows Terminal to open.
Use `spawn_background_job` for owned process trees so the Job Object wrapper
preserves the console policy during suspended startup. User shells run in
ConPTY, interactive CLI commands inherit their terminal, and service owners
use their dedicated detached startup paths.

## Windows local ctld owner

`ctld` listens on a local, owner-only named pipe derived from its runtime
namespace, and supports explicit `--socket` pipe names. Its lifecycle endpoint
supports inspection, cooperative restart and confirmed stop. Windows removes the endpoint when
handles close; startup uses an exclusive first pipe instance rather than
filesystem socket cleanup.

Optional local VPN dependencies are discovered when needed. Missing container
engines produce discovery diagnostics without preventing daemon startup or
status requests. The native daemon suite starts `ctld.exe` detached with an empty
program search path, checks repeated VPN status requests and platform-specific
SSH diagnostics, then restarts the owner and reuses its pipe name. Actual VPN
connectivity still requires a supported container engine and configuration.
A separate CLI smoke fixture verifies passive status/list operations, a restart
dry run, owner replacement through `ctl components restart ctld`, VPN
status after reconnecting to the successor, and graceful, idempotent
`ctl components stop ctld`. Native tests also check abandoned and expired stop
confirmations. The fixture isolates its helper executable, endpoint, host catalog
and VPN profile selections from other daemon owners.

### Local VPN container engines

Windows `ctld` checks the native Docker and Podman clients on the absolute
search path first. If neither can list containers, it tries Docker and Podman
through `wsl.exe --cd ~ --exec` in the default distribution. WSL engine
commands use the Linux search path alone so repeated status checks avoid
searching mounted Windows directories. This leaves the Windows environment,
native clients and interactive WSL shells unchanged. These probes run in
the background. Once a probe succeeds, the daemon keeps that engine for
inventory, startup, heartbeats and identity cleanup. Failed searches can be
retried after starting an engine. Restart `ctld` to select a different engine.
Component status and restart checks count local leases without waking WSL.

A Windows-owned VPN can use a WSL container engine without installing a Linux
helper. The separate Local WSL VPN controls still use the Linux agent and
daemon. For OpenConnect and OpenVPN, build the image in the chosen engine's
image store. The published SOCKS port must be reachable on Windows loopback.

The optional `vpn_engine::tests::wsl_engine_supports_managed_vpn_inventory`
test checks inventory, including provider status for managed containers,
and a missing-container lookup against a real WSL engine.
It does not create a container or start a VPN.

## Windows local SSH forwards

`ctl --host HOST port add ...` and `ctl --destination ALIAS port add ...` use the
same ctld forwarding contract as Unix. Windows ctld owns the local TCP listener,
a native `ssh -N -T` authentication/health connection, and a separate native
`ssh -W host:port` stream for each accepted TCP connection. This supports local
forwarding without requiring OpenSSH control-master multiplexing.

Every SSH process reads the original SSH configuration, retaining `Host` alias
selection, hostname overrides, user, port, identity files, `ProxyCommand` and
`ProxyJump`; ctld does not reconstruct an `ssh -G` snapshot. Authentication is
noninteractive, using credentials already available to system OpenSSH. ctld
reserves `LocalCommand` for its internal post-authentication readiness nonce and
passes `ClearAllForwardings=yes` so unrelated configured local, remote or dynamic
forwards do not start. The owned listener passes bytes without
constructing a remote shell command. Local `port list` observes owned state and
does not begin authentication. Enabling, editing or explicitly retrying a
forward can start authentication; listing does not retry a stopped connection.

Each forward owns its SSH process tree through a Windows Job Object. Disabling a
forward or stopping ctld releases its listener and owned connections. If ctld
crashes, closing its job handles terminates SSH and proxy descendants. Updating
an existing forward ID replaces its previous definition, matching Unix behavior;
a failed replacement reports an error. Failures for another ID do not authorize
closing existing forwards or an unrelated listener occupying a requested port.

The authenticated [native forwarding fixture](../ctl/daemon/tests/windows_ssh_forwarding.rs)
runs under `windows-ssh.ps1`, which enables only local TCP forwarding on its
loopback server. It exchanges binary data with two TCP endpoints to verify
updates, checks idempotent enable, list, disable and CLI routing through both
selectors, and verifies failed authentication and occupied ports leave another
forward working. Resetting a data connection must leave passive forwarding
status active and allow another connection without an explicit retry. A dedicated SSH alias exercises `IdentityFile`, user, a
nondefault port, a hostname override and `ProxyCommand`. Its configured unrelated
`LocalForward` must stay inactive. A backend that reads a request to EOF and
immediately returns binary data verifies TCP half-close, final response draining
and removal of internal readiness bytes. The fixture records the actual SSH
anchor, data and proxy descendant process IDs with their creation times, then
requires those same process identities, active channels and listeners to vanish
after cooperative stop and abrupt ctld termination. This does not claim OpenSSH
connection multiplexing or automated coverage of every proxy topology.

A separate native test creates a saved SOCKS5 gateway route and launches ctld
from a path containing spaces, an apostrophe and a literal percent sign. It
exercises the generated helper `ProxyCommand` through CLI add/list/remove,
authenticated binary forwarding and cleanup of the SSH/helper descendants.

## Windows background tasks

`ctl-task-ipc`, `ctl-task-cli`, `ctl-taskd`, and `ctl` now cross-compile for Windows. The
native Windows job builds both executables, runs task integration tests, and
exercises `ctl task` auto-start, create, logs, restart, stop, remove, and list.

ctl-taskd uses local named pipes via `interprocess`. The default name is a stable
UUID derived from `%LOCALAPPDATA%\ctl-taskd`, or `CTL_TASKD_RUNTIME_DIR` when
set. On Windows that override is a namespace seed, not a socket directory.
`ctl-taskd --socket` accepts an explicit `\\.\pipe\...` name. First-instance
creation prevents competing listeners; Windows removes the endpoint when its
handles close. The pipe rejects remote clients and uses an owner-only DACL
(`D:P(A;;GA;;;OW)`), rather than the Windows default pipe ACL, which includes
read access for Everyone. See [Microsoft's named-pipe security documentation](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights).

Background processes use `process-wrap` Job Objects with kill-on-close.
Creation is suspended until job assignment, preventing a process from launching
children before ownership is established. Stop terminates the whole job.
Completion follows the root process and terminates remaining descendants,
then drains stdout/stderr before publishing the final run state. Taskd waits
on the root using Tokio's cancellation-safe wait; it does not cancel the
wrapper's blocking job-completion wait. See [process-wrap's Job Object API](https://docs.rs/process-wrap/10.0.0/process_wrap/tokio/struct.JobObject.html).

State defaults to `%USERPROFILE%\.tokn\ctl\taskd` and inherits directory ACLs.
`CTL_TASKD_DATA_DIR` and `--data-directory` overrides must point to a private user
directory. An exclusive lifetime file lock prevents concurrent state writers.
The temporary state file is replaced with `std::fs::rename`, which supports
replacing an existing file on Windows. See [Rust's rename documentation](https://doc.rust-lang.org/std/fs/fn.rename.html).
State is not fsynced; sudden power-loss durability remains outside this slice.

On daemon restart, previously active runs are marked failed/stopped; there is
no automatic restart or adoption. Windows closes job handles on daemon crash,
terminating descendants. Native tests verify this by holding a file exclusively
in a descendant and checking that stop/crash releases it. Other tests verify
stdout/stderr tail output, completion, and metadata recovery after restart.

`ctl` locates sibling `ctl-taskd.exe`, starts it detached, and records the caller's
working directory when creating a definition. Background console programs use
`CREATE_NO_WINDOW`. Commands are passed as a program plus arguments; ctl-taskd does
not insert a shell. Invoke `cmd.exe` or PowerShell explicitly when needed.

## Windows local terminal sessions

`ctmuxd` now uses `portable-pty`'s ConPTY backend, with the same journal,
checkpoints, leases, flow control, and reconnect protocol as Unix. The local
`ctmux` CLI and `ctl ctmux` can create, list, attach to, inspect, and terminate
sessions. The daemon auto-start path locates `ctmuxd.exe` and detaches it from
the invoking console.

The desktop **New Shell** picker and the CLI `--shell` option accept the
same profiles on Local. `powershell` launches `powershell.exe` and `pwsh`
launches `pwsh.exe`. `mingw` runs an interactive login Bash under MSYS2
or Git for Windows with `MSYSTEM=MINGW64`. The launcher checks
`MSYS2_ROOT`, the standard install directories and the search path. It
requires the MSYS runtime so it cannot accidentally select the Windows
WSL `bash.exe` launcher.

The `wsl` profile launches a single `wsl.exe` pane. Selecting
`-H local-wsl` opens a dedicated Windows `ctmuxd` named pipe ending in
`.wsl`. It owns a separate workspace and launches every new or restored
pane through `wsl.exe --cd`. Explicit Linux commands use `--exec` and
retain their argument boundaries. Listing the built-in hosts does not
start a distribution or modify the saved SSH catalog.

Both launch paths use a small `/bin/sh` launcher that starts a background
observer and then uses `exec` for the login shell or the requested program.
The observer holds the root process's `/proc/<pid>` directory and reads its
`cwd` link with `readlink`. It sends the Linux home and physical path through
a per-pane temporary file mapped by `wslpath`. Windows deletes the file
when the last handle closes. The daemon's existing process monitor publishes
the path as `cwd_source: process` even while detached. The observer uses no
terminal input or output. If the Windows temp directory is inaccessible
from the distribution, the shell still runs without live directory reports.

On Windows with a configured default WSL shell that accepts `cd`, run
`cargo test -p ctmuxd --lib wsl_conpty -- --ignored` to check live directory
changes, split inheritance and isolation between Windows and WSL panes.

For the CLI smoke test, run
`pwsh -File scripts/ci/windows-ctmux.ps1 -IncludeWsl` after building
`ctl`, `ctmux` and `ctmuxd`. The fixture checks that sessions with
the same name can coexist on the two hosts and that a split stays in
Linux with the requested directory. It scopes the runtime and executable
copies to a disposable directory under `target`.

Windows `ctld` owns Local WSL loopback forwards. Each accepted TCP stream
runs OpenBSD netcat or Bash with `cat` in the default distribution. Shells
and TCP work without a Linux ctl installation. OpenBSD netcat's `-N`
option also propagates a TCP half-close to the Linux service. UDP and
combined rules require the existing `ctl-agent forward-udp` service.
Tasks, VPNs and file previews use the identified Linux `ctl-agent`
services through `wsl.exe` and report a missing helper without trying SSH.

To test bidirectional TCP against a real distribution
with OpenBSD netcat and GNU `timeout`, run the opt-in native test from Windows.

```powershell
cargo test -p ctld --lib wsl_forwarding::tests::forwards_binary -- --ignored
```

The data and owner-only maintenance endpoints are separate local named pipes,
both restricted by an owner-only DACL and rejecting remote clients. The
maintenance name adds `.control` to the data name. Its exclusive first instance
arbitrates concurrent startup; the data endpoint is published last, so a data
connection also implies maintenance support is available. `CTMUX_RUNTIME_DIR`
is a namespace seed on Windows, not a filesystem socket directory.

The daemon answers ConPTY's initial cursor-position query at the canonical
origin before publishing a new session. The bounded startup reader handles
fragmented queries and removes that transport handshake from replayed output;
a detached session does not need a renderer to finish starting.

A child waiter closes the pseudoconsole before joining the independent output
reader. Session kill also closes ConPTY on a separate thread. This keeps output
draining while `ClosePseudoConsole` runs, avoiding the shutdown deadlock on older
Windows versions. See [Microsoft's ClosePseudoConsole documentation](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole).
PTY handles remain owned by ctmuxd throughout, including managed interactive tasks.

Attachment reads retain partial protocol frames across output and resize events;
Windows named-pipe delivery exposed a cancellation bug in the original reader.
A byte-by-byte cancellation regression test now runs on every platform.

Native CI exercises real ConPTY input/output, attachment resumption after a
connection loss, resize, final output and exit status, and owner-only daemon
restart. A separate smoke test checks `ctmuxd.exe` discovery, auto-start, and
local `ctl ctmux` routing. The existing Unix integration suite remains enabled
on Linux/macOS; its shell/FIFO-specific fixtures are not passed off as Windows
coverage. Manual Windows Terminal keyboard/rendering checks and cross-account
ACL tests remain useful follow-up validation.

Native Windows shells still lack process inspection and Bash/Zsh FIFO
reporting. WSL directory observations leave prompt phase, command text and
foreground process identity unknown.

## Windows SSH client routing

`ctl --host HOST ctmux ...` and `ctl --destination ALIAS ctmux ...` use the same
connector on Windows and Unix.
`ctl-client` local transports use the shared `ctmux-ipc::Stream`, so Windows local
commands retain named-pipe discovery and daemon auto-start. Remote connections
use the system `ssh` executable with binary stdin/stdout pipes. OpenSSH still
owns authentication and host verification. The agent gateway exposes its service
data endpoint; local SSH forwarding remains owned by the client's ctld.

The default remote platform remains Unix (a fixed managed-directory `PATH`
prefix followed by `exec ctl-agent connect`). CLI clients
can select `--remote-platform windows` to use the fixed `ctl-agent.exe connect`
command with the Windows OpenSSH server's default cmd.exe shell. The platform
is independent of the client OS; arbitrary shell commands remain disallowed.
The desktop saves the platform with each connection method. Selecting Windows
uses the same fixed gateway command and OpenSSH configuration, including the
existing host-key policy and credentials. Older saved methods default to Unix.

An explicit connection or remote component installation from the Windows
desktop can show OpenSSH's first-use host-key question. Check the host, port
and fingerprint before choosing **Trust and connect**. Cancel or Escape
ends the attempt. OpenSSH manages its own known-hosts file and retains the
configured `StrictHostKeyChecking` policy. A changed key or a missing key
under `StrictHostKeyChecking yes` stays blocked. Use an identity that OpenSSH
can unlock without a password prompt. Background connections and forwards
still use batch mode.

For a host that uses a saved local VPN, an explicit desktop connection,
Windows component installation or interactive `ctl` terminal connection
starts or joins the VPN first. The desktop starts its SSH timeout after the
VPN is ready. A pending Tailscale sign-in can be completed before retrying.
If the route fails, SSH never falls back to a direct connection. Windows
does not support a VPN running on an intermediate SSH gateway.

The proxy helper writes a short diagnostic to stderr when setup fails.
The desktop uses that diagnostic in place of OpenSSH's `UNKNOWN port 65535`
placeholder. Native tests use a private named pipe and loopback SOCKS5
listeners to check that each connection resolves the current VPN endpoint
and rejects stale or unavailable endpoints.

The Windows SSH fixture runs the desktop executable as OpenSSH's askpass
helper against isolated loopback aliases. It checks refusal, first-use
approval, repeat connections, strict checking, and a conflicting saved key.

[Proposal 0006](proposals/0006-remote-tasks.md) extends this convention to tasks:
`ctl --host HOST --remote-platform windows task ...` selects
`ctl-agent.exe connect --service task`. The companion is `ctl-taskd.exe`, while
interactive attachment opens the ordinary ctmux channel on the same target.
The native SSH fixture exercises both services and both destination selectors.

When the desktop connection reports that a Windows x64 SSH account needs
components, choose **Install remote components**, then reconnect. The installer
uses the selected SSH route and verifies the active bundle on the target.
From a terminal, `ctlup install --ssh ALIAS --remote-platform windows`
provisions the same account. SSH prefers the managed agent and also supports an
existing agent and companion executables on the server's `PATH`. The Windows CI
fixtures exercise the desktop installer against an SSH account without a
managed installation, then reconnect and verify the installed bundle identity.
They also cover local and SSH installation, updater replacement, retained
runtime selection, and mixed cached transfers of the updater and runtime.

`ctl-agent` uses the shared IPC stream and only the data endpoint. Its installed
companion is `ctmuxd.exe` on Windows. Startup requests both `DETACHED_PROCESS`
and `CREATE_BREAKAWAY_FROM_JOB`: Windows OpenSSH permits breakaway so the
persistent daemon survives the disposable channel. If the enclosing job
disallows breakaway, startup reports an error rather than creating a daemon
that silently dies on disconnect. Standard streams are null on the daemon.
See [OpenSSH job breakaway support](https://github.com/PowerShell/Win32-OpenSSH/issues/1032).

Native CI runs portable gateway tests over owner-restricted named pipes,
including byte transparency and endpoint survival. `windows-ssh.ps1` configures
an authenticated loopback OpenSSH server on the ephemeral Windows runner using
ephemeral client/host keys, an explicitly pinned host key, local TCP forwarding
only, and the default cmd.exe shell. Password authentication is disabled except
for a fixture-created local user with a random password, used to verify
caller-owned password channels; the user is removed during cleanup. It installs companion executables, then tests
daemon auto-start, ConPTY creation, attachment, SSH disconnect/reconnect,
resize, final output and exit status, and CLI routing. It also exercises remote
exec streams and task create/show/start/logs/restart/stop/remove/list, including a
working directory containing spaces. Caller-owned authentication tests verify an
explicit key, rejection of an incorrect key despite a valid configured identity,
and Bun-driven password login with stdin streaming, exit status and plain shell
behavior. Passwords enter that fixture only through stdin, rather than argv or
environment. The task daemon has isolated state and is
prestarted on the default user endpoint, because SSH sessions do not inherit the
fixture environment; task daemon auto-start is covered by the local task fixture.
The SSH fixture restores configuration and removes its processes, binaries, and
keys afterward. The script refuses to
run outside GitHub Windows runners. See Microsoft's
[Windows OpenSSH server configuration](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh-server-configuration).

PowerShell/custom SSH shells and connections between different machines are
not covered by the loopback fixture.

## Remaining Windows work

- Remote interactive-task attachment over SSH. Local managed ConPTY tasks and
  remote ctmux attachment are covered separately.
- End-to-end desktop verification against a Windows SSH server.
- Native process inspection and interactive desktop rendering checks.
- Cross-account ACL tests and filesystem ACL hardening for custom data paths.
- Persistent logs, restart policies, workspace task integration, and other
  unfinished task features shared with Unix.

Whole-workspace Rust checks cover the desktop backend. The separate native
desktop matrix covers producing and installing portable Windows packages.

## Interactive managed tasks

The ctl-taskd integration suite also runs against real ConPTY sessions on Windows.
It verifies task start/stop/restart, normal ctmux attachment and input/output,
recovery after ctl-taskd restart, retained exit outcomes, idempotent creation, and
failure of old runs after replacing ctmuxd. Interactive runs use ctl-taskd lifecycle
records and ctmuxd process ownership; their output is not a ctl-taskd log stream.
