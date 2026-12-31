# ctmux app

The desktop client for local and SSH-connected daemon-owned `ctmux` terminal
sessions. It uses Tauri 2, React/TypeScript, and xterm.js.

Connection indicators distinguish observed SSH availability, active terminal
attachments, and last-known session activity. See the
[state definitions and transition rules](../../docs/connection-state.md).

## Display language

Open **Settings → Language** to pick **System**, **English**, or **简体中文**.
System follows the first supported system language and falls back to English.
Language changes apply immediately, and the app remembers the selection.

Add app messages to the matching catalogs in
`src/features/i18n/catalogs/en` and `src/features/i18n/catalogs/zh-Hans`.
Keep the same message IDs and ICU argument names in both. Run
`pnpm desktop:check` from the repository root to validate the catalogs.

## About and component versions

Open **About ctmux** from the info button, command palette, or macOS app menu.
The page shows the app version and UTC build time, followed by one row for this
computer and each saved SSH host. The desktop executable also accepts `--version`
and `--build-info`. The latter prints the build metadata as JSON.

**Check installation** reads the selected runtime. **Sync** follows
that machine's recorded source. **Install from…** lets you choose a source.
Expand **Components** for the local `ctld`, `ctmuxd`, and `ctl-taskd` versions and
protocols, and `ctl-agent`/`ctmuxd` metadata observed on active remote terminal
connections. Separate SSH and VPN ctld owners appear separately when configured.
Running versions are compared with this app's component build. Each component
uses one row with its version, status, and available action. Select the
component name to inspect full build identities and protocol contracts. When
the running service and selected executable differ, their builds appear
separately.

**Outdated** means a lower comparable release version. **Different build** marks
different source fingerprints without claiming which is newer. **Protocol
mismatch**, **Build not reported**, **Build unverified**, and **Not running**
remain distinct. Legacy processes keep their known versions and protocols visible;
a missing build is never inferred from the installed executable. Refreshing About
does not start services, connect hosts, deploy remote components, or detach
terminal sessions. A disconnected host's saved metadata is not presented as a
live version.

Each supported daemon row offers **Restart**, with a replacement check and an
impact confirmation. The replacement's build and protocols are verified afterward.

- `ctld` stops its owned port forwards, releases its VPN heartbeat interests, and
  can interrupt SSH connections. A shared VPN remains available while another
  daemon keeps it alive, then expires after its heartbeat timeout. Surviving SSH
  masters can be reused after restart.
  Saved VPN profiles and Tailscale identities remain available for reconnecting.
- Local and remote `ctmuxd` restarts end all of that daemon's terminal sessions,
  including other clients and interactive tasks. Runtime options return to the
  replacement's defaults.
- `ctl-taskd` refuses while tasks are running and preserves its storage, definitions,
  history, and terminal-daemon endpoint.
- `ctl-agent` offers **Reconnect** for the matching app transports across windows.
  Remote terminal processes remain running; the new connections verify identity
  and report the actual agent build.

Preparations expire without changing the daemon. Remote preparation uses an
existing authenticated SSH connection. An older remote agent must be updated
before it supports prepared daemon restarts; older ctld owners without lifecycle
support require a manual restart once. Unavailable or incompatible replacement
helpers are rejected before shutdown. Restarting uses the selected installed
helper and does not install a newer build.

## VPN connections

Open **VPN** in the sidebar and choose **Add connection**. You can save a new
OpenConnect or OpenVPN profile even when the container engine is offline.
To connect, start Docker or Podman on the machine running the VPN, using the
same account and engine as `ctld`. Run the build command for your provider
from a ctl source checkout on that machine. Expand **Container setup** to find it.

| Provider | Profile settings | Setup on the VPN machine |
| --- | --- | --- |
| [OpenConnect](../../docker/openconnect/README.md) | Enter the Array Networks HTTPS server, username and password. Choose the authentication method and an optional SSH connectivity check under **Advanced options**. | `./docker/openconnect/run.sh build` |
| [OpenVPN](../../docker/openvpn/README.md) | Import a self-contained TLS client `.ovpn` file up to 24 KiB. Include certificates and keys inline. The editor checks the file before requesting any separate login. | `./docker/openvpn/run.sh build` |
| [Tailscale](../../docker/tailscale/README.md) | Set an optional device name and choose whether to accept subnet routes. Sign in before saving. | The engine downloads the pinned image on first use. Each VPN machine keeps its own device identity in a volume. |

### Connect and recover

- The switch and activity dot show connections held by the local daemon.
  Turning the switch off releases that connection. The proxy can keep running
  for about 15 seconds or longer if another daemon uses it. Switch the profile
  back on to join a compatible running proxy or start a new one. Closing the app
  leaves `ctld` running. A profile remains available after container removal.
- For Tailscale, choose **Sign in with Tailscale**, finish in the browser,
  check the account and tailnet, then choose **Save connection**. Use **Open
  browser** to try again. If your tailnet requires device approval, wait for
  approval. If another profile takes the name during sign-in, change the
  connection name and save again. The signed-in device and subnet settings
  stay the same. A failed save keeps the signed-in draft available. Cancel releases
  it and removes its unused local identity when safe. If **VPN cleanup pending**
  appears, wait for the container to stop and choose **Retry cleanup**.
  Closing the dialog retries cleanup in the background for up to 25 seconds.
- Select a profile name to see details below the list. Press Enter on the name
  to move into the details, then Escape to return. For profiles that also run on
  gateways, **This device** identifies the local settings. Copy the current
  SOCKS5 endpoint only when connected. Its loopback port can change. Applications
  using the proxy follow the container's routes. System routes stay unchanged.
- **Status unavailable** means the latest check could not verify the connection.
  Check the engine and refresh VPN status. If a provider or targeted disconnect
  requires a newer daemon, update the components where the VPN runs. Rebuild
  a missing or incompatible image there, then try connecting again.

### Use a VPN in an SSH route

Select the profile in **Connect through**. A first VPN step runs locally.
A VPN immediately after an SSH hop runs under that hop's account. Connecting
the host prepares the route in order and sends the selected settings over
SSH. The remote SOCKS5 endpoint belongs to the gateway. Cancelling the SSH
attempt leaves shared VPNs running.

For a remote VPN, find **VPN on gateways** in the profile details or open the
host's route editor. Choose **Check VPN status** for the intended gateway.
The app queries that route only on request. It checks the account identity
returned by the gateway before connecting, joining, signing in or disconnecting.
If the gateway daemon is stopped, **Connect** starts it. If the identity
changes, the action stops. If a connection
attempt asks for Tailscale login, sign in on the named gateway, then choose
**Retry** to resume the same SSH route. For older errors without a gateway
name, check the route in the editor first.

### Edit or delete a profile

Review **Saved routes** for host methods, linked routes and forwards on preferred
methods. **Open tabs** shows the routes those tabs opened with, which may differ
from the current settings. Disconnect remote instances you no longer need
before changing the routes. Use the connection's actions menu to edit or
delete. Both require a complete local status check and a stopped local
container. To delete, first replace or remove the profile from every saved
host method, including alternatives. Deleting the profile leaves Tailscale
volumes and device registrations intact.

The CLI and app share the private `vpns.json` settings file. `CTL_VPNS_PATH`
selects another file. Protect it and imported files as secrets. They can
contain passwords and private keys. The app reads saved profile metadata
without returning stored passwords or OpenVPN file contents to the editor.
Leaving the OpenConnect password blank while editing keeps it. Importing an
OpenVPN file with inline login details replaces separate credentials. Choose
**Keep saved configuration** to discard a replacement file without losing
the rest of your edits.

Signed development uses its persistent per-worktree daemon. Set
`CTLD_VPN_SOCKET_PATH` to select another VPN daemon. The default follows
`CTLD_SOCKET_PATH`. Use `ctl vpn list` with the same selection to inspect
owned and shared connections.

## Develop

From the repository root, install the workspace dependencies and start Tauri:

```sh
pnpm install
pnpm desktop:dev
```

On macOS, this uses the signed helper launcher by default. Complete the
[local provisioning setup](../../README.md#build) once before launching.
Linux and Windows use ordinary native Tauri development.
The root launcher starts Vite on an available port and gives Tauri the actual
URL. Hot reload uses the same port, and Vite keeps it through config reloads.
An existing frontend does not block another launch.

On macOS and Linux, Tauri builds `ctld`, `ctmuxd`, and `ctl-taskd` before every native
launch, including Rust hot reloads. The Cargo runner preserves the selected
target, profile, and output directory. On Windows, helpers are built once at
development startup. `pnpm --filter ctmux-app dev` starts only the frontend; `pnpm daemons:build`
rebuilds local daemons separately. Ordinary development does not replace an
already running daemon; `ctld` uses protocol-specific sockets, and rejects an
incompatible helper executable before starting it.

All commands below run from the repository root. The desktop package keeps
the standard Tauri/Vite scripts: `dev` starts Vite, `build` builds the frontend,
`preview` previews that build, and `tauri` invokes the Tauri CLI. Provisioning,
signing, daemon and bundle commands, checks, and tests live at the root.
Root `pnpm desktop:dev` starts the frontend and configures `tauri dev` on every
platform, adding helper signing and supervision on macOS. Direct
`pnpm --filter ctmux-app tauri dev` retains the template's fixed port.

Development startup also performs a local-only bundle preflight. It warns but does
not block local or already-provisioned SSH work when remote install bundles are
absent. Choose **Build from checkout** in the component update dialog to
build the working tree for a Linux x64 or ARM64 host. To prepare that bundle
for a later install, run:

```sh
pnpm bundles:build
```

The result lives in `target/development-bundles/x86_64-unknown-linux-musl` and
contains the four services plus the `ctl` and `ctmux` commands. Automatic remote
updates use the app's configured publication channel. About and Update
components can check Nightly for the latest published `main` build or Stable for
a release.
`pnpm bundles:sync` remains an explicit CI-resource packaging/offline tool.

The app may also use the path in `CTMUXD_BIN`. A saved host represents a named
machine with one remote account/environment. Addresses and gateway routes are
named connection methods on that host. **Add host** guides you through
`[user@]hostname[:port]` (or an SSH config alias), a display name, **Connect through**,
and authentication. **Direct** is selected by default and uses the host's SSH
settings. You can instead select a saved VPN or an existing SSH/SOCKS5 gateway.
A selected VPN starts automatically when you connect the host; its saved ID
keeps the route valid when its randomly assigned port changes. If that VPN is
missing or cannot connect, the host connection fails without a direct fallback.
Cancelling a host connection leaves the VPN available to other hosts; use the
VPN page to disconnect it. After verification, the app saves the named host and
its first `SSH` method in `~/.tokn/ctl/hosts.json`. Display names may contain
spaces; they are independent of SSH aliases. No storage-choice step or implicit
OpenSSH config write is involved.

Concrete aliases discovered from `~/.ssh/config`, including its `Include`
files, are grouped under **SSH config · Virtual** in Add host, Connect host,
and session pickers, separately from **Saved hosts**. They enter the
sidebar after a successful connection; hosts with remembered sessions, tasks,
or forwards remain visible after restart. OpenSSH continues resolving their
connection settings. Connecting does not save their definitions; saving a customization
from **Host settings** creates a saved host with the same ID. A saved pure alias
method suppresses an otherwise-unused duplicate projection. Missing aliases
with workspace references remain visible as unavailable; restoring the alias
restores access without losing session or task references.

To connect to a Windows SSH server, select **Windows** under **Server platform**
in Add host or when editing a connection method. The setting is saved with the
method. Existing methods default to Unix. Use the server's default `cmd.exe`
SSH shell. For first-time setup, choose **Install remote components** when connecting,
then reconnect. For a saved host, choose **Update components** in Host settings
or About. Published updates use verified local files when available and let
the Windows host fetch missing files. If the host cannot fetch them, the app
uploads them over the selected SSH route. The account's `ctlup.exe` verifies
and activates the build. Inspect running components and restart daemons
directly on the Windows host. The Windows desktop app supports component
updates on Windows SSH destinations.

The connection-method editor supports direct SSH, saved VPNs, optional
identity-file paths, and ordered routes through reusable gateways. **Verify and save** verifies the
remote environment and saves the method in the host catalog. For a new direct
method, **Also save to OpenSSH config** optionally exports a managed `Host`
block after verification. This option is off by default and unavailable for
existing config aliases, VPNs, or gateway routes; the saved method remains in the
host catalog. OpenSSH requests host-key confirmation, passwords,
passphrases, or interactive responses through the quick-input overlay. If
`ctl-agent` is missing, packaged builds can install the matching
checksummed `ctl-agent`, `ctmuxd`, and `ctl-taskd` bundle for the remote user. Custom
command paths are not supported. Each development commit has a distinct bundle
ID, so a remote host cannot silently retain an older build with the same app
version. App-local connection settings are supplied to OpenSSH as fixed
arguments; methods based on an existing SSH config alias retain that alias.
On macOS, SSH passwords and verified identity-file passphrases use separate
entries in the device-local, Touch ID-protected Keychain. Password entries are
scoped to the host route and prompt; passphrases are bound to the canonical key
path and verified file version, so multiple hosts can reuse the same key. The
private key stays in its file. `ctld` is the only component that accesses
Keychain, either as the running connection daemon or as the signed one-shot
helper used by **Credentials**. That page lists identity files and saved metadata
and supports verified Save/Replace and individual Forget actions. It never
reveals saved secrets or deletes identity files. See
[credential management](../../docs/credentials.md).

On macOS and Linux, connection methods have a **Use SSH-config master** checkbox
in **Host settings → Edit connection method**. It defaults on for **SSH config · Virtual** methods and
off for direct and Tailscale methods. VPN and SOCKS5 routes always use a private
master so an existing direct connection cannot bypass the selected route.
Checked methods honor the destination's effective
`ControlMaster`, `ControlPath`, and `ControlPersist` settings, including `Include`
and `Match` rules. Unchecked methods use ctmux's private master while retaining
their alias and other SSH settings. The choice and alias origin are retained per
method in `hosts.json` when the host is saved or customized; older saved methods
keep their defaults. Verification uses the selected mode, and an explicit
connection applies it to remembered sessions. An existing configured master can be reused even
with `ControlMaster no`. If no usable control path is configured, or sharing is
disabled and no master is running, ctmux uses its private master with a five-minute
idle lifetime and protocol keepalives that detect an unresponsive server after
roughly thirty seconds. Existing and configured shared masters keep their current
policy. For
`ControlMaster ask` or `autoask`, start the alias in a terminal first so its
master retains a working helper for sharing confirmations; ctmux can then reuse it.

Open **… → Host settings** on the host row to rename the machine or its methods,
add or edit a connection, remove a method while retaining at least one, or
**Make preferred**. **Connect host**, **New shell**, and **Add existing session** use
the current saved preferred method. **Connect using**
chooses a specific method for the current connection without changing that
preference; there is no automatic fallback. Saving names or preferences does not
connect. Adding or editing a method verifies its endpoint before saving, but
does not switch an existing session's transport. Use an explicit connection to
apply that route to the host's remembered sessions.

Remote host rows show live **Connected**, **Connecting**, **Disconnected**, or
**Error** status. Hover the status to see active connection methods or diagnostics.
**… → Disconnect** closes ctmux's channels for the host's saved and active
methods and pauses its forwards. It stops private masters, but leaves configured
masters and other applications' channels under OpenSSH's lifetime policy. Port
forwards through a configured master use local listeners owned by ctmux, so
disconnecting cannot remove another application's forward. Remote shells and tasks keep running, and tabs,
credentials, and saved forwarding preferences are retained. Use **Connect host**
to resume. Other ctmux windows using those methods also disconnect. Status and manual
pauses are runtime state; status checks never authenticate or start `ctld`.

All methods on a host must reach its verified account-owned ctl environment.
Use a separate host for another account. Matching remote IDs never merge saved
hosts automatically. Renaming a host or changing methods preserves session,
tab, task, and port-forward ownership through the stable `host_id`.
Existing WebView host settings migrate automatically after a successful disk write.

**Tailscale · Virtual** lists online devices from the installed Tailscale client
and connected local Tailscale VPNs in Add host, Connect host, New shell, and
Add existing session. Managed devices show the saved VPN name. Select one and
choose the SSH user to connect through that VPN automatically. On Windows, a
managed container in WSL works without a separate Windows Tailscale installation.
Connecting or disconnecting a local profile refreshes the device list. Discovery
does not block workspace startup, contact remote SSH servers, or save discovered
definitions. A device enters the sidebar after connection or when it has remembered
work; naming/saving it through Add host or customizing Host settings creates a
saved definition. Each Add host opening refreshes discovery and hides stale
Tailscale suggestions while loading. If a refresh starts while you enter SSH
settings, Add host keeps your choices and checks the device before connecting.
It uses the latest address only if the same device is online through the
selected VPN. Press Escape to cancel. Refresh sessions also refreshes devices.
Saved hosts and remembered work remain available when devices go offline. Online/Offline
details describe Tailscale presence, separately from the host's SSH connection status.

Discovery checks `PATH` and standard app/CLI installation locations. On macOS this
includes `/Applications/Tailscale.app/Contents/MacOS/Tailscale` and the equivalent
under `~/Applications`, with `TAILSCALE_BE_CLI=1`; no shell alias or PATH change is
required. Missing, stopped, signed-out, or unresponsive clients produce a message
in the host selectors while local and saved hosts remain usable.

Saved methods bind to the Tailscale device ID, resolving its current address for
new connections without changing active session transports. A missing device stays
unavailable until discovery finds it again. On restart, only tabs and forwards
that depend on a missing device wait for its first lookup. This includes linked
SSH hops. A previously attached tab can reattach only through a verified,
connected host with the same route. If a device is still missing, check the
device's original VPN or installed Tailscale client, refresh hosts, then
reconnect explicitly. Managed discovery requires `ctld 1.5.23` and only
queries the local daemon. It never starts a VPN, opens an SSH connection, or
signs in to the installed client.
Connections use ordinary SSH over the
tailnet, including the usual SSH user/config and credential settings; browser
approval for Tailscale SSH check mode is a separate follow-up.

Saved host definitions and reusable gateways live in `~/.tokn/ctl/hosts.json`;
sessions, tabs, tasks, forwarding, and observed remote identities live in
`~/.tokn/ctl/workspace.json`. VPN profiles, keybindings, and global task
definitions use `vpns.json`, `keybindings.json`, and `tasks.json` in that same
directory. Old storage locations are not read or migrated. Schema 8 moves
existing hosts and gateways into the catalog before removing them from the workspace. Schema 7 is
backed up as `workspace-v7.backup.json`; earlier schemas retain their corresponding
backups. Host IDs and all session/task/port references remain unchanged.
The workspace remembers sessions, cached paths, last observed terminal sizes
and times, tab order, pins, and selection. Unattached sessions show a compact
age such as `2h ago` with the exact observation time on hover.

On restart the app reattaches previously attached session tabs without
changing the selection. Remote tabs need an existing verified SSH connection.
The app requests typing and resize control independently. Other clients keep
any control they hold. The default viewport mode is **Resize** with resize
control and **Scale** otherwise. The app remembers an explicit **Fixed** or
**Scale** choice locally for each open tab. Workspace schema 10 records
attachments in `attached_tabs`. On upgrade from schema 9, the app saves
`workspace-v9.backup.json` and initially reattaches only the selected local
session, since earlier versions did not record attachments.

**Connect host** resumes that host's selected tab, or its first open tab if another host
was selected. Choose **Add existing session** from the **…** menu beside Hosts
or from the command palette to list sessions on one host. Adding a session
remembers it in the sidebar without opening a tab. **Refresh Known
Sessions** inspects only remembered IDs; it does not adopt other apps' sessions.
**New shell** and **Add existing session** authenticate the selected SSH host
before creating or discovering sessions, reusing its connection when available.
Credential prompts appear within the action, which continues after verification.
Cancelling authentication creates or imports nothing; New shell keeps the working
directory draft. Background refreshes never prompt for authentication.
When migrating from a version without a workspace, import old sessions explicitly.
See [workspace persistence](../../docs/ctmux-workspace.md) for recovery and tests.

### Port forwarding

Open **Ports** and choose **+** to reach a service over SSH. Pick the SSH
host, enter its remote port, and use the suggested matching local port or
choose another. The remote address defaults to the loopback of the SSH host.
The local end listens only on this computer. For example, forwarding remote
port 3000 to local port 13000 makes the service available at
`127.0.0.1:13000`. Select the row to copy that address.

- **Save and start** saves the rule, then asks `ctld` to start it. **Save stopped**
  keeps the definition for later, even when the local port is occupied.
- **Choose listener** explicitly checks TCP and UDP listeners on supported SSH
  hosts and fills in the address, port and protocol. Manual entry works without
  a scan. Windows SSH hosts support manual TCP rules.
- On **Local WSL**, enter the service address as seen from inside the default
  distribution. Windows `ctld` opens the local port. TCP uses OpenBSD netcat
  or Bash with `cat` inside WSL and works without a Linux ctl installation.
  UDP and **Any (TCP/UDP)** require `ctl-agent` in the distribution.
- Switch a saved rule on or off in the sidebar. Select it for details, retry
  or host sign-in. Stop it to edit its endpoints. **Stop and edit** takes a
  failed forward straight back to its settings after a confirmed stop.
  **Delete** requests confirmation and keeps the rule if the listener could
  not be stopped.
- Starting a rule requests restoration on app launch and SSH reconnect. A rule
  waiting for SSH or reporting an error can still be switched off. **Stop**
  clears the restore request. Disconnecting a host pauses its rules until it
  reconnects.
- Opening Ports or refreshing checks the existing daemon without starting it
  or replaying saved rules. **Not running** means the rule was left on but
  the selected route has no listener. Retry or stop it explicitly. **Unknown**
  means the check failed.
- Hover or focus an amber host name for the warning. Refresh beside **+**
  checks that host, including device discovery if its route is unavailable.
- **Enabled** counts saved rules switched on. **Forwarding** means the local
  forward is established. A service on the other end may still be stopped.
  For connected, supported SSH hosts with forwards, the app reads the host's
  socket list on connection, hourly and on explicit refresh. It sends no
  traffic to the forwarded ports. **Not listed on host** describes the last
  snapshot. A service behind another host or an incomplete list can be
  **Unknown**. Open details for the time of the check.
  Automatic checks require ctld `1.4.21` and skip SSH masters that ask for
  sharing confirmation. **Choose listener** remains available on older brokers.
- **Last used** records a local TCP connection or incoming UDP datagram,
  even if the destination was unavailable. A dash means no use was recorded.
  This requires ctld `1.4.21` or later. The desktop rereads local status each
  minute while Ports is visible. It remembers observed times for saved rules
  across stops and app restarts. Editing an endpoint resets the time.
  Isolated configurations keep these observations in memory only.
- CLI listeners on this route are temporary. Stopping one removes the runtime
  entry. The desktop never adds it to the saved workspace.

**Any (TCP/UDP)** binds both transports. Existing saved rules default to TCP.
UDP forwarding requires
the remote agent's `ctl_forwarding 1.0.2` contract. Updated clients use ctld
`1.3.19` and the agent's `ctl_transport 1.1.2` contract to lazily open three shared
SSH command channels per physical master, including across aliases: Sessions
carries ctmux and task connections, Forwarding carries UDP rules, and Files
carries preview, directory, and Git requests. Each has
its own 64-stream capacity, 16 MiB receive budget, and agent failure handling;
physical SSH loss affects all groups. All three active groups consume three SSH
exec session slots, or four with an optional master lease anchor. TCP forwarding consumes no
exec slots; **Any** combines native TCP with UDP on Forwarding. The Forwarding
agent alone shares a 32 MiB UDP payload budget and 512-socket cap across its rules.

### SSH identity files and host suggestions

The identity-file input suggests candidate files from the top level of
`~/.ssh`. Type to filter, use the arrow keys and Enter, or click a file. Manual
paths remain available, including when discovery fails. Rust lists names and
metadata only: it does not open key contents. Public keys, common SSH support
files, backups, and directories are omitted; symlinks to regular files are
supported. Suggestions are not proof that a file is a valid private key—OpenSSH
validates the selected identity when connecting.

Wildcard and negated `Host` patterns are not destinations and are omitted from
suggestions. Discovery only fills the editor: the app contacts a candidate when
**Verify and save** or an explicit connection is requested. Local is always
present and remains the default for a new shell. Windows also provides
**Local WSL** for the default Linux distribution. Both built-in hosts stay
out of the saved SSH catalog. The sidebar groups remembered
sessions under their named hosts. A failed host reports its own error while
last-known sessions from other targets remain usable.

SSH uses `ctl-client` and the system `ssh` executable with a fixed remote command
that prepends the app-managed directory before running `ctl-agent connect`;
SSH agent forwarding, X11, local commands, and PTY allocation remain disabled.
Local agent identities can be used for authentication without forwarding that
agent to the remote host. On macOS/Linux, the per-user `ctld` selects a configured
OpenSSH master when **Use SSH-config master** is enabled or owns a private master for other
methods and the fallback described above. Its owner-only Unix socket carries
askpass requests to the quick-input UI for an active connection attempt. Host-key trust
requires explicit confirmation and is managed by OpenSSH. Private masters remain
available for five idle minutes; configured masters retain their configured
lifetime. All background channels require the selected master and cannot
independently prompt or fall back to another connection.

On macOS, only `ctld` links the Keychain implementation. Saved SSH passwords and
identity passphrases use a device-local, Touch ID-only policy tied to the
currently enrolled fingerprints. Retrieved passwords satisfy the matching
OpenSSH prompt inside `ctld`; saved identity passphrases instead unlock their
verified key locally in a temporary agent and are never supplied as answers to
SSH password prompts. Key preparation uses public metadata and reads a saved
passphrase only when SSH requests that key's signature. Password-only connections
do not unlock unrelated keys. Successful SSH authentication alone does not establish
that an entered passphrase unlocked a key: a new passphrase must pass local
verification before it can be saved. Changed or re-encrypted key files require
verification and replacement of the saved passphrase.

Saved secrets never return to the desktop client. Native plaintext buffers are
zeroized after use; secrets never appear in command arguments, environment
variables, or logs, and one-time responses are not stored. Removing a host asks
`ctld` to delete host-scoped credentials for its saved and active methods,
retaining any scope still used by another host. Identity-bound passphrases are
managed separately in **Credentials** and remain available to other hosts using
the same file. On Linux, `ctld` keeps a newly entered reusable secret only through
authentication and then discards it. An explicit interactive attempt allows up
to three minutes and Escape cancels it. On non-Unix platforms, preconfigured noninteractive SSH
remains available.

On macOS, `ctld` is packaged as the app-like helper
`ctmux.app/Contents/Helpers/ctld.app`. Release builds sign that helper with the
permanent `dev.tokn-ai.ctl.ctld` bundle identifier and embed its matching
Developer ID provisioning profile. This gives `ctld` its own Keychain identity;
the main app and the other sidecars receive no credential-access entitlement.
Without the profile-authorized application identifier, the Data Protection
Keychain rejects credential storage and ctmux reports the signing error instead
of silently weakening the access policy.

For local Touch ID testing, run `ctlup dev --app` from the checkout root or use
`ctlup install app --provision` for a downloaded build. If `ctlup` opens the
shared Xcode project on first use, sign in with your Apple Account, choose your
Apple Team under **Signing & Capabilities** for the `ctld-provisioning` target, and
build once. Then rerun the original command. Free Personal Team profiles expire
after seven days, and `ctlup` asks Xcode to renew them as needed.

The CLI and GUI share this provisioning project and profile discovery.
From the repository root, `ctlup dev` prepares a complete native installation,
including signed `ctld.app`. The manager activates the verified build under
`~/.tokn/ctl/ctlup/store/runtime/` and exposes stable commands in `~/.tokn/ctl/bin`.
See the [development instructions](../../README.md#build).

Root `pnpm desktop:dev` delegates preparation to the same manager automatically;
preparing `ctld:build` separately is unnecessary. During signing, it searches
Xcode's downloaded
profiles and `~/Library/Application Support/ctmux/signing/ctld.provisionprofile`,
selects the newest unexpired profile for `dev.tokn-ai.ctl.ctld`, discovers its
matching signing certificate in the login Keychain, and selects a private,
stable `ctld` endpoint for this worktree under the system temporary directory.
The signed daemon runs independently of `tauri dev`, so quitting or relaunching
the app retains its SSH connections and daemon-owned state. Other worktrees and
the ordinary per-user daemon remain separate.

During a native rebuild, the current app stays open. Only after compilation and
signed-helper preparation succeed does the launcher replace it with the new
build. A failed build or signing attempt leaves the current app running and
Tauri watching for the next edit. If the first build fails, the watcher stays
active until a build succeeds. Frontend hot reload continues to use Vite.
Quitting the launcher closes its app and build processes.

Before each native launch, `ctlup dev` builds all six runtime commands and the
manager from one source identity, using Cargo's reported artifacts and configured
profile/target directory. It snapshots and signs the helper before activating
the complete installation. The launcher holds a lease and uses immutable paths
from that installation. It starts ctld only if no daemon is
running. A rebuild leaves an existing daemon in place; use **About → Restart**
on the SSH ctld row to apply the staged build explicitly. The app can open About
even when the running daemon uses an older SSH protocol. Build or signing
failures prevent the new client from starting without stopping the existing
daemon. Signed bundles remain available for running helpers and pending restart
operations after the launcher exits. Private SSH masters still expire after
five idle minutes; surviving the app's exit does not disable that timeout.

The launcher needs no signing environment variables. Local helper signing
explicitly disables timestamps, so Apple's timestamp service is not needed
for this development flow.

Tauri arguments, such as `--release`, can be passed through
`pnpm desktop:dev --release`.
Explicit `--no-watch` or `--exit-on-panic` still opts out of waiting after a
failed build, following Tauri's behavior.
Direct debug builds retain compatibility with older checkout helper selections
and can discover a compatible, verified `ctld.app` selected under
`~/.tokn/ctl`, including signed development installations. The managed launcher
pins the complete build prepared by `ctlup`. Packaged desktop releases prefer
their own bundled helper. Without a signed app, development falls back to a
loose, unsigned daemon and cannot store Touch ID-protected credentials. Preparing
a signed helper preserves an already-running daemon: use **About → Restart**
to replace that owner explicitly. The restart can interrupt its SSH forwards
and VPN connections.
Run the launcher regression tests with `pnpm scripts:test:dev`.

The release workflow derives the Team ID and signing identity from the profile
and imported certificate. It expects `APPLE_API_ISSUER` and `APPLE_API_KEY` as
non-secret repository variables. `APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_CTLD_PROVISIONING_PROFILE`, and
`APPLE_API_KEY_CONTENT` are repository secrets. The certificate and profile
must be for Developer ID distribution, and the profile must authorize exactly
the team-prefixed `dev.tokn-ai.ctl.ctld` application identifier.
If any required signing value is absent, CI explicitly skips Apple signing
and notarization, builds the desktop packages, and labels the draft release's
macOS assets as unsigned. Those builds cannot store Touch ID-protected
credentials. A complete but invalid signing configuration fails the build.
Main and version-tag builds refresh the app version's draft release only
after every desktop target and remote bundle succeeds; releases are published
manually. Manual branch builds upload artifacts without changing the draft.

GUI-created shells receive an automatic `session-N` name. **Close tab**
detaches that tab's live view and leaves its shell running and listed.
**Remove from workspace** also forgets the sidebar entry and leaves the shell
running. **Terminate session** stops all its panes for everyone after confirmation.
Closing the app detaches its views and leaves the sessions running.
Closing the workspace window and choosing **Quit ctmux** (Cmd-Q on macOS)
wait for pending saves, including the latest tab selection, before detaching.
Save failures keep the workspace open with a retry action. Quit also closes
separate file previews after the save succeeds.

The desktop normally has one native window and one WebView. A session and tab
are identified by both host and daemon session ID, so equal IDs from different
daemons remain distinct. Open tabs can keep their attachments in the background.
Switching or closing tabs does not terminate their daemon-owned sessions.
The active tab and native window title show the last observed `path — command`
(or shell name while idle). Returning to a live tab reuses its attachment.
If xterm is still starting, the latest selected tab remains in an attaching
state and is connected as soon as the renderer is ready. A failed attachment
leaves its tab selected and can be retried from the session list or command
palette.

Open the command palette with `Cmd-Shift-P` on macOS or `Ctrl-Shift-P` on
Windows/Linux. It offers session creation, refresh, switching, **Close tab**
and **Terminate Active Session**, as well as terminal input, layout, reconnect
and focus controls. The destructive `Restart ctmuxd` maintenance action has no
default shortcut or permanent button. Selecting it opens a confirmation with
**Cancel** focused.
It first verifies the running daemon's separate local-control
endpoint; an older daemon that lacks it leaves the active tab attached and
reports that restart is unavailable. Once accepted, it terminates every local
ctmux session (including sessions opened by other apps) before both daemon
endpoints drain and a fresh daemon starts. Local workspace entries become
missing rather than being silently removed.
Remote tabs and their SSH attachments are unrelated and remain intact. It
cannot preserve daemon-owned PTYs, has no remote `ctl` equivalent, and is not a
version-mismatch escape hatch: protocol upgrades must remain compatible. Default
terminal shortcuts are:

- new shell: `Cmd/Ctrl-Shift-N`
- new tab: `Cmd-T` on macOS or `Ctrl-Shift-T` on Windows/Linux
- **Close tab** with `Cmd-W` on macOS or `Ctrl-Shift-W` on Windows/Linux
- **Terminate Active Session** with `Cmd-E` on macOS or `Ctrl-Shift-E` on
  Windows/Linux, followed by confirmation
- next tab: `Cmd/Ctrl-Shift-]`
- previous tab: `Cmd/Ctrl-Shift-[`
- last used tab: `Cmd/Ctrl-Shift-B`, or `Ctrl+B` then `B` in a terminal

**Switch to Last Used Tab** alternates between the two tabs you most recently
visited in this window. It skips closing tabs and works across pins, tasks,
and split sessions. Returning to a saved SSH tab leaves it offline. The
command becomes available once you have visited a second tab.

**+** and the New Tab shortcut follow the same rules. In a terminal you
can also press **Ctrl+B** then **C**. A live pane opens a new tab in its
current folder. If the shell hasn't reported a folder, choose a path on
the same host or leave it blank for your home folder. On a saved local tab
or a verified SSH host, you can review the last known folder before
connecting. If only a short label is available or the folder is unknown,
the picker opens with a blank path. Opening or cancelling the picker
leaves the saved session offline.
You can also copy the full path beside **Last known folder** while offline.
After a pane exits, press **Ctrl+B** then **C** in its output to review
its last folder if the full path is available. **+** and New Tab also
offer this review, including on a saved session marked
exited or missing. Confirm to start a fresh shell beside the old tab.
The old output stays available, and the previous command never runs again
automatically. In a split, each pane uses its own folder.
With no tabs open, choose a host first. Escape returns to the pane, tab,
or button that opened the chooser without starting a shell.

During tab switches, New Tab waits for the selected pane. The new tab opens
immediately after its source, keeping pinned tabs together at the start.
The sidebar places the new session directly below its source on the same
host, even if you rearranged the rows. Both orders survive a restart.
If you switch tabs while the shell starts,
the new tab opens in the background. If you close its source, it opens
at the end of the strip. Select the new tab to attach to the shell.
For a shell started with a full path, the sidebar and saved tab show
the starting folder before the first connection. Once attached, the
focused pane supplies its own working directory.

To reuse a folder without switching tabs, open a session's **…** menu or
right-click its tab and choose **New shell in this folder…**. Review the host
and edit the path before choosing **Create shell**. Escape returns to the
original control without connecting. The active terminal uses its focused
pane's folder. Other sessions use their last known folder. The action needs
a full path and, for SSH, a verified host identity. Click the folder icon or
press ↑ or ↓ to browse session folders on that host. When the typed path
matches none of them, ↓ starts at the first folder and ↑ at the last.
Escape closes the list and preserves the path you typed. Click a folder or
press Enter on the highlighted row to fill the path. Press Enter again to
create the shell. **Current** marks the focused live pane’s folder on that
host. The label leaves the path field unchanged. A blank field still starts
the shell in your home directory.

Confirmations open with **Cancel** focused. Use **←** and **→** to move
between the buttons and **Enter** to activate the focused button.
The termination shortcut also works while the confirmation is open.
Press the same shortcut again (`Cmd-E` on macOS, `Ctrl-Shift-E` on Windows/Linux)
or choose **Terminate session** to terminate the session named in the prompt.
Press `Esc` to cancel. Other commands remain blocked while confirmation is open.

**New Shell**, from the sidebar, command palette, or `Cmd/Ctrl-Shift-N`, uses
the same overlay: choose a host (Local is first/default), then enter an optional
working directory. Blank means that host's home directory. Back preserves the
directory draft, and Escape cancels before submission without contacting a
host. Once creation starts, dismissal is disabled until it finishes because
the backend may already have created a persistent shell. Errors remain inline
for correction/retry; a successful creation is saved and opened as before.
Post-creation save or attachment failures preserve the existing shell and use
workspace/session recovery rather than inviting duplicate creation.

On Windows, choose **Local** to select Command Prompt (the default), Windows
PowerShell, PowerShell (`pwsh`), WSL or MinGW Bash. MinGW Bash runs in the
terminal using MSYS2 or Git for Windows. Picking WSL here opens a Linux shell
under Local. Choose **Local WSL** instead to keep a separate list of sessions
where every new pane runs inside WSL. Enter a Linux directory or leave it
blank for the Linux home directory. The Windows daemon launches these
shells directly through `wsl.exe`. Operations such as VPN management and
file previews require the Linux `ctl-agent` in the default distribution.
The **Tasks** sidebar manages native local tasks. Use `ctl -H local-wsl task`
from Windows to manage Linux tasks through `ctl-agent` and `ctl-taskd`.

Workspace, connection, shortcut, and task notifications appear as cards at the
bottom right. Use the down chevron to hide a card and keep it for review, or
the × to dismiss it. The bell in the bottom status bar opens the notification
center from either Sessions or Tasks. **Show Notifications** is also available
in the command palette. Click the bell again or press Escape to resume typing
in the same pane. When you open the bell by keyboard, Escape returns to the
bell. Click another pane or choose **Show pane** to focus it instead. You can
dismiss individual entries or clear all. Retry actions use the current workspace state.
Info and success cards hide automatically after eight seconds, paused while
hovered or focused; warnings and errors stay visible until hidden, dismissed,
or their attachment/session inspection confirms recovery. Recovered connection
errors stay in the notification center with a **Resolved** label.
If a connected pane drops, its banner shows the automatic retry and the bell
keeps a single entry with **Show pane**. A failed initial connection, failed
manual retry, or exhausted recovery still shows an error card. Dismissing an
interruption in the notification center silences that automatic retry cycle.
**Waiting to retry…** lets you choose **Reconnect** to try immediately.
During the attempt a small **Reconnecting…** label leaves the output
available for selection and copying.
Retained terminal history loads quietly in the background. Warnings about
unavailable earlier output hide while recovery is loading and become resolved
once the history is restored.
The app shows up to three cards and retains the latest 100 notifications in
this window's memory. History resets when the window is reloaded or closed.
Background sessions and split panes report independently; reconnect actions target
the attachment that failed. Hiding or dismissing a failure survives automatic
retries, while a new explicit connection attempt can report it again. Session
cache/archive errors are reported separately, even when no session is selected.
**Reconnect** reuses the terminal's SSH connection when available. If that
connection has ended, it opens **Connect host** first and then retries the same
terminal. Canceling authentication cancels that retry; automatic background
retries never open an authentication dialog.

The terminal status bar shows retained session history, events received by this
page, attachment upload/download rates, heartbeat round-trip latency, and event
presentation lag. History counts UTF-8 text and line endings across every pane in
the session, excluding the live screen, styles, and transport overhead. When the
history loaded in this window differs from the server's retained history, the
size appears as **downloaded/full**; matching sizes appear once. The full size is
reported by ctmux `1.2.22` or later; earlier daemons show it as unavailable rather
than treating the downloaded tail as the full history.

Event counts and traffic rates include the page's background tabs and panes.
Statistics samples and last-contact observations do not increase the event count.
Traffic counts attachment protocol frames after attachment setup, including
history transfers and control messages, and excludes SSH encryption overhead.
Latency uses matched heartbeat round trips without comparing host clocks. Lag
measures the age of received presentation events waiting for the renderer; it
does not estimate unseen output still on the server. Counters reset on page reload
and are never saved with the workspace.

These are the defaults. **Configure Keyboard Shortcuts** in the palette opens
quick input: select a command and enter a combination such as
`Primary+Shift+Y` (`Primary` means Cmd on macOS and Ctrl elsewhere). Blank removes
the binding; `default` restores it. Commands without defaults can also be bound.
The close command's configured shortcut also confirms its own close dialog.
Dialog accept/cancel/back are scoped commands; accept and back have no default
shortcut. Ordinary Enter still submits a form or activates the focused button,
so Enter on a confirmation's initially focused Cancel button remains safe.

Overrides persist separately from workspace/session data in `keybindings.json`
under the native app configuration directory (the shortcut picker shows its
exact path). Example:

```json
{
  "schema_version": 1,
  "overrides": [
    {
      "command_id": "session.close",
      "keybinding": { "code": "KeyY", "primary": true, "shift": true }
    },
    { "command_id": "tab.new_shell_here", "keybinding": null }
  ]
}
```

Use **Reload Keyboard Shortcuts** after editing the file externally. Invalid,
conflicting, or unknown bindings leave the last valid keymap active and show an
error; the file is not overwritten automatically. Saves reject concurrent edits.
This version supports one single-keystroke combination per command, not chords
or arbitrary `when` expressions. Conflicts must be resolved by unbinding the
other command first. Unmodified typing keys cannot be assigned app-wide.

Sidebar, tab, toolbar, palette, dialog, and native-menu actions use the same
dispatcher, with explicit session/host targets and shared availability checks.
Native Command-modified accelerators and displayed labels derive from the
resolved keymap; unmodified dialog and Alt/function keys use the webview adapter.
Native menu registration isolates invalid commands and reports the affected
shortcuts while keeping other commands available. This runtime recovery does not
change saved-keymap validation: invalid settings leave the last valid keymap intact.
Shortcuts are local to the focused app. Text editing, focus/list navigation,
and raw xterm/PTY input remain widget behavior. Standard native editing/window
commands (including Cmd-Q) and emergency reload after a renderer crash remain
platform/recovery operations, outside the configurable app command registry.

## Visual preview

Cmd-click on macOS or Ctrl-click elsewhere opens terminal file paths in a
floating, draggable, resizable preview. Both `src/main.rs#L10` and
`src/main.rs:10` jump to line 10. Append a column as in `src/main.rs:10:4`
or `src/main.rs#L10:4`. OSC 8 `file://` links use the same gesture.
Markdown links such as `docs/engine.md#one-game-and-several-ui-clients`
jump to the matching heading. Within a document, `#setup` jumps to the first
**Setup** heading and `#setup-1` to the second. Choose **Source** to see the
heading's line. If the heading is missing, the document stays open with a notice.
The preview checks files on the originating pane's host and resolves relative
paths against the working directory reported by that pane's shell.
You can click either part of a wrapped path. For example,
when a tool prints `src/terminal/` and an indented `main.rs:12` on the next
line, both fragments open `src/terminal/main.rs` at line 12. Recovery from
printed line breaks is best effort. Missing, unreadable, and unsupported files
show an inline error. Web links continue opening in the system browser.

Local `.html` and `.htm` links in terminals and Markdown open directly in the
default browser. Only open pages you trust. The browser can run JavaScript
and load resources relative to the resolved file. To inspect the source in
ctmux, use a line link such as `index.html#L1` or `index.html:10`. File URLs
naming another host also open as source.

SSH HTML opens as source first. In either preview window, choose **Open in
browser** to run a trusted page in your default browser. ctmux checks that
the visible source still matches the remote file. The browser opens the full
page, even when the source preview shows only the first 1 MiB. Neither ctmux
window renders the page or runs its scripts.

ctmux reads the page in chunks of up to 4 MiB. Closing or replacing the
source preview cancels a pending transfer. If opening fails, the source stays
visible with the reason so you can retry. Open pages share a 256 MiB memory
budget for HTML snapshots. Reloading the browser tab uses the same snapshot.

The first SSH browser preview opens one temporary loopback port. All active
previews in that ctmux instance share it. Each launch has its own random URL
path and expires after 10 minutes or 128 requests. Closing a browser tab does
not expire its URL. The port closes when the last preview expires. Reopen
the page from ctmux to get a fresh URL.

Relative scripts, styles, fonts, images and media stream on demand from the page's
directory and its subdirectories through the read-only SSH file service.
Hidden paths, symlinked assets and paths outside the directory are excluded.
Pages at the filesystem root or under a hidden directory have no relative
assets. Pages that need external resources, browser storage, workers or
network requests may not work.

Source previews show line numbers beside the code. The numbers stay visible
when scrolling horizontally and stay out of copied text. Previews highlight
source code by filename and Markdown code fences by language.
Unknown languages and very large or densely tokenized files stay readable as
plain text. Markdown opens rendered, including tables and task lists. A line
link highlights the corresponding block. Choose **Source** to see the exact
line and **Rendered** to switch back. Markdown never executes embedded HTML
or fetches images. UTF-8 text is limited to the first 1 MiB with a visible
notice. Raster images must fit within 4 MiB.

Choose **Download** in either preview window to save the full local or SSH
file to your computer's Downloads folder. To pick a different location for
one download, open the arrow beside **Download** and select **Choose folder…**.
Both options also appear when you right-click a displayed image. Downloads
work for binary files, unsupported encodings, and images too large to preview.

ctmux reads the file again. The progress bar shows bytes written and the
percentage of the full file saved. **Cancel** stops the transfer and discards
the partial file. When the download finishes, ctmux shows the saved path.
If a name is already in use, ctmux adds a number to the new copy.

The terminal remains usable beside the preview. Close or Escape cancels pending
reads; opening another file cancels the previous request. **Open window** moves
the loaded preview and its scroll position into a dedicated native window.
That window remains available when the source workspace window closes, and
closing it releases its snapshot. Preview contents are held only in memory.

The read-only file service also exposes bounded ranged reads, directory pages,
and structured Git status for file/tree clients. It reuses the existing selected
SSH master and verifies the pinned remote account before requesting a path.
Requests use independent cancellable streams and never run through a shell.
Older brokers and agents retain their terminal services and report Files as
unavailable until their components are updated. See the
[file-service proposal](../../docs/proposals/0019-file-service-previews.md).

The workbench keeps a collapsible host/session tree beside compact terminal tabs.
You can keep typing in the same pane while clicking **Sessions**, **Tasks**,
**Ports**, or **VPN** or while expanding and collapsing hosts.
From a tool button or the
Sessions header, press **Escape** to return to the pane or saved tab.
An open menu or session filter closes first.
Use the row background alone to mark the current session, task, or collapsed
host. Keep the left edge clear and reserve outlines for keyboard focus and
forced colors. Open tabs have brighter icons. A dot indicates unseen output.
When session names share a long prefix, the sidebar keeps the differing
part visible within each host. Tabs and the tab switcher compare all open
titles. Hover over a shortened name to see it in full.
When you scroll past your active session, its name and an arrow replace
**Hosts** in the header. Click the name to bring the row back into view
without switching tabs or connecting. Resizing keeps a visible keyboard
target in view first, then the selected row if you were looking at it.
Live tabs show the host and the shortest folder suffix that distinguishes
the session. If there is no useful folder, the tab says **Live**. Saved
sessions and connection warnings keep their status visible. Narrow tabs
use short labels such as **Retrying**, **Offline**, or **Missing** and
extend the second line under the icon to leave room for the host.
Hover over a tab for the full folder and connection state.
**Tab** and **Shift+Tab** enter the tab list at the selected title. Use
Left, Right, Home, or End to browse, **Enter** to activate, and **Shift+F10**
for actions such as **Close tab**. Browsing a saved tab leaves SSH disconnected.
When tabs overflow, roll the mouse wheel over the titles or use the scroll
buttons to see more tabs without switching terminals. A dot on an arrow
means tabs out of view on that side have new output. Hover for the count.
Only hidden tabs count. Selecting a tab clears its dot.
Scroll down for tabs to the right
and up for tabs to the left. When the window grows to fit
every tab, focus moves from the scroll button to the selected title.
From the tab strip, press **Escape** to reveal the selected tab and resume
its live pane. A menu or tab drag closes first. This leaves any other tab
you were inspecting untouched.

The sidebar and tabs show the same activity for open sessions.
[Any program can report status](../../docs/program-status.md) using OSC 7501.
The daemon tracks these reports even while Desktop is closed. Reopening a
pane restores its current status without marking old results as new. Open
**Pane actions** to inspect the focused pane’s report, including a retained
result and any title or message.

| Program | What you see |
| --- | --- |
| Any program using OSC 7501 | A ring shows progress. An amber marker shows a request for input. Hover for the program name and any reported details. |
| htop | The shell icon traces up to 16 recent CPU readings, about one per second. It uses the displayed average or the mean of visible cores. Refreshes never add a dot, even if the CPU meters are hidden. |
| Cargo | A ring fills as the build progresses. It spins when the build has started without a known percentage. |
| Codex | A spinning ring means a turn is running. A new result in the background adds a blue dot. An amber marker means Codex needs your input. |

An amber **?** means the program has a question. A **shield** means it
needs approval. A **lock** indicates a sign-in request. **!** covers other
requests. Opening the tab keeps the marker visible. A queued question shows only the **?**
even while Codex continues working. Answer in Codex as usual. When the
last question clears, the ring returns if work is still in progress.

Starting new work clears that pane's dot. Another pane's unseen output
still appears as a dot. In a split tab, a request for input takes priority
over progress. Once requests clear, Cargo progress takes priority over the Codex ring.
Split, zoom and task icons stay visible. Hover for the CPU reading when
htop is the only monitored program in a split.

Restoring scrollback never creates a dot. The app uses the foreground program
and status messages already in the terminal stream. When these messages are
unavailable it checks the live screen, so custom layouts or hidden status
lines can prevent detection. It never polls the remote machine.

These [built-in activity extensions](src/features/terminal/extensions/README.md)
run only in Desktop while the pane is open. Their reports stay on this
client. The linked guide shows how to add another program.

For a split session, the selected row, tab, and footer follow the focused
pane. After a pane exits, the row and tab keep its last folder and drop
the finished command. If that pane never reported a folder, the other
pane's folder stays hidden. Changing focus leaves the session's saved
folder unchanged.
Select the current tab or its sidebar row to return focus to the same pane,
including from About or Credentials. For a running interactive task, either
the Sessions row or the Tasks row returns to its terminal.
The active tab keeps its close button visible. With a mouse, hover or focus
a background tab to reveal its close button. Touch screens keep the buttons
visible. Middle-click a tab or its row in Sessions to close the tab. You can also choose
**Close tab** from the right-click menu (**Shift+F10**). The shortcut
(`Cmd-W` on macOS, `Ctrl-Shift-W` on Windows/Linux) targets the focused tab
or Sessions row, including while its menu is open. From a terminal it closes
the active tab. Closing a background tab leaves the current terminal selected.
The session or task keeps running and stays in the sidebar. The shortcut and
middle-click both leave rows without an open tab alone.
To keep an open shell or interactive task at the front of the tab strip,
choose **Pin tab** from its tab or Sessions row menu. A pin appears in both
places and in **Switch tab**, including in Focus Mode. The switcher keeps
recent tabs first. **Unpin tab** returns the tab to the regular group.
Pinning a background tab keeps the active pane, sidebar order, and
connection state unchanged.
While a tab is closing, the tab switcher and next, previous, and unseen tab
shortcuts skip it. Numbered shortcuts keep their positions until it closes.
If the close fails, the tab and its unseen output marker are available again.
**Close other tabs** keeps the tab you clicked and all pinned tabs.
**Close tabs to the right** appears when it closes a smaller group.
Both actions show how many tabs will close. A tab whose history cannot
be saved stays open for another try.
Closing a saved or disconnected SSH tab archives the history available on
this device without starting an SSH login. A connected tab can also request
the latest history from its daemon.
Select a recently closed session or task in the sidebar to restore its pin
and position when possible. Other recently closed tabs remain available.
Selecting a session requests a connection unless the host was manually
disconnected. The menu beside **+** reopens a tab that was offline when
you closed it without connecting. With several tabs closed, **Recently closed** lists
them newest first by name and host. You can reopen neighboring tabs in
either order, even if you closed them one at a time. Each tab returns
beside its closest remaining neighbor when possible. Selecting an older one leaves newer
entries available for the **Reopen Closed Tab** shortcut. With no tabs open,
you can also choose a session or task on the start screen. The start screen
shows this list first when the Sessions sidebar is visible. Otherwise it
shows **Remembered sessions** first. The workbench keeps up to 20 closed
tabs in memory until the window closes.
Icon buttons in the tab row toggle the sidebar and open the command palette.
Use **Cmd+Shift+S** on macOS or **Ctrl+Shift+S** on Windows and Linux to
hide or show the sidebar. The current tool and focused pane stay selected.
The window remembers your choice on this device. Entering Focus Mode or
using **Show active session** leaves that startup preference unchanged.
If the sidebar has keyboard focus when you hide it, focus returns to the
pane or saved tab. **Show sidebar** also leaves Focus Mode.
**Tasks** shows definitions, drafts, and managed runs in the sidebar.
In the sidebar and tabs, a solid green dot marks a running task, a check
marks a completed run, and a red cross marks a failure. Selecting a task
opens its detail tab. Choose **Start** for an idle task or **Stop** or
**Restart** during a run. If the saved definition has changed, starting
or restarting still uses the registered command until you apply the change.
**Ports** and **VPN** open connection tools.
**Sessions** returns to the host tree. The
**Settings** menu contains labeled entries for credentials, shortcuts, and About.
**New shell** beside Hosts opens the host chooser. The **+** on an individual
host goes directly to its folder picker. Escape returns to the same button.
Choose **New shell in this folder…** on a session row or tab to review or
edit the path. On the same host, the new tab opens beside the source, after
any pinned tabs. Switching hosts or starting from a session without an open
tab puts the new tab at the end.
The **…** beside Hosts opens session and host commands, including **Add existing
session**, **Archived sessions**, **Add host**, and **Connect host**. Use the
same menu to show the active session, refresh sessions, or toggle compact rows.
If you already know the host, open **…** beside its name or right-click the
heading and choose **Add existing session**. SSH hosts still verify the
connection before listing sessions. **Back** lets you choose another host.
Adding sessions keeps your current tab open and leaves the new entries in
the sidebar until you choose one.
Compact rows also show interactive tasks on a single line with their run
state. Filtering or closing a task tab restores the full row.
When multiple hosts have sessions, **Collapse all hosts** shows their headings
and counts. **Expand all hosts** shows the session rows again. Both commands
leave tasks and connections alone. The sidebar remembers which hosts you
collapse on this device, including the local group. A collapsed host shows
the active session name when space allows. Filtering and
revealing a session leave the saved choices intact.
**Show active session** in Commands opens the Sessions sidebar and focuses
the current shell or interactive task, even in Focus Mode. It expands the
host and clears a filter only if it hides the row. You can assign a shortcut
in Settings. Press **Escape** to return to the active pane or saved tab.
The **…** menu on a remote host offers
Connect or Disconnect, Port forwarding, and Host settings. Right-click a host
name or focus it and press Shift+F10 to open the same menu.
After disconnecting a host manually, select a saved session from its tab,
the sidebar, or the start screen to see its last known folder. The session
stays offline until you choose **Connect host**. Rename and termination
require a connection. **Remove from workspace** still works offline and
archives the history on this device. Press Escape on a saved
session’s controls or in the footer to reveal and focus its tab without
connecting.
From a session row, press Left to focus its host. Up and Down move between
hosts, including collapsed and empty hosts. Home and End jump to the first
or last host. Left collapses a group. Right expands it, then moves into its
first available session. On an empty host, Right focuses **New shell**.
Press Enter to choose a folder or Left to return to the heading.
Expanding or collapsing a host keeps its heading
in view, even partway down a long list. **Page Up** and **Page Down** browse
one screen of session rows or host headings at a time. The active tab stays
put until you press Enter on a session to open it.
Pause on a host name to see its connection details. Escape dismisses open
details, menus, or the color picker first. From any host control, Escape
returns to the current pane or saved tab when no filter is open.

One workspace footer shows the selected host and actionable connection/history
warnings. Its controls open session details, diagnostics, pane actions, and layout
settings on demand. Input control follows the focused pane and remains independent
of resize ownership. **Pane actions** starts with **Split right** and **Split below**.
Use the shortcuts shown beside each action while typing in the terminal. With the
default prefix, press **Ctrl+B** then **V** for right or **S** for below.
Press **?** after the prefix to see every assigned key. Press a listed key
to run it, **?** again for the short hints, or **Esc** to cancel.

Session rows and tabs prefer the running command reported by the shell.
When that summary is unavailable, they can show the foreground program
name supplied by ctmuxd, even without shell integration. **Session details**
shows **Process** separately when it differs from **Command**. The process
name contains no arguments and is never saved in the workspace. If the
daemon cannot identify a foreground child, the app leaves this field out.

The focused pane keeps its usual background. Its selection stays blue while
you use **Pane actions**. Selections in other panes turn gray and remain
available when you return. Other panes have a darker
background where the application leaves cells uncolored. To soften their
text too, turn on **Layout → Dim text in inactive panes**. Increased
contrast uses a brighter divider cue and keeps each pane at full brightness.

Press **Ctrl+B** then an arrow to focus the pane across that divider.
When two panes share an edge, the longer shared section wins. With a tie,
the nearer center wins, then the upper or left pane. The spatial pane picker
uses the same directions. For a single keystroke, assign **Focus pane to the
left**, **Focus pane to the right**, **Focus pane above**, or **Focus pane
below** in Keyboard shortcuts. These commands have no default binding and
work locally in a visible split, even while disconnected. If a process
exits, use **Ctrl+B** then **Q** to pick a pane or **L** to return to the
previous one. Each pane shows its command or shell and folder when available.
If a pane is offscreen or too small for its label, the same details appear
in a list. The picker marks the current pane and highlights the number
that **Enter** will select. Select the current pane again to bring a clipped
live cursor back into view. **Escape** leaves the grid where you panned it.
You can keep the final output open while you work in another pane. If
several panes exit, **Close** or **Enter** dismisses only the focused one.
The other screens stay available for reading and copying. Dismiss all
exited panes before changing the layout.
While another pane remains attached, the tab and sidebar still show a live
session. A dropped connection on the remaining pane shows its recovery
status. The footer shows the exit code of the pane you're viewing.
You can keep using **Fit** and check the shared grid size in **Layout**
as long as a pane is still attached, even if the original shell exited first.
If the host reports a missing terminal, the footer and **Session details**
identify it and keep its last known folder available to copy. While a
sibling is still connected, the session stays live in the tab and sidebar.
Selecting the tab or its sidebar row returns to the same pane, including
its last screen if it has exited. This leaves the other panes connected
and skips reconnecting a terminal the host has reported missing.
While **Closing…** is visible, the app is checking which panes remain.
You can switch tabs without a late reply pulling you back. If the check
fails, the output stays available and you can try **Close** again.
In a split session, the **Pane actions** icon shows the whole layout with
the focused pane filled in, even while zoomed. Hover to see its number.
In **Pane actions** and the sidebar, tab, and terminal menus, use Up and Down
to move between available actions. **Page Up** and **Page Down** move focus
one page at a time. **Home** and **End** jump to either end.
In **Pane actions**, **Session details**,
**Terminal statistics**, and **Layout**, click the same button again or press
**Escape** to close a popover opened by mouse and resume typing. A
keyboard-opened popover returns focus to its button on **Escape**.
Press Escape on a footer button to return to the focused pane. Tab and
Shift+Tab move between footer controls, including the focused pane’s actions.
**Terminal statistics** shows incoming events, downloads, and uploads across
all tabs in the window. Rates use the time between samples. Totals reset
when the window reloads. The session section shows history, timing, and
pending events for the selected session. Expand **How these are measured**
for details.
After a split, focus moves to the new pane when it connects. **Previous pane**
returns to the original. Typing or moving focus while waiting keeps your
selection. Splits made by another client leave your focus alone.

### Arrange running panes

With ctmux protocol 1.5.32, open **Pane actions → Arrange pane…** to
change a live pane's placement for everyone viewing the session.

- **Move beside another pane…** lets you pick a tiled pane and a side.
  The destination can be another session with a known layout on the same
  host. The process, history and terminal ID follow the move.
- **Float over the grid** centers the pane. Drag its top grip to move it
  or its lower-right corner to resize it. Escape cancels a drag. For
  precise placement, choose **Set floating position and size…** and enter
  four whole percentages. For example, `10 5 60 80` starts 10% from the
  left and 5% from the top, and uses 60% of the width and 80% of the height.
  Use **Bring to front** to raise a pane or **Dock in grid** to tile it.
- **Detach pane** removes the rectangle and keeps the process running.
  Choose a pane under **Detached panes** to dock it. If all panes are
  detached, choose **Restore a detached pane…** on the empty canvas.
- **Close pane** asks for confirmation. **Undo close** restores the last
  close in this window for up to 60 seconds, even after the last tab
  disappears. If the previous layout no longer fits, look under
  **Detached panes**. Closing a tab only disconnects this client.
  **Terminate pane…** ends the process immediately.

**Move to new session** in **Pane actions** moves the focused pane into
its own session in the sidebar with its last known folder, if available.
With the default prefix, press **Ctrl+B**
then **!**. The original tab stays open on a remaining pane. If you switch
tabs or focus another control while waiting, your newer choice wins.

### Select, copy and paste

Hold **⌘** on macOS or **Ctrl** on Linux and Windows while dragging
to copy terminal text on release. If you release outside the window,
moving back with the button up cancels the selection and restores scrolling.
Right-click the output to copy a selection, paste, select all output, or split
that pane. **New tab here** starts a shell in the folder shown under the
action, even if you right-click a different split. After a pane exits,
**New shell in last folder…** lets you review its path first.
A live program using mouse tracking keeps its right-clicks when
you have input control. Press **Shift+F10** or the **Menu** key to open
the same actions from the keyboard. **Escape** returns to the pane.
**Paste** reads the clipboard only when chosen. Switching panes, typing,
or losing input control cancels a pending clipboard read. If clipboard
access is unavailable, use the system paste shortcut.
With [ctmux 1.5.36](../../docs/ctmux-protocol.md#on-demand-scrollback-in-1536)
the app starts with two screens or 64 recent history rows, whichever is
larger. Scroll near the top to load older rows while the terminal continues
to run. Search and select-all request the entire retained window. An offline
pane can use only the history saved on this device.

Choose **Pane actions → Select all output** or press **⌘A** on macOS or
**Ctrl+Shift+A** on Linux and Windows to select the focused pane’s loaded
output, including scrollback. In a full-screen program using the alternate
screen, this selects only that screen. While text is selected, choose
**Pane actions → Copy selection** or press **⌘C** on macOS or **Ctrl+Shift+C**
on Linux and Windows. These Copy and Select All shortcuts also work while
either pane menu is open, unless you assigned the keys to another command.
In read-only panes and after a process exits, use
**↑**, **↓**, **Page Up**, **Page Down**, **Home**, and **End** to scroll
without clearing the selection. You can still copy text. In a writable
pane these keys go to the shell and **Ctrl+C** interrupts a running command.
After exit, a hollow dot and the exit reason identify the focused pane.
Click its last known folder in the footer to copy the path.
Press **Enter** or choose **Close** in the footer when you're done.
A single paste can send up to **1 MiB** of UTF-8, including any bracketed
paste markers added by the terminal. One large paste can be pending alongside
64 KiB of ordinary input. Input is sent in order. If a paste exceeds the limit
or the queue is full, a warning appears and the entire paste is rejected.
Losing or releasing input control discards input still waiting in the app.
Pasting into a read-only pane leaves the selection and scroll position intact.
Click **Read only** or choose **Take input** in the command palette. Focus
returns to that pane immediately. Once control is granted, paste again.
The app does not queue a blocked paste.

With ctmux 1.5.35, requesting an occupied pane gives the current writer five
seconds to respond. The footer shows who is asking and whether the request
is for lasting control or a timed loan. Choose **Keep input** or type in
the pane to decline. Choose **Allow now** to grant early. The requester
can choose **Cancel request**. If nobody objects, control passes when the
countdown ends. The notification bell can take you to a background pane.
An older writer sees no prompt. Typing during the same five seconds
declines the request, and silence allows the transfer.

When an agent borrows input, your pane stays read-only until you choose
**Reclaim input**, the agent gives it back or the loan times out. Typing
does not take it back. To give up control of a writable pane, click the
keyboard icon or choose **Release input**. These actions work in a live
pane even after a neighboring process has exited. Click the focused pane’s
folder in the footer to copy its full path and keep typing in the terminal.
Right-click the folder or focus it and press **Shift+F10** to review a new
shell in that directory, even in Focus Mode. The menu closes if the folder
changes. When only the display name is available, the folder is plain text.
Routine metrics and repeated host labels are kept
out of the terminal and tab strip. The native window title is the only title bar.
The current session’s **…** menu stays visible while you type in the terminal.
Hover or focus any other session to reveal its menu. Right-click a row or
press **Shift+F10** to open the same menu.
For an interactive task, **Close tab** leaves the task running. Use **Open tab**
to return to it or **Stop task** to stop the task and its terminal.
If a focused row disappears, focus moves to the next available row or back
to the previous one at the end of the list. Press **Escape** on a row to
return to your terminal or saved tab without opening the highlighted session.
An open menu or filter closes first.
Press **F2** on a focused session row or tab to rename that session.
If you assign a shortcut to **Rename session**, the row and tab menus show
it. The shortcut targets the focused session even with its menu open.
If that session can't be renamed, the active tab stays untouched.
Choose **Copy folder path** from the same row or tab menu to copy the full
path without switching tabs or connecting to the host. The active session uses
the focused pane's folder. Other sessions use the last known folder. The action
is hidden when only a display label is available.
The terminal keeps its own F2 input, and custom shortcuts take precedence.
**Rename session…** changes the name for everyone using the session. The dialog
checks the name as you type. Use 1–64 ASCII letters, digits, dots, underscores
or hyphens. You can rename a saved session without opening a tab or switching panes.
**Close tab** keeps the session listed and running. **Remove from workspace** drops the entry
and leaves the shell running. **Terminate session** stops all its panes for everyone.
The rename dialog and both confirmations show the focused pane’s folder for
the active shell or the session’s last known folder when available.
Both confirmations show the last known split layout and pane count when available,
including panes hidden by zoom. Opening the confirmation does not query the host.
To stop just the focused pane, press **Ctrl+B** then **X** or choose
**Terminate pane…** in the footer’s **Pane actions**. Both open the same
confirmation with **Cancel** selected. The filled part of the layout icon
marks the pane that would stop, even when zoomed. Terminating the only pane
ends the session for everyone. Other panes in a split keep running.
The prompt closes if the target or layout changes. Escape returns to the pane.
When a session exits or the host reports it missing, use **Copy last known
folder path** on the saved session, sidebar row, or tab to recover its path
without connecting. Choose **New shell in last folder…** to review the path
and host before starting a fresh shell in a separate tab. This requires a
full path and a matching host identity for SSH. It leaves the old entry in
place and does not replay the last command. The menu also offers **Close tab** if it is open and
**Remove from workspace** to clear the saved entry. An abbreviated folder
label alone cannot be copied or used to start a shell.
A connection failure alone does not mean the session has ended.

For a browser preview with sample data, run `pnpm desktop:preview`
and open `/preview.html` at the URL Vite prints. This development-only entry renders
the actual UI using in-memory Tauri mocks. It cannot execute terminal commands
or open SSH connections. See [preview details](dev/README.md).

## Verify

From the repository root:

```sh
pnpm check
pnpm test
pnpm --filter ctmux-app build
cargo test -p ctmux-app
```

An opt-in backend integration test covers remote create, list, attach, and
kill through the same command functions invoked by Tauri:

```sh
CTMUX_TEST_SSH_TARGET=ctmux-docker cargo test -p ctmux-app \
  commands::tests::creates_lists_attaches_and_kills_a_session_over_ssh \
  -- --ignored --exact
```

The SSH prompt bridge also has opt-in tests for the built helper binary and
the local test container at `127.0.0.1:2222`. The host-key test uses a temporary
known-hosts file; provide the fingerprint independently inspected in the
container, never one learned from an unverified connection:

```sh
cargo build -p ctmux-app
CTMUX_TEST_ASKPASS_PROGRAM=/absolute/path/to/target/debug/ctmux-app \
CTMUX_TEST_SSH_IDENTITY=/absolute/path/to/private-key \
CTMUX_TEST_SSH_FINGERPRINT=SHA256:verified-container-fingerprint \
cargo test -p ctmux-app ssh_auth::tests -- --ignored
```

Selecting an existing session leaves its terminal size unchanged. Hover over
a pane divider to see the sizes on both sides. If the divider is inactive,
choose **Take resize control** in **Pane actions** or **Layout**. This enables
resizing and zoom independently of input control. Choose **Fixed** or **Scale**
first to keep the current grid dimensions when taking control. Another client
that holds resize control must release it first.
When another client zooms a pane, click **Pane zoomed** in the footer
to see how to restore the layout. If control is available, choose
**Take resize control**. Once this window has control, **Restore panes**
shows all panes for everyone sharing the session.
To keep the grid zoomed, open **Pane actions → Switch zoomed pane…**.
Choose a pane by number or click its row. Everyone sharing the session
sees that pane fill the grid. **Escape** leaves the current zoom unchanged.

When a history refresh briefly shows only recent output, the pane returns
to your previous scroll position as older rows arrive. Scrolling elsewhere
or jumping to the latest output while it loads takes precedence.
While you read history, the down arrow shows how many screen rows a click
will skip to reach live output. Wrapped lines can span several rows. The
label changes to **New output** when fresh text arrives.
If you scroll into history or pan away from a prompt on a large shared grid,
choose **Return to latest output** in **Pane actions**. The default shortcut
is **Command+Down** on macOS and **Ctrl+Shift+End** elsewhere. This window
shows the focused pane, or its cursor if the pane is too large, without
changing the shared layout or taking control.
Opening the sidebar or narrowing the window also keeps a visible live pane
or prompt in view. Each open tab remembers where you panned its grid.
Switching tabs restores that position, even after visiting a smaller grid.
Choosing a different pane explicitly brings it into view. Reading history
and Find keep their own scroll positions.
Clicking another split brings its full width or height into view where it
fits. Dragging to select text or double-clicking a word keeps the grid still.
Zooming or restoring a split keeps its live cursor in view, including
when another client changes the zoom.

With resize control, focus a divider with **Tab**. Use the arrow keys along
its resize axis to move one cell, or hold **Alt** to move five. **Enter** or
a double-click balances the two sides. **Esc** returns to the active pane.

Choose the viewport mode in **Layout**. The default depends on whether
this window has resize control.

- **Resize** is the default with control. The terminal keeps your preferred
  text size and changes the shared row and column count to fit the window.
  Programs in the terminal and other clients see the new dimensions.
- **Scale** is the default without control. The grid stays centered and
  keeps its dimensions, such as 149 × 41. All panes scale together between
  8 and 32 px in this tab. If the grid still overflows, scroll to see the rest.
- **Fixed** centers the same grid at your preferred text size. An oversized
  grid can scroll. Use **Scale** in the footer to fit it again.

Switching to **Scale** or **Fixed** keeps any resize control you hold for
divider and pane actions. **Release resize control** lets another client
take over. Choosing **Resize** requests control if available. The app uses
**Scale** while waiting or if another client owns the grid.

**Scale** and **Fixed** choices survive a restart until you close the tab
or select **Resize**. Adjusting text size manually while scaling starts from
the displayed size, saves your preference and switches that tab to **Fixed**.
The footer shows the current text size while scaling. Click it to switch
back to **Fixed**.
