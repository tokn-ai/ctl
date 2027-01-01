# ctl monorepo

[![CI](https://github.com/tokn-ai/ctl/actions/workflows/ci.yml/badge.svg)](https://github.com/tokn-ai/ctl/actions/workflows/ci.yml)

The root Cargo workspace includes these tools.

- `ctmux` provides persistent terminal sessions and a workspace for local and saved hosts.
- `ctl` provides local and SSH-authorized access to terminal sessions and managed tasks.
- [ctl mobile](apps/mobile/README.md) connects to ctmux over SSH with a Flutter interface and a native wgpu terminal.
- `ctream` discovers, streams, and controls X11 and Wayland sessions independently of `ctld`.
- [`vpnd`](vpnd/README.md) runs one userspace VPN profile behind a loopback SOCKS5 proxy.

The desktop app and `ctl` support local and SSH sessions. On Windows, local
ConPTY sessions can run Command Prompt, Windows PowerShell, PowerShell, WSL or
MinGW Bash. The built-in [Local WSL host](#windows-shells-and-local-wsl) opens
the default Linux distribution directly. SSH uses the system OpenSSH client.
For a Windows SSH server, use `--remote-platform windows` with its default
cmd.exe SSH shell.

## Agent skills

The `ctl` binary bundles the [parent ctl skill](ctl/cli/skills/ctl/SKILL.md), focused
child skills, and their supporting references. Read them without a source
checkout, daemon, configuration, or authentication:

```sh
ctl skill
ctl skill ctl-task
ctl skill task --file references/definitions.md
ctl skill --file references/setup.md
ctl skill --list
```

`ctl skill` prints the parent; selecting a name prints that skill's `SKILL.md`.
`--file PATH` selects a bundled Markdown file within the chosen skill, and
`--list` lists all bundled name/file pairs. Output preserves the document's
exact bytes. Short names `host`, `session`, `task`, `port`, and `vpn` are aliases
for their `ctl-` names. Read only the skill or reference needed for the task.

The parent covers workflow selection, one-off commands, file copies, and setup.
It routes to separate skills that can also be used independently:

- [ctl-host](ctl/cli/skills/ctl-host/SKILL.md) (`ctl skill ctl-host`): saved hosts, methods, and connection status.
- [ctl-session](ctl/cli/skills/ctl-session/SKILL.md) (`ctl skill ctl-session`): persistent shells, sessions, and panes.
- [ctl-task](ctl/cli/skills/ctl-task/SKILL.md) (`ctl skill ctl-task`): managed tasks and reusable local definitions.
- [ctl-port](ctl/cli/skills/ctl-port/SKILL.md) (`ctl skill ctl-port`): daemon-owned local SSH forwards.
- [ctl-vpn](ctl/cli/skills/ctl-vpn/SKILL.md) (`ctl skill ctl-vpn`) manages OpenConnect, OpenVPN and Tailscale connections locally or over SSH.

## Package names

The control packages use the `ctl-*` family and terminal packages use `ctmux-*`.
Cargo package names and installed command names are intentionally separate:

| Cargo package | Installed command |
| --- | --- |
| `ctl-cli` | `ctl` |
| `ctlup` | `ctlup` |
| `ctld` | `ctld` |
| `ctl-agent` | `ctl-agent` |
| `ctl-taskd` | `ctl-taskd` |
| `ctmux-cli` | `ctmux` |
| `ctmuxd` | `ctmuxd` |
| `ctmux-tui` | `ctmux-tui` |
| `ctmux-app` | desktop app `ctmux` |
| `ctream-cli` | `ctream` |
| `ctream-agent` | `ctream-agent` |
| `ctream-preview` | `ctream-preview` |
| `ctream-wayland-input` | `ctream-wayland-input`, `ctream-wayland-window` (Linux) |

For example, `cargo build -p ctl-cli -p ctmux-cli` builds `ctl` and `ctmux`.
Use `ctl session` and `ctl pane` for terminal operations. `ctl ctmux` exposes
the full ctmux command set. Use `ctl taskd restart` for task-daemon maintenance.
Library crates use names such as `ctl-client`, `ctl-ipc`,
`ctl-task-client`, and `ctmux-client`.

This is a clean break from the development names. No old-name aliases or data
migration are provided. Default configuration, archives, runtime endpoints,
desktop identifiers, and Keychain services use the new names; existing data is
left untouched. Set `CTMUXD_BIN` / `CTMUX_RUNTIME_DIR` for terminal overrides and
`CTL_TASKD_BIN` / `CTL_TASKD_RUNTIME_DIR` / `CTL_TASKD_DATA_DIR` for task overrides.
The desktop bundle identifier is `dev.tokn-ai.ctl.ctmux`, and its signed connection
helper uses `dev.tokn-ai.ctl.ctld`. Signing the helper requires a matching
provisioning profile.
Product releases, internal protocol builds, and published contracts are separate.
Compatible builds retain earlier published contracts within each major. Remote
VPN routes negotiate the broker, helper, and remote agent contracts for the
requested provider. See [protocol versioning](docs/protocol-versioning.md).

## Configuration and persistent state

Application configuration files and persistent component state use `~/.tokn/ctl`
on every platform, independently of the desktop bundle identifier:

| File or directory | Contents |
| --- | --- |
| `hosts.json` | Hosts shared by the CLI and desktop |
| `workspace.json` | Desktop sessions, tabs, and presentation state |
| `vpns.json` and `vpns.json.key` | [Encrypted VPN profiles and key reference](docs/vpn.md#credential-storage) |
| `keybindings.json` | Desktop keyboard shortcuts |
| `ctmux/config.json` | TUI selection settings and optional history disk limits shared by the desktop app and `ctl shell` |
| `tasks.json` | Global reusable task definitions |
| `taskd/` | Registered tasks and retained run metadata |
| `ctmux/desktop/sessions/` | Desktop session output cache and durable archives |
| `ctmux/desktop/archives/`, `ctmux/tui/archives/` | Client-specific text archives |

Set either variable in the launch environment of the CLI or desktop:

| Variable | Scope |
| --- | --- |
| `CTL_DATA_DIR` | Full local storage root. A fresh directory has independent settings, installations, caches, histories, task state, VPN identities, and daemon endpoints. Keep this variable set when running binaries from its `bin/` directory. |
| `CTL_CONFIG_DIR` | Settings only. Redirects the desktop layout, saved hosts and VPN profiles, keybindings, TUI settings, client history limits, global task definitions, and update channel. Shares the selected data root's installations, history, and daemons. |

Configuration checks `CTL_CONFIG_DIR`, then `CTL_DATA_DIR`, then the default.
Use absolute, owner-controlled directories. Create the full root before using
`ctlup install`, and keep its path short enough for Unix sockets.

```sh
CTL_CONFIG_DIR="$(mktemp -d /tmp/ctl-config.XXXXXX)" pnpm desktop:dev
export CTL_DATA_DIR="$(mktemp -d /tmp/ctl-data.XXXXXX)"
ctlup status
```

The existing per-file overrides (`CTL_HOSTS_PATH`, `CTL_VPNS_PATH`,
`CTMUX_CONFIG_FILE`) and component-specific data and endpoint overrides still
take precedence. Project task definitions stay in `<project-root>/.ctl/tasks.json`.
Alternate desktop profiles skip automatic import of legacy browser settings and
discovery of the account's SSH aliases. Explicit OpenSSH connections still use
the OS account's SSH settings, and macOS Keychain credentials remain account-wide.
The overrides apply to local processes. SSH commands use the remote account's
standard installation unless that account configures its own environment.

### Client history disk limits

Disk quota rotation is off by default. To enable it, add a `history` section to
`~/.tokn/ctl/ctmux/config.json` alongside any `selection` settings. Move
existing settings from `~/.tokn/ctl/ctmux.json` to the new path when upgrading.

```json
{
  "history": {
    "session_limit_bytes": 67108864,
    "total_limit_bytes": 1073741824
  }
}
```

This example sets 64 MiB across the live panes of each session in each client
and 1 GiB across both clients' live caches and saved archives in the selected
data directory. Both settings take positive integers in bytes. Omit either
setting or set it to `null` to leave it unlimited. Both clients ignore unknown
keys and pick up quota changes on the next history operation. Invalid quota
values or an unreadable file pause rotation while history continues to save.

## Repository commands

Use Node 24 LTS (24.15 or later) or Node 26 or newer. Use the pnpm version
pinned in `package.json`.
Run `pnpm install` at the repository root. The pnpm workspace includes
`apps/desktop` and uses one root lockfile; repository scripts are checked and
run from the root. The desktop package keeps the standard Tauri/Vite scripts
(`dev`, `build`, `preview`, and `tauri`); project-specific commands live at the root.
Root commands use `<scope>:<action>`. Native development preparation delegates
to `ctlup`; macOS signing is included.

| Command | Purpose |
| --- | --- |
| `pnpm ctld:build` | Prepare a complete native development installation on macOS |
| `pnpm desktop:dev` | Start the desktop; macOS and Linux delegate native preparation to ctlup |
| `pnpm desktop:build` | Build native desktop packages |
| `pnpm desktop:preview` | Start the browser preview with sample data |
| `pnpm desktop:check` | Check desktop TypeScript types |
| `pnpm desktop:test` | Run desktop UI tests |
| `pnpm daemons:build` | Prepare a native installation on Unix; build local daemons on Windows |
| `pnpm bundles:build` | Build and package the current working tree for Linux x64 locally |
| `pnpm bundles:check` | Check staged remote bundles without fetching or changing selections |
| `pnpm bundles:sync` | Fetch and verify CI deployment resources for the current commit |
| `pnpm scripts:check` | Check repository-script types |
| `pnpm scripts:test` | Run development and CI/release script tests |
| `pnpm scripts:test:dev` | Run only development script tests |
| `pnpm scripts:test:ci` | Run only CI/release script tests |
| `pnpm check` | Run desktop and repository-script type checks |
| `pnpm test` | Run repository-script and desktop UI tests |

The desktop package's standard scripts can also be invoked from the root with
`pnpm --filter ctmux-app dev` or `pnpm --filter ctmux-app build`.
Native startup checks staged bundles before launching the app; frontend-only
development and the sample preview do not require remote bundles.
For landing-page footage, see the [demo scripts and recording workflow](docs/demos.md).
`pnpm demo --help` lists sample-workspace, capture, and export commands.
`desktop:dev` and `desktop:preview` select an available port, starting at a random
port. The native launcher passes Vite's actual URL to Tauri and its development
security policy; hot reload shares that port. Parallel launches can coexist.
Arguments pass through, for example `pnpm desktop:dev --release` or
`pnpm bundles:sync --main`. Signing commands keep their existing selection and
restart behavior: preparing a helper never restarts an existing daemon.

## Build

Rust 1.97 or newer is required. The Rust packages use the MIT license.
See [Cargo publishing](docs/publishing.md) for package verification, installation,
and the dependency order for the first crates.io release.

After the packages and matching GitHub release are published, install the CLI,
updater, and local terminal/task companions on macOS:

```sh
cargo install --locked ctl-cli ctlup ctmuxd ctl-taskd
ctl setup
```

`ctl setup` installs the signed and notarized `ctld.app` for the installed CLI's
version and Mac architecture. It downloads the matching `v<version>` release;
it does not select the latest release. The full bundle lives at
`~/.tokn/ctl/components/ctld/versions/<version>-<target>/ctld.app`. Setup updates
the release `current` symlink and a selection for its architecture and supported
APIs, replacing each link atomically. `ctlup` manages complete runtime builds
separately under `~/.tokn/ctl/ctlup/store/runtime/`.

Setup checks the release checksum, Apple Developer ID signature, provisioning
profile, notarization, and helper build/API identity against the installation's
own manifest before selecting the helper. It needs no `sudo` and never starts,
stops, or restarts a daemon, so running connections continue using their current
daemon. `ctl setup --json`
prints the installed version, executable path, and whether the installation was
reused.

`CTLD_BIN` selects an explicit executable. Ordinary macOS debug CLI builds prefer
this checkout's provisioned signed helper, as do debug desktop builds. Without a
development helper, a standalone macOS CLI prefers a verified, compatible managed `ctld.app`, then its own bundled
helper, then a nearby desktop bundle, sibling executable, or `PATH`.
Packaged desktop releases continue to prefer their own bundled helper. On other Unix platforms, install
`ctld` from Cargo alongside the CLI; `ctl setup` is a macOS-only command. Source-built macOS
`ctld` remains useful for development but does not acquire our Apple signing
identity or Keychain entitlement through Cargo.

Official macOS CLI downloads embed the matching signed and notarized `ctld.app`.
They prepare that helper locally when a command needs to start a daemon and no
compatible shared app is selected; no helper download is needed. `ctl setup`
also uses the embedded bundle. Existing compatible daemon connections and passive
status queries do not trigger installation.
Build these CLI downloads with the dedicated [release command](docs/ci-bundles.md#build-a-cli-with-ctld-embedded).
Ordinary Cargo builds and `cargo install ctl-cli` also discover compatible shared
apps, including signed development installations; they contain no embedded helper.

Selections live at
`~/.tokn/ctl/components/ctld/selected/<target>-ctld1-lifecycle1-helper1`.
Compatibility requires the native architecture and the `ctld`, `ctld_lifecycle`,
and `ctld_helper` API versions. The helper's build identity must match its own
manifest; it does not have to match the CLI's commit, fingerprint, or release
version. Discovery verifies the selected app instead of choosing a cache entry
by its directory name or modification time. Credential operations also require
their explicit helper contract: initial metadata operations use `1.0.1`,
exhaustive discovery uses `1.1.4`, and secret removal, clearing, or identity
save/forget require revocation-aware `1.1.5`. A valid shared helper lacking that
contract can fall back to a verified embedded release helper. `CTLD_BIN` remains
authoritative for every build; shared discovery also retains explicit
complete component selections and reports missing capabilities. Unsafe or invalid selected
installations produce a verification error.

Use `ctlup dev` from the checkout root to prepare the complete native
installation for macOS CLI and GUI development.

```sh
ctlup dev
~/.tokn/ctl/bin/ctl passwords
~/.tokn/ctl/bin/ctlup status --json
```

If `ctlup` opens the shared Xcode project on first use, choose your Apple Team
under **Signing & Capabilities** for the `ctld-provisioning` target, build once,
and rerun `ctlup dev`. See [local development builds](docs/local-bundles.md).

For native GUI development, run `pnpm desktop:dev`. On macOS and Linux its
launcher delegates each native preparation to `ctlup dev`, including macOS
signing, and preserves running services. The macOS worktree daemon also survives
app reloads. A separate `ctld:build` is unnecessary. Windows uses ordinary native
Tauri development. Use `ctlup dev --app` to build and install the desktop app
from your checkout.

`pnpm ctld:build` bootstraps `ctlup` and delegates to the same native builder.
It builds all six runtime commands and the manager from one source identity,
then activates the verified installation under `~/.tokn/ctl/ctlup/store/runtime/`.
Stable commands live in `~/.tokn/ctl/bin`; add that directory to `PATH` to use
`ctlup dev` directly. Cargo's configured target directory and custom profiles
are respected. On macOS, the builder discovers your profile and matching
Keychain certificate, refreshing the profile through Xcode when needed. The
CLI and GUI can remain unsigned; no signing environment variables or
notarization credentials are required.

Development signing explicitly disables timestamps, so it does not depend on
Apple's timestamp service. Distributable releases still require secure timestamps.

Development builds update the same active installation as other `ctlup` updates.
Compilation caches are isolated by checkout, even with a shared Cargo target
directory. The helper's signature, provisioning profile, receipt, and contracts
are verified before activation. Expired profiles require rebuilding. Existing
daemons and sessions retain their running build; restart explicitly when ready
to use the replacement. See [local development builds](docs/local-bundles.md).

```sh
cargo build --workspace
```

To build just the ctream CLI and remote agent, run
`cargo build -p ctream-cli -p ctream-agent`.
Install the bundled viewer and CLI with `ctlup ctream install`, then open the
viewer with `ctlup ctream run`. Choose a workspace host and click **Connect**.
The viewer syncs the matching agent over the saved SSH route and opens the
capture setup. Use the WSL endpoint for a Windows desktop. See
[ctream workspace setup](docs/proposals/0020-ctream.md#workspace-hosts).

The native preview retries a disconnected stream automatically and keeps the
last frame visible while it reconnects. Its local stream log records attempts,
failures, and recoveries. [Find the stream log](docs/proposals/0020-ctream.md#native-stream-recovery)

TypeScript agents can keep a display or window session open, read PNG screenshots
from its capture stream, locate text, and send input locally or over SSH.
Each client gets an ID such as `otter#7c2a`. Set `agent_id` to supply your own.
Viewers on the same display or window see a participant roster, labeled cursors
and input gestures. The display host broadcasts these events to remote and
read-only viewers. Use `client.watch(target, window_id)` to draw the same overlay
in a custom viewer. Run `ctream-agent activity` on the host for action history. See the
[ctream TypeScript SDK and AUV migration guide](ctream/sdk/README.md).

A browser on the LAN or VPN can join the same source using WebRTC. The
reference viewer and browser SDK use paired signaling, a live video track,
and separate channels for input, participant events, and original PNGs.
[Run the browser viewer or integrate the SDK](ctream/browser/README.md).

In the native preview for a Linux host, open **Audio** in the viewer toolbar.
Check any combination of **System output** and playing applications to hear
them together. All sources start unchecked, and you can turn each one off
independently. To send your microphone, enable **Send microphone to host** and
select the displayed virtual input in the host application.
Host playback requires separate sound servers, including over SSH to the local
machine. Local preview connections offer microphone forwarding.
[Linux audio driver requirements](docs/proposals/0020-ctream.md#native-viewer-audio-on-linux-hosts)

On the display host, `ctream-agent daemon` starts on demand and serves local
and SSH clients through a private socket or named pipe. It admits input,
dispatches it to the platform driver, and records the outcome. Compatible
capture subscriptions share a native producer. A slow viewer can skip frames
while other viewers and input continue. The daemon exits after 30 seconds
without client connections.

Run `ctream-agent daemon status` on the display host to see the running
generation, executable, participants, turn holders and selected executable.
The command also works while the daemon is offline. To switch builds, run
`ctream-agent daemon upgrade` from the new installation, or pass the path to
its executable as `ctream-agent daemon upgrade PATH`. Install the builds
side by side and keep the selected installation available for cold starts.

During a planned upgrade, the viewer can briefly show the last frame. Open
SDK sessions and watch iterators stay connected, participant IDs survive,
and a control turn keeps its original expiry. The predecessor finishes
dispatched input and hands over between gestures. If a gesture stays held
or the standby rejects the checkpoint, the current generation resumes.
With startup rollback support on both builds, the previous daemon stays
alive while the candidate binds and tests the host endpoint. If the candidate
exits before activation, the host retries it once. If both attempts fail,
the previous daemon takes over the same viewer and SDK sessions and becomes
the selected build again. The upgrade command reports that rollback.
The checkpoint is consumed at activation, before the candidate serves input.
An upgrade started from another shell keeps the running desktop's capture
and input connections pointed at the same display and continues its audit journal.
For the first rollout from a build without handoff support, let its sessions
close and its 30-second idle timer expire before activating the new build.

To take over at the display, run `ctream-agent daemon stop-input` on the
host. It revokes active turns, interrupts held keys, and waits for the native
input worker to release the keys and buttons it holds. SDK and viewer sessions
can continue watching. Use `ctream-agent daemon status` to check
`input_stopped` and `ctream-agent daemon resume-input` to admit fresh input.
If the stopped daemon has exited while idle, start the current daemon before
running an upgrade. It verifies that the candidate can preserve the stop.

When several agents share a desktop, a short control turn can protect a
multi-step interaction such as opening a menu and choosing an item. Use
**Take turn** and **Release turn** in the viewer, or enable `turns: true`
on the TypeScript client and call `session.withTurn()`.
Other controllers can still watch and take screenshots. A competing input
request returns `busy` with the current participant ID. A native viewer keeps the same participant
identity when it switches from watching to controlling a source. On the host,
`ctream-agent activity --details` shows who requested input, the refusal
reason and owner for a conflict, or the driver outcome for an admitted action.

Build the terminal UI with the saved-host support provided by `ctl`.

```sh
cargo build -p ctmux-cli -p ctl-cli -p ctmuxd
cargo run -p ctmux-cli -- workspace
```

Press **?** in the workspace to browse [shortcuts](apps/tui/README.md#shortcut-guide).
In a terminal, use Ctrl+B then `?` for help, `%` to split right, `z` to zoom/unzoom the
focused pane, and `d` to detach. Prefix + Ctrl arrows resizes by one cell;
Alt arrows resizes by five. Shared zoom and resizing require the view resize
lease. Zoom supports ctmux contracts `1.1.15` through `1.1.19`;
keyboard resizing supports `1.1.16` through `1.1.19`. Desktop divider dragging
requires `1.1.17`.
TUI application-requested modified-key reporting requires `1.1.18`.
Prefix + `{` / `}` swaps panes; `!` moves the focused pane into a new flat
session. These TUI moves require `1.1.19` and the source view resize lease;
split proportions, running terminals, and retained copy selections survive.
See [apps/tui](apps/tui/README.md) for controls and shared-view behavior.

For the Windows local CLI and daemon slice:

```sh
cargo build -p ctl-cli -p ctlup -p ctl-agent -p ctl-taskd -p ctmux-cli -p ctmuxd -p ctld
```

The `ctmux` and `ctmuxd` binaries must be installed beside one another, or
`CTMUXD_BIN` must name the daemon executable.

For local use, install both packages into your Cargo binary directory:

```sh
cargo install --path ctmux/daemon
cargo install --path ctmux/cli
```

For remote access, install `ctmuxd`, `ctl-taskd`, `ctl-agent`, and `ctld` together on the
controlled device:

```sh
cargo install --path ctmux/daemon
cargo install --path task/daemon
cargo install --path ctl/agent
cargo install --path ctl/daemon
```

On a Linux client, install `ctl`, `ctld`, and `ctlup` from the checkout:

```sh
cargo install --path ctl/daemon
cargo install --path ctl/cli
cargo install --path ctl/updater
```

For the official signed macOS helper, use the published CLI installation and
`ctl setup` shown above. A source-built `ctld` is available for local development.

The local task runner also requires `ctl-taskd` beside `ctl`, or `CTL_TASKD_BIN` set to
the daemon executable:

```sh
cargo install --path task/daemon
cargo install --path ctl/cli
```

The desktop app uses pnpm and Tauri 2. Start it from the repository root;
native development builds its local daemons into the shared Cargo target
directory so the app can auto-start the sibling executables:

```sh
pnpm install
pnpm desktop:dev
```

Use `ctlup dev --host NAME` to build the current checkout and install it on a
Linux x64 or ARM64 host. To prepare a bundle for a later install, run:

```sh
pnpm bundles:build
```

Use `ctlup install --channel nightly` or the app's **Nightly** source to select
the published `main` build. `ctlup update` follows the recorded channel.
`pnpm bundles:sync` remains available for packaging and offline selection.
See [local bundles](docs/local-bundles.md).

The `Desktop, control daemon, and remote-agent bundles` workflow builds static
Linux and native macOS remote bundles and desktop packages for x86-64 and ARM64. Main-branch
pushes and manual runs build both; `build_desktop=false` keeps a manual run
remote-only, as used by `pnpm bundles:sync`. Each desktop package contains all
four remote targets and matching local `ctld`, `ctmuxd`, and `ctl-taskd` helpers.
Release bundle IDs are semantic versions; other runs include the source
revision so different development builds never share a remote install
directory. Tag names must match the Cargo and desktop versions as `v<version>`.

Successful component builds on `main` publish bundle archives to GitHub Pages
and advance Nightly. Version tags publish bundles to GitHub Releases and Pages,
and ordinary release tags advance Stable. Clients discover these publications
over HTTPS.
Component publication is independent of desktop installer builds. Desktop
packages and signed standalone Mac helpers remain part of the same workflow.
Temporary Dev builds for PR branches stay in Actions. Existing release assets
and manual notes are preserved. See [release bundles](docs/ci-bundles.md) for
publishing and initial Pages configuration.

When Apple credentials are incomplete, the workflow builds unsigned macOS
desktop packages. Tagged releases identify these downloads with `-unsigned`
filenames and a note about Gatekeeper and Touch ID. Standalone `ctld` and bundled
`ctl` downloads require signing and notarization. Manual runs can request the
standalone helper with `build_ctld=true`. See
[release bundles and Apple signing](docs/ci-bundles.md) for the credential
requirements and release asset contract.

## Use

Run `ctmux workspace` or `ctl workspace` to see local sessions and saved hosts
in one [workspace](apps/tui/README.md#workspace). Press **Tab** to move between
hosts, **Enter** to connect or open a session, **/** to search and **+** to
create a session. Press **Space** on a row or **Ctrl+B** then **Space** in a
terminal to [find actions](apps/tui/README.md#actions) such as renaming a
session. **Ctrl+B d** returns to the overview. Press **?** there to search
shortcuts or **q** to quit.

Open a new persistent session in the TUI, or create one detached for scripts:

```sh
ctmux
ctmux new -s work
ctmux new -As work       # attach if it exists, otherwise create
ctmux new -ds background # detached
```

The standalone `ctmux new` now attaches by default; existing scripts should add
`-d`. The optional `ctmux-tui` launcher remains available.

Without `--name`, `ctmuxd` assigns a short name such as `session-1`, increasing
monotonically for that daemon lifetime. Explicit names remain available for
scripts and stable workflows.

For scripts, `ctl session create` always starts detached. Use `ctl pane list`
to find a terminal ID, then reuse it as the pane moves. Keep the same host
selection on every command. Omit `-H build` for local work.

```sh
ctl -H build session create work --cwd /srv/app
ctl -H build pane list work --json
# Use terminal_id from the list as $id.
ctl -H build pane capture "$id" --lines 50
ctl -H build pane send "$id" 'cargo test' --enter --if-idle
ctl -H build pane watch "$id" --json
```

[Sending pane input](ctmux/cli/README.md#send-pane-input) requires ctmux
1.5.34. Text is literal. `--enter` appends a carriage return. An explicit
send can write alongside a viewer without taking their input lease.
`--if-idle` refuses while the lease is held, including during reconnect.
A running program may still be busy even when nobody holds the lease.
See [session and pane commands](ctl/cli/README.md#sessions-and-panes)
for placement, undo and compatibility with `ctl ctmux`.

List and attach to sessions:

```sh
ctmux ls
ctmux attach -t work
```

A session is a listed root bound to a server-owned view. Each view owns one or
more terminals with independent PTYs and histories. Inspect its layout and use
the returned terminal IDs to split, promote, attach, or terminate a pane:

```sh
ctmux view work
ctmux split <terminal-id>            # side by side
ctmux split <terminal-id> --vertical # stacked
ctmux attach <terminal-id>
ctmux promote <terminal-id> --name scratch
ctmux merge scratch work
ctmux kill-terminal <terminal-id>
```

Splitting inherits the source terminal's known cwd unless `--cwd` is supplied.
Promotion and merging preserve terminal IDs, processes, history, and existing
attachments. `ctmux list` shows roots only; `ctmux kill work` terminates every
terminal in that root. These commands also work through `ctl ctmux`.

With ctmux 1.5.32, use `ctmux move-pane "$tests_id" --below "$log_id"`
to place a running terminal beside a tiled pane on the same daemon.
`float-pane` positions a pane above the grid. `detach-pane` hides it for all
viewers while its process keeps running. Use `dock-pane` to bring it back.
`close-pane` returns a ticket for `undo-close` that lasts up to 60 seconds.
[See the commands and receipt format](ctmux/cli/README.md#arrange-running-panes).

On desktop, open [**Pane actions → Arrange pane…**](apps/desktop/README.md#arrange-running-panes).
Drag the top grip to move a floating pane or its lower-right corner to
resize. **Undo close** stays available after the last pane's tab disappears.
**Terminate pane** stops a process immediately. Closing a desktop tab
disconnects this client. The [TUI command prompt](apps/tui/README.md#rearranging-panes)
also supports placement and undo.

On macOS and Linux, `ctmuxd` observes the managed shell's physical cwd and
foreground job on a background worker, including while detached. The reusable
[`ctmux-process-info`](ctmux/process-info/README.md) crate reads OS process metadata without
shell hooks, arguments, environment, or dotfile changes. Unavailable information
stays unknown; a process name is not a command line or prompt-state report.

Optionally enable richer shell awareness in an interactive shell startup file.
The snippet is inert outside an ctmux-managed session; automatic integration
without startup-file edits is a later step:

```sh
# ~/.zshrc
eval "$(ctmux shell init zsh)"
```

`zsh` reports its cwd, prompt phase, and live editable command buffer. `bash`
reports its shell identity, cwd, and prompt phase; it deliberately does not
claim a reliable live edit buffer on Bash 3.2. Shell-reported cwd takes precedence
over OS observations, preserving logical paths through symlinks. Use either
form of `ctmux state` to inspect a session.

```sh
ctmux state work
ctmux state work --json
```

A program can report [progress and requests for input](docs/program-status.md)
with OSC 7501. The daemon keeps those reports while the session runs,
including when all viewers disconnect. Use a terminal ID to inspect a split.
Desktop extensions can add local indicators while that pane is open.
Treat reported titles and messages as untrusted program output.

Watch [live program activity](docs/program-status.md#watch-live-activity) without
opening a terminal viewer. A new subscription includes current reports, so it
can discover an approval that was already pending.

```sh
ctmux events work --json
ctmux events --terminal <terminal-id> --json
ctl -H build ctmux events --topic status,layout --json
```

With ctmux protocol 1.5.33, [capture a live pane](ctmux/cli/README.md#capture-pane-text)
without attaching. Pass a terminal ID from `view` or `events` to target a
specific split. A session name selects the first pane in layout order.

```sh
ctmux capture-pane work
ctl -H build ctmux capture-pane "$terminal_id" --lines 40 --join-wrapped --json
```

The default reads the active screen. `--lines` can include recent primary
scrollback. Captured text can expose echoed commands or secrets.

`ctmux state` never prints an editable command buffer. The protocol lets an
input-owning GUI request it explicitly, but the initial desktop client
deliberately leaves it redacted.
That redaction applies to shell metadata; normal terminal echo remains part of
the raw terminal stream seen by attached viewers.

Press `Ctrl+B`, then `d` to detach without terminating the shell. Use
`Ctrl+B`, then `?` for TUI shortcuts. End the session explicitly with:

```sh
ctmux kill-session -t work
```

The first normal attachment claims an unheld input lease, so another normal
attachment becomes view-only instead of stealing keystrokes. Request a viewer
explicitly with:

```sh
ctmux attach work --read-only
```

The TUI requests the shared view resize lease and fits the canvas when available.
Use uppercase `I` and `R` after the prefix to take or release input and resize
ownership. Read-only attachment requests neither lease.

With ctmux 1.5.35, explicitly requesting occupied input gives the writer
five seconds to decline by typing or pressing **Ctrl+B I**. An older
writer sees no prompt but can still decline by typing. The requester can
cancel with the same shortcut. [Agents](ctmux/client/README.md#choosing-how-to-take-input)
can also borrow input with a fixed or idle timeout. After a loan starts,
**Ctrl+B I** reclaims input immediately. Typing alone leaves the borrower
in control. Input changes do not affect resize ownership.

For the original single-terminal presenter, use `--raw`. It detaches with
Ctrl+] and resizes only with an explicit `--resize` request:

```sh
ctmux attach --raw work --resize
```

The client starts a per-user `ctmuxd` on demand. The daemon owns the PTY and
continues running after clients disconnect. It exits after its final session
ends. Raw output replay and normalized logical history are bounded and
memory-backed. `ctmuxd` creates paired versioned history/live checkpoints so a
new or reconnecting GUI can reconstruct scrollback and the current screen
without replaying an arbitrarily large journal.
Optional shell-awareness state is memory-only and separate from the raw output
journal. Disk-backed history and restart policies are later milestones.

The `ctmux` desktop app restores its workspace and reattaches previously
attached session tabs on startup. Remote tabs need an existing verified SSH
connection. The app requests typing and resize control independently on startup.
Other clients keep any control they already hold. **Connect host** resumes that
host's selected tab, or its first open tab. **Add existing session**
explicitly discovers one host's inventory and remembers only chosen entries;
opening a session connects on demand. A host is a named machine, independent
of its IP address, hostname, or gateway route. Each host supports one remote
account/environment and multiple named connection methods. **Add host** asks
for the SSH address, a display name, and authentication, then verifies the
connection and automatically saves the named host to `~/.tokn/ctl/hosts.json`.
New addresses start with a method named `SSH`; saved aliases retain their `SSH config` method.
Additional methods and gateway routes are
available in **Host settings**. New-host creation does not modify OpenSSH config.

On Windows, the desktop uses keys available to OpenSSH. When OpenSSH asks
about a new host, compare the displayed fingerprint with one supplied by the
server administrator before choosing **Trust and connect**. OpenSSH records
the approved key in its configured known-hosts file. If a saved key changes,
verify the change with the administrator before updating that file.

If a host uses a saved local VPN, connecting from Windows starts or joins
that VPN before opening SSH. Complete any Tailscale sign-in and retry the
connection. If the proxy closes during setup, check the device and its
configured SSH port. OpenSSH can show `UNKNOWN port 65535` when a proxy
closes, even when the configured port is correct.

Concrete aliases from `~/.ssh/config` and its `Include` files are available in
**Connect host** and session pickers. They appear in the sidebar after connecting;
aliases with remembered work remain visible after restart. Connecting to an
alias does not import its definition. Saving a
customization in **Host settings** creates a saved host with the same identity.
Aliases already represented by a saved method are hidden unless their projected
identity still has workspace references. **Host settings** lets you rename the
machine or methods, add or edit methods, choose the preferred method, and
explicitly **Connect using** another method. New direct methods can optionally
export a managed OpenSSH config entry with **Also save to OpenSSH config**.
**Connect host**, **New shell**, and **Add existing session** start connecting immediately
when the host has one method. Hosts with several methods show a picker with the
preferred method selected by default. Choosing another method connects through
it without changing the preference; **Connect using** starts its named method
directly. Failures never select another method automatically.
Saving settings leaves existing session transports unchanged
until an explicit connection. Session, tab, and port references retain the same
host ID through these changes. Workspace schema 8 moves existing saved hosts and
gateways into `hosts.json`, preserving their IDs and a backup of the workspace.

Online devices from the installed Tailscale client and connected local Tailscale
VPNs appear under **Tailscale · Virtual** in Add host, Connect host, New shell,
and Add existing session. A managed device shows its VPN name. Selecting it
automatically routes SSH through that profile. On Windows the native worker
provides managed discovery without a separate Tailscale installation.
Managed discovery requires `ctld 1.5.23`. It runs in the background and keeps
devices in memory until customized or explicitly saved. Unused devices stay
out of the main sidebar. Online and Offline reflect Tailscale status. Connected
means SSH authentication succeeded. Joining or leaving a local tailnet, opening
Add host and choosing Refresh sessions all refresh discovery. Add host hides
stale device suggestions until the refresh finishes. Saved hosts and remembered
work remain available when devices go offline. Saved Tailscale methods retain
a stable device binding across name/address changes and preserve the host's account
identity. Connections use the existing SSH authentication flow.

The client can be installed as a macOS app without adding it to `PATH`: ctmux checks
`/Applications/Tailscale.app` and `~/Applications/Tailscale.app`, as well as CLI
locations, and forces CLI mode when invoking the app executable. Discovery does
not install, sign in to, or reconfigure Tailscale.

The app records the host's remote environment ID and installed agent/bundle version.
The remote stores its ID in `~/.tokn/ctl/remote-id`. `ctlup` keeps runtime builds
under `~/.tokn/ctl/ctlup/store/runtime/` and records the active build in
`~/.tokn/ctl/ctlup/state/installations.json`. The account's stable commands live
in `~/.tokn/ctl/bin`.
Every method on a host must reach that same environment. Hosts are never merged
automatically because their remote IDs match. Hover over a host heading to see
its last observed version and remote ID.
An older agent offers **Update remote components** before identity discovery.
Authentication uses the command-palette overlay, which also handles destructive
close/restart confirmations and **New Shell** input.
**New Shell** asks for a host (Local first) and an optional working directory.
Blank uses that host's home directory. On Windows, Local also offers a shell
picker. Escape cancels before creation starts, and progress/errors stay in the
overlay. If `ctl-agent` is absent on an SSH host, the app can
install its bundled, checksummed remote components for that user and retry.
Installation shows the current archive or component, a transfer progress bar,
bytes received by the host, and recent transfer speed. Uploads have no overall
time limit while bytes continue advancing; a speed-aware stall watchdog replaces
the old three-minute installation deadline. Authentication prompts pause that
watchdog, and Escape cancels the installation.
Each row and tab carries its host; create, attach, reconnect, and kill
operations use that host's selected connection method without changing session
identity.
It renders shared terminal panes and exposes input and resize ownership separately.
The **Layout** menu defaults to **Resize** when this window owns resize control.
It changes the shared grid to fit the window. Other clients default to **Scale**,
which centers the grid and adjusts text size locally. **Fixed** centers the
grid at the preferred text size. Both local modes preserve rows and columns.
**Take resize control** also enables dragging pane dividers and zooming.
**Release resize control** lets another client take over. Ownership includes
background attachments and verified SSH aliases in the same GUI window.
GUI-created shells receive a daemon-assigned name. Use the **…** menu on a
session row to manage it.

| Action | In this workspace | On the host |
| --- | --- | --- |
| **Close tab** | Closes the tab and keeps the sidebar entry | The session keeps running |
| **Remove from workspace** | Closes the tab and forgets the sidebar entry | The session keeps running |
| **Terminate session** | Removes the session after confirmation | Stops all its panes for everyone |

Closing the app detaches its views and leaves sessions running. See
[workspace persistence](docs/ctmux-workspace.md) for disk storage and migration.

The desktop command palette opens with `Cmd-Shift-P` on macOS and
`Ctrl-Shift-P` on Windows/Linux. The same command registry supplies app-local
shortcuts for creating and switching sessions; only exact registered
combinations are intercepted, so ordinary terminal keystrokes continue to the
PTY.

`Cmd-T` on macOS or `Ctrl-Shift-T` on Windows/Linux opens a tab in the existing
WebView with a new persistent shell in the current observed shell directory.
The command requires a reported or OS-observed working directory. Open tabs
can keep receiving output in the background. Closing a tab detaches its view.

`Cmd-W` closes the active tab. `Cmd-E` asks for confirmation before terminating
the active session for everyone. The Windows/Linux equivalents are
`Ctrl-Shift-W` and `Ctrl-Shift-E`, leaving ordinary terminal control keys
untouched. On macOS these are native application-menu accelerators; `Cmd-Q`
retains its standard meaning and quits the app without terminating sessions.

HTTP and HTTPS links in terminal output open in the default browser with
`Cmd-click` on macOS or `Ctrl-click` on Windows/Linux. Hover a link to see its
destination; ordinary clicks and text selection keep their terminal behavior.
`Cmd-drag` (macOS) or `Ctrl-drag` (Windows/Linux) selects text and copies it on
release, including in fullscreen and mouse-enabled programs. The app draws its
own selection bounds while dragging and clears them on release. Dragging from
a link selects text; clicking it opens the link.

If a terminal disconnects, its last screen stays available for scrolling,
selection, copying, and local shortcuts. Each affected pane shows its connection
state and a **Reconnect** button. Typing requests a quiet reconnect without
replaying the triggering key or opening an authentication prompt. Automatic
recovery uses increasing delays and stops after 30 seconds; typing never resets
that limit. **Reconnect** starts a fresh attempt and can authenticate the host.

## Local and remote control

`ctmux` remains the canonical local session CLI:

```sh
ctmux list
ctmux new -ds development
ctmux attach -t development
```

`ctl ctmux` shares command parsing through ctl's selected target, retaining
detached creation and the single-terminal presenter for local and SSH transports.
The target is local by default; no SSH process or `ctl-agent` helper is involved:

```sh
ctl ctmux list
ctl ctmux attach development
```

Pass global `--host`/`-H` to select a saved ctl host by name or ID, or
top-level `--destination` to connect temporarily to an ordinary SSH destination or
`~/.ssh/config` host alias. Unknown saved names fail with a hint to use
`--destination`; they do not fall back to SSH lookup. Unix clients ask the
per-user `ctld` to establish or reuse an authenticated OpenSSH
control master, then add the app-managed per-user installation to the fixed
remote command's `PATH` before falling back to the remote account's ordinary
non-interactive `PATH`:

```sh
ctl --host workstation ctmux list
ctl --host workstation ctmux new --name development
ctl -H workstation ctmux attach development
ctl --destination my-ssh-alias ctmux list
```

`ctl-agent` has no network listener or application-level pairing state. It relays
the SSH channel to the same user's fixed local `ctmuxd` endpoint. After an
unexpected SSH loss, `ctl` creates a replacement channel and `ctmuxd` preserves
the logical attachment and its leases for 30 seconds by default. An explicit
`Ctrl-]` detach releases them immediately.

### Saved hosts and connection status

```sh
ctl host create
ctl host create work 10.0.0.20 --user alice
ctl host list
ctl host show work --json
ctl host status work
ctl host update work --name office --port 2222
ctl host update office --clear port

ctl host method add office VPN 10.0.0.20 --user alice --vpn company
ctl host method prefer office VPN
ctl host method update office VPN --destination 10.0.0.21
ctl host method remove office SSH

ctl host connect office
ctl host status office --method VPN
ctl host disconnect office
ctl host remove office
```

`host` manages the same saved definitions as the desktop in
`~/.tokn/ctl/hosts.json` (`CTL_HOSTS_PATH` overrides it). Select hosts and methods
by name or stable ID. To save an SSH config alias, use
`ctl host create work my-ssh-alias --ssh-config`. `host list` shows saved
definitions and, on Windows, the built-in `local` and `local-wsl` hosts. These
two hosts have no SSH methods and never need a catalog entry.

`host create` opens a questionnaire when the name or destination is omitted in
an interactive terminal. Scripts can pass `NAME DESTINATION` and connection
flags directly. Creation saves the definition without connecting or saving
credentials. With `--json`, the saved host is written to stdout and prompts go
to stderr. Root `host add` has been removed; `host method add` still adds an
alternate method to an existing host.

`list`, `show`, and `status` observe existing ctld connections without starting
a daemon, connecting, or starting a VPN. Status is per method: `connected`
means an existing SSH control endpoint responds; `disconnected` means no
connection is observed; `paused` means an explicit disconnect; `unknown` includes
the observation error. This is not a remote reachability check. `show` also
includes any previously learned remote identity/version. All three accept
`--json`. On Windows, catalog management is supported and connection status is
reported as `unsupported`; connect/disconnect currently require Unix.

`connect` authenticates the preferred method (or `--method NAME_OR_ID`) and
starts its saved VPN if needed. It opens no shell and installs no remote
component. `disconnect` pauses all saved methods, or just `--method`, using
ctld's existing disconnect policy; active channels may close. It does not stop
the VPN itself. `remove` only deletes the saved definition: remote sessions,
active connections, credentials, and workspace references are retained.

Updates preserve host/method IDs and any pinned remote identity. Omitted
settings stay unchanged; `--clear` accepts a comma-separated list of optional
settings (see `ctl host update --help`). Use `--gateway ID` repeatedly to set an
ordered route through existing saved gateways, or `--vpn ID` to select a saved
VPN. A gateway can also link to a saved host's selected method with
`--gateway host:HOST_ID/METHOD_ID`. In the desktop connection route editor,
choose a **Saved host**, choose its method, then add it as a hop. The link reuses
that method's current route and SSH endpoint; it keeps the selected method even
if the host's preferred method changes. An explicit hop key must be configured
in OpenSSH rather than the method's `identity_file` setting.

Use `host method` to manage alternate routes. The preferred method cannot
be removed until another is selected. Catalog edits use the desktop's lock,
atomic writes, and content revisions; a concurrent edit fails without
replacing it. Reload an already-open desktop to see CLI changes.
When adding a connection in the desktop, leave **SSH host or config alias** blank
to reuse the preferred method's SSH endpoint and settings, then choose the new
route separately. Enter an address to use a different endpoint.

Linked routes expand in place, with at most eight total hops. Cycles and missing
host/method references are rejected; remove dependent links before deleting a
referenced host or method. A VPN inherited from a linked method runs locally when
it is first in the expanded route, or on the SSH host immediately before it.
If that SSH host's agent does not support VPN control, the desktop offers
**Update components on HOST**. It updates the VPN execution host through its
preceding route, verifies its saved account identity before uploading, and retries
the original destination connection.

VPN traffic reuses that SSH host's authenticated connection. If its connection
has closed, reconnect the route to authenticate the SSH host again. A terminal
handshake that closes after account verification reports the final destination;
it does not establish a protocol mismatch. Component updates preserve running
daemons, so an older daemon may still need a manual restart when its sessions
can be ended.

### Experimental SSH mesh

Start a [signed mesh](docs/mesh-groups.md) from an account that already has
verified SSH access to a saved host named `prod`. Install a current `ctl` on
both accounts. Choose a new private recovery file and confirm enrollment.

```sh
ctl mesh create home
ctl mesh add prod --role target --tag linux,vultr
ctl mesh status
ctl mesh ssh prod
```

To [invite a laptop without SSH](docs/mesh-groups.md#invite-a-machine-without-ssh),
run `ctl mesh invite --role control` on the owner and `ctl mesh join --name laptop`
on the laptop. Paste the private invitation and compare fingerprints on both
machines. Joining adds the laptop to the group. SSH access is a separate step.

Group roles separate controllers, targets, replicas, routers and SSH approvers.
SSH private keys, addresses, routes and Tailscale identities stay local.
Use `ctl mesh sync --push` after adding more hosts to update paired members.
The original [unsigned directory](docs/mesh.md) remains available.

### Local diagnostics and audit

Use `ctl logs` for daemon diagnostics and `ctl audit` for connection and credential
activity. Both accept `--failed`, `--limit`, `--json`, and `--path` and read the
shared local history without connecting. See [logging and audit](docs/logging-audit.md)
for record contents, privacy, rotation, and failure behavior.

### Saved SSH passwords

On macOS, `ctl passwords` lists saved SSH credentials and key passphrases.
`ctl passwords show ID` displays metadata only; both support `--json`.
Listing discovers the actual saved Keychain entries without reading secret values
and refreshes their metadata cache. Keychain authorization may be requested.
Missing or invalid metadata remains visible as an unknown entry with a reason;
access failures and inventory limits are reported explicitly.
Human-readable tables use compact `p-` and `k-` IDs alongside names, accounts,
targets or key paths, and state. Use the printed ID with `show` or `remove`;
full IDs remain available in JSON, and unique full-ID prefixes or exact unique
names are also accepted.
`ctl passwords remove ID` confirms removal of one saved entry, or opens a picker
when no ID is given. `ctl passwords clear` previews known entries and confirms
clearing all owned SSH passwords and passphrases, including unindexed older
copies. List/show require helper contract `1.1.4`; remove/clear require `1.1.5`
to revoke reconnect approvals before changing saved secrets. Removal requires an interactive
terminal and preserves key files, host/VPN settings, and never-save preferences.
See [saved credentials](docs/credentials.md) for the shared store's behavior.

### Windows shells and Local WSL

Choose **New Shell → Local** on Windows to select Command Prompt (the
default), Windows PowerShell, PowerShell (`pwsh`), WSL or MinGW Bash. The
same choices work with `--shell cmd|powershell|pwsh|wsl|mingw` when creating
sessions or splitting panes. Install `pwsh` separately if needed. MinGW Bash
uses MSYS2 or Git for Windows. Set `MSYS2_ROOT` for a custom MSYS2 location.

```powershell
ctl shell --shell pwsh
ctl shell --plain --shell powershell
ctmux new -d --name tools --shell mingw
ctmux split <terminal-id> --shell wsl
```

Selecting **WSL** under Local opens one Linux shell in a Windows session.
Choose **Local WSL** (`-H local-wsl`) for a separate session list where new
panes and commands run in the default WSL distribution. The Windows daemon
owns these sessions. A blank directory on Local WSL starts in the Linux home
directory. Use `--cwd` to supply a Linux path.

For both choices, `ctmuxd` tracks the Linux shell's physical working
directory as you change folders, including while detached. **New Tab in
Current Folder** and a default split open in that folder in WSL. The desktop
may show `~` for your Linux home. Copying the folder uses its full Linux path.
This works without shell startup edits or a Linux ctl installation.

```powershell
ctl -H local-wsl shell
ctl -H local-wsl ctmux new -d --name tools --cwd /tmp
ctl -H local-wsl exec -- uname -s
ctl -H local-wsl port add 8080:127.0.0.1:80 --id web
ctl -H local-wsl port list
ctl -H local-wsl port remove web
```

Shells, commands and local TCP forwarding work without a Linux ctl install
or an SSH server. The example listens on Windows loopback port 8080 and
connects to port 80 inside WSL. TCP forwarding uses OpenBSD netcat when
available and falls back to Bash with `cat`. For services that wait for
end-of-input before replying, install OpenBSD netcat in the distribution.

UDP and combined TCP/UDP forwards use the Linux `ctl-agent` to preserve
datagram boundaries. Tasks, VPN management and file previews also need
`ctl-agent` in the default distribution. Install
`ctl-taskd` for tasks, `ctmuxd` for interactive tasks and `ctld` for VPNs.
The Windows client looks for `ctl-agent` in the Linux user's `~/.tokn/ctl/bin`,
`~/.tokn/ctl/current`, then on the distribution's `PATH`.

```powershell
ctl -H local-wsl port add 5353:127.0.0.1:53 --protocol any --id dns
ctl -H local-wsl port remove dns
ctl -H local-wsl task list
ctl -H local-wsl vpn list
```

Use `--destination local-wsl` to select an SSH alias of the same name.

### Shells, commands, and file copies

The native shell command creates a new persistent ctmux session by default.
A named session attaches if it already exists, or is created if absent:

```sh
ctl shell
ctl -H work shell
ctl -H work shell --resume
ctl -H work ctmux --resume
ctl -H work shell --session development
ctl -H work shell --plain
ctl -H work exec -- uname -a
ctl -H work exec -- sh -c 'printf "%s\n" "$HOME"'
ctl --destination 192.168.1.1 shell
ctl --destination user@mymachine.example.com exec -- uname -a
ctl --destination my-ssh-alias shell --resume
```

Use `-H`/`--host` for a saved ctl host name or ID, or a Windows built-in
host. Place `--destination`
before the subcommand; it accepts an IPv4/IPv6 address, DNS name, or SSH-config
alias, with an optional `user@`
prefix. It uses OpenSSH configuration and bypasses the saved host catalog even
when a saved host has the same name. It does not save a host definition.
`--destination` conflicts with `--host` and `--method`; `--method` selects a
saved host's connection method. `--remote-platform` works with either target
selector. Omit both target selectors for local operations.

Persistent `ctl shell` uses the shared ctmux TUI over local or SSH connections.
Its bottom banner shows connection and history status. Mouse wheel or trackpad
scrolling opens retained history; Esc returns to live output, and Ctrl+B d
detaches. The banner stays outside scrollback.

Use `--resume` to choose a running session without creating another one. It
opens the session manager before attaching; an empty host creates one new shell.
For `ctl shell`, it excludes `--session`, `--plain`, `--shell` and `--cwd`.
Standalone `ctmux --resume` and `ctl ctmux --resume` open the same manager;
they cannot be combined with another ctmux subcommand.
Inside a shell, Ctrl+B s/w or `:list-sessions` opens the same manager. Enter
opens a session, `n` creates one, `r` renames it, and `x` confirms termination
of the whole session for every viewer. Renaming requires ctmux 1.1.20 and
preserves its IDs, panes, processes, and history. Use
`ctl -H work ctmux rename-session -t development build` for a scripted rename.
Leave a new session's name empty and press Enter for a unique automatic name
such as `session-1`. Blank creation names use automatic naming; rename still
requires a nonempty valid name.

`--plain` opens an ordinary shell. `exec` runs once without allocating a PTY,
streams stdin/stdout/stderr, and returns the command's exit status. Unix exec
arguments are quoted individually; explicitly invoke `sh -c` for shell syntax.
The default target is local. Persistent remote shells require `ctl-agent` and
`ctmuxd` on the destination, as with `ctl ctmux`; plain SSH operations need only
the remote SSH service.

When `ctl` recognizes a missing or outdated agent on a Unix host, it prints a
`ctlup install` command. Run it from macOS, Linux, or Windows x64, then reconnect. The
updater verifies any saved machine ID, uses the selected SSH route, and shows
download and installation progress. It preserves running daemons.
`CTL_REMOTE_BUNDLES_DIR` supplies explicit build files. Use
`ctlup dev --host NAME` to build from a checkout for a Linux x64 or ARM64 host.
`ctlup release show --channel nightly` reads publication metadata without
opening SSH or downloading binaries. `ctlup update --check` checks the tracked
installation for an available update. The updater resolves the current publication
before using its verified download cache. Running services keep their leased builds.
Published schema-3 bundles include `ctl` and `ctmux` alongside the four services.
The remote account can run `ctl who` to list active ctl service connections and
`ctmux clients` to list terminal viewers. Schema-2 and schema-3 bundles verify
archive and binary checksums, component advertisements, and shared contracts.
Installation preserves running
owners; restart remains separate. See [remote setup](docs/remote-mvp.md).

`ssh` and `scp` accept the system OpenSSH command syntax. A destination such as
`work` selects the same saved ctl host used by `-H work`:

```sh
ctl ssh work
ctl ssh work 'uname -a'
ctl scp ./file.txt work:/tmp/
ctl scp work:/tmp/file.txt ./
ctl --method vpn ssh work
ctl -H work --method vpn shell --session development
```

Saved hosts use their preferred connection method unless `--method` selects a
method name or ID. Duplicate names are rejected; use a stable host ID instead.
`user@work` overrides the saved account. Saved names take precedence over
matching SSH-config aliases. Unknown destinations retain normal OpenSSH lookup.
Ctl-specific flags go before `ssh`/`scp`; everything after those subcommands
belongs to OpenSSH, including the remote command's flags. These compatibility
commands take their destination positionally and reject ctl's `--host` and
`--destination`; their saved-host-first lookup is unchanged.

On Unix, ordinary saved-host SSH/SCP sessions reuse the exact ctld master,
including VPN/SOCKS routes. The saved VPN is started when needed; Tailscale
device bindings resolve their current address. Explicit connection/configuration
options such as `-i`, `-p`, `-F`, `-J`, `-S`, or transport-related `-o` options
use OpenSSH directly with saved defaults instead of silently borrowing an
incompatible master. Explicit proxy options override the saved route.
`ssh -G` resolves settings without opening SSH or starting a VPN. SCP uses ctl
as its SSH subprocess, retaining OpenSSH's paths, progress display, and transfer
protocol; an explicit `scp -S` selects the user's own transport instead.

Host settings are shared with the desktop in `~/.tokn/ctl/hosts.json`.
`CTL_HOSTS_PATH` selects another host file for the CLI. `CTL_VPNS_PATH`
selects another VPN file for both clients. The default is
`~/.tokn/ctl/vpns.json`. These commands leave SSH config unchanged.

### Managed port forwards

```sh
ctl -H work port add 8080:127.0.0.1:80 --id web
ctl -H work port add 5353:127.0.0.1:53 --protocol udp --id dns
ctl -H work port add 9000:127.0.0.1:9000 --protocol any --id service
ctl -H work port list
ctl -H work port remove web
ctl --destination my-ssh-alias port add 8080:127.0.0.1:80 --id temporary-web
ctl --destination my-ssh-alias port remove temporary-web
```

`port add` connects as needed and returns after ctld starts the listener.
`--protocol tcp` is the default; `udp` forwards datagrams and `any` binds both
TCP and UDP on the selected local port. Lists show each rule's protocol.
The desktop discovers TCP and UDP endpoints and defaults a new rule to the
selected endpoint's protocol, with an **Any (TCP/UDP)** creation option.
UDP and Any require ctld protocol `1.2.17` and an updated remote `ctl-agent`
implementing `ctl_forwarding 1.0.2`. Existing TCP rules remain compatible.
Each UDP rule uses one SSH session, multiplexing up to 64 local peers onto
separate remote UDP sockets. Peer associations expire after 60 seconds without
traffic in either direction; bounded packet queues discard excess UDP traffic.
Without `--id`, repeating the same protocol and local and remote endpoints on the same
connection method reuses the existing forward ID. An explicit `--id` selects
that record for updates and removal.
Forwards outlive the CLI process and remain in ctld's runtime registry until
removed or the daemon exits; they are not saved across daemon restarts. Bind
addresses are loopback-only, defaulting to `127.0.0.1`. Bracket IPv6 addresses,
for example `[::1]:8080:[2001:db8::2]:80`. Add/list support `--json`.
List/remove select the chosen connection method; use the same `--method` when
managing a forward created on a nonpreferred route. The desktop Ports refresh
also discovers these runtime forwards and can stop them without making them
persistent workspace entries.

For SSH hosts, Windows clients use the same commands through ctld-owned local listeners. Each
forward has a native SSH health connection, and each accepted TCP connection gets
its own `ssh -W` stream. Authentication uses preconfigured system OpenSSH keys or
agent access without prompts. SSH aliases, endpoint overrides and proxy routes
are retained; unrelated configured forwards are suppressed. These connections
use Windows Job Objects for lifetime ownership and do not require ControlMaster.

If the local address is already occupied, the error identifies that address. Reuse or stop the existing listener through
its owning daemon/application, or select another local port. Development and
normal ctld instances have separate forward registries; an occupied port is never
adopted or cancelled across those registries.

## Managed VPN

Manage OpenConnect, OpenVPN and Tailscale through `ctld`. It starts one
`vpnd` per connection, with a loopback SOCKS5 endpoint. For a VPN on an SSH
gateway use `ctl --host GATEWAY vpn list`, `start` or `stop`. Release bundles
include the workers. On Windows only OpenConnect needs WSL.

See [setup, migration and credential storage](docs/vpn.md) before upgrading.
Existing profiles are encrypted on first load. Sign in once to enroll your
Tailscale device on each host.

```sh
ctl vpn create
ctl vpn list
ctl vpn start NAME_OR_ID
ctl vpn stop NAME_OR_ID
```

`create` opens an interactive questionnaire. For OpenVPN, it imports a
self-contained `.ovpn` client profile and checks whether separate credentials
are required, optional or already embedded. It masks
password input and saves the profile privately to
`~/.tokn/ctl/vpns.json`, shared with the desktop VPN page. Use `CTL_VPNS_PATH` to
select another file. Creation works offline. Cancelling leaves the file unchanged.

`list` combines saved VPN profiles from `~/.tokn/ctl/vpns.json` with local
connections. It prints name, provider, state, server or tailnet, username, SOCKS5
endpoint and VPN ID. Listing never starts `ctld` or a VPN. A saved profile with
no runtime connection appears disconnected when inventory is complete and
unavailable when the daemon cannot be checked. Runtime connections without a saved profile also appear.

`start NAME_OR_ID` connects an existing saved profile, starting `ctld` when
needed. An exact stable `connection_id` takes precedence over a name; names must
match exactly and identify a single profile. Use the ID from `list` when names
are duplicated. Start reads the protected credentials and reuses an existing
connection on this broker or launches a new worker. After a restart, connect
again and use the newly reported SOCKS5 endpoint. Omitting the selector opens
a profile picker in an interactive terminal. Scripts must supply it.

Tailscale prints a browser sign-in link when needed. Starting the same saved
profile retains its device identity and login. The creation questionnaire asks
for an optional hostname and whether to accept advertised subnet routes.

Multiple VPNs can run independently. Stop accepts a saved profile's exact ID or
unique exact name, or a runtime VPN ID from list. With a current daemon, omitting
it opens a picker of local connections in an interactive terminal. Older daemons
support only one local connection, so an omitted selector uses their untargeted
stop directly. In scripts, an untargeted stop requires at most one local
connection. All five commands support `--json`.
Create remains interactive and returns only saved metadata, with prompts on
stderr. List JSON includes merged `entries`, raw runtime `connections`, capability
fields, and discovery warnings. If the saved catalog
cannot be read, runtime entries remain available with `profile_warnings`.
Saved metadata excludes passwords, OpenVPN configuration contents, and URL
credentials, paths, queries, and fragments. Start launches `ctld` if needed.
Stop ends the selected worker and its proxy. It leaves `ctld` and unrelated
connections running.

To delete a saved profile, run:

```sh
ctl vpn remove NAME_OR_ID
```

Remove selects an exact saved profile ID before a unique exact name. Omitting
the selector opens a saved-profile picker. It always requires interactive
confirmation, defaulting to No. There is no `--yes` bypass. Cancelling makes no
changes and skips the daemon check. Stop unneeded remote instances on their
gateways while those routes are available. Remove or replace references in
all saved host methods, including alternatives. Deletion requires readable
host settings, complete local inventory and a stopped local VPN. Removal retains the
Tailscale device identity and never starts or stops a daemon or VPN.

## Managed tasks

Tasks support local and SSH background commands and interactive terminals on
Unix and Windows. Registered-task definitions and the latest run metadata persist in ctl-taskd.
Background stdout and stderr use a bounded in-memory log; interactive input and
output stay in ctmuxd.

Reusable local definitions are shared by the CLI and desktop, separately from
registered tasks. Save to the current project or explicitly use the global catalog:

```sh
ctl task save build -- cargo build
ctl task definitions list
ctl task definitions show build
ctl task create app-build --from-definition build --start
ctl task save shell --global --mode interactive -- bash
```

The desktop Tasks sidebar selects Global or a project directory. Saving checks
the original definition revision; concurrent edits keep your draft and report a
conflict. See [shared task definitions](docs/task-definitions.md) for paths,
scope selection, updating definitions, and workspace migration.

```sh
ctl task create api --cwd ./service --start -- cargo run
ctl task list
ctl task show api
ctl task start api
ctl task logs api
ctl task logs api --follow
ctl task stop api
ctl task restart api
ctl task remove api
```

Interactive tasks use `--mode interactive` and attach through ctmux:

```sh
ctl task create shell --mode interactive --start -- bash
ctl task attach shell
ctl task stop shell
ctl task restart shell
```

Use `cmd.exe /D /Q` instead of `bash` for a Windows command shell. Taskd manages
the run; ctmuxd owns its process and PTY (ConPTY on Windows). `ctl task show`
also reports the session ID for `ctl ctmux attach`. `ctl task logs` applies only
to background tasks.

Global `--host` selects a saved remote target for task registration, lifecycle,
logs, and interactive attachment. Use `--destination` for a temporary SSH
destination instead, and keep the same selector throughout the workflow:

```sh
ctl --host workstation task create api --cwd /home/me/service --start -- cargo run
ctl --host workstation task list
ctl --host workstation task logs api --follow
ctl --host workstation task create shell --mode interactive --start -- bash
ctl --host workstation task attach shell
ctl --host workstation task stop shell
ctl --host workstation task remove shell
```

Task requests use the same fixed managed-directory `PATH` prefix and
`ctl-agent connect --service task` command as ctmux connections.
Interactive attachment opens a separate ctmux channel to that same host; remote
socket paths in task metadata are never opened on the client. A local create
defaults to the caller's working directory. A remote create defaults to the
remote user's home; `--cwd` names a remote path, with relative paths resolved
against that home.

Interactive runs survive ctl-taskd restart and are reconciled with the same ctmuxd
instance. Ctmuxd retains exit results until ctl-taskd records them. Replacing or
losing ctmuxd fails the affected runs; ctl-taskd does not automatically recreate
them. Starting and restarting remain explicit operations.

Task clients and daemons negotiate published contract `1.0.4`. Product release
versions are independent; compatible implementations can come from different
releases. See [protocol versioning](docs/protocol-versioning.md). SSH task routing additionally requires
the matching gateway and SSH forced-command allowlist; rebuilding the Docker
target updates its bundled services and command-line clients. Automatic restart policies remain pending.
The desktop task interface currently manages local tasks.

On Unix, background tasks run in their own process group. Stop first sends a
termination signal to the group and escalates if it does not exit.

Windows background tasks use owner-restricted local named pipes and Job Objects.
Stop terminates the entire process tree; ctl-taskd exit also terminates its jobs.
Task completion follows the root process and cleans up remaining descendants.
Task state defaults to `~/.tokn/ctl/taskd` on every platform. Unix directories
use owner-only permissions; Windows files inherit directory ACLs. Custom data
directories should be private to the user.

Architecture and protocol details are in [`docs/architecture.md`](docs/architecture.md)
and [`docs/ctmux-protocol.md`](docs/ctmux-protocol.md). Numbered
[`design proposals`](docs/proposals/README.md) record feature intent and major
ownership boundaries. The remote setup is in
[`docs/remote-mvp.md`](docs/remote-mvp.md).
The [Windows CI exploration](docs/windows-ci.md) records verified compilation
boundaries and native tests for background tasks and ConPTY sessions. The
Windows desktop backend and native shell metadata remain separate work.

### Windows SSH hosts

Enable Windows OpenSSH Server with its default `cmd.exe` shell. Install the
managed Windows x64 components over SSH using `ctlup`, then connect. In the
desktop, choose **Windows** under **Server platform** when adding
the host or editing its connection method. The app saves the platform and uses
your existing OpenSSH configuration and credentials.

```sh
ctlup install --host windows-host
ctlup install --ssh windows-ssh-alias --remote-platform windows
ctl --host windows-host --remote-platform windows ctmux new --name development -- cmd.exe /D /Q
ctl --host windows-host --remote-platform windows ctmux attach development
ctl --host windows-host --remote-platform windows task list
ctl --destination windows-ssh-alias --remote-platform windows task list
```

SSH prefers the managed `ctl-agent.exe` under the Windows user's `.tokn\ctl\bin`.
Existing installations of the agent and its companion executables on `PATH`
remain usable. The gateway relays the selected
user-owned data pipe and starts its companion daemon when absent. The daemon
breaks away from the SSH job so its sessions or tasks survive disconnects.
PowerShell and custom SSH shells are not covered by this implementation.

The SSH gateway is named `ctl-agent` (`ctl-agent.exe` on Windows), reflecting
its per-connection lifetime. CLI and desktop service channels use the stable
`ctl-ssh-identity` marker, negotiate identity, then negotiate the selected service's
published contract. Update the
client, remote executables, and any SSH forced-command configuration together.

### Exited sessions

The desktop and TUI retain final terminal output after an exit or confirmed
missing-session response. Press a key to dismiss the ended pane or session;
transport outages continue to reconnect.

Dismissed and deleted sessions are stored on the client device until deleted.
The current screen and recent history appear first; older retained remote
history downloads in the background. Local history mirrors the remote bounded
window, and unavailable or incomplete history is marked visibly. Existing
archives remain readable.

Archives contain locally retained text; they remain available when the host is
offline, and do not revive a process. Open **Archived** in the desktop Sessions
sidebar, use **Ctrl+B A** in the TUI, or run `ctmux archives` followed by
`ctmux archive SESSION_ID`. Desktop and TUI maintain separate local archives.
Paged history uses published contract `1.1.14`; peers selecting `1.0.13`
continue to receive complete inline history.
Reading existing local archives does not require a connection or upgrade.

### Tests and CI

See [the testing guide](docs/testing.md) for the shared local/CI check command,
pinned toolchains, platform coverage, and integration-test synchronization rules.
