# ctl-cli

Installs the `ctl` command for local and remote terminal sessions, managed tasks,
SSH, file copies, port forwards, and VPN connections.

To try [signed mesh groups](https://github.com/tokn-ai/ctl/blob/main/docs/mesh-groups.md),
run `ctl mesh create home`, then `ctl mesh add HOST` for a saved host with
verified SSH access and a current remote `ctl`. To enroll a controller before
setting up SSH, run `ctl mesh invite --role control` on the owner and
`ctl mesh join` on the controller. Enter the private invitation and verify
both fingerprints. Check `ctl mesh status` and connect to a paired target
with `ctl mesh ssh NAME`. The experimental
[unsigned directory](https://github.com/tokn-ai/ctl/blob/main/docs/mesh.md)
continues to use `ctl mesh init NAME`.

## Select a target

Use `-H`/`--host NAME_OR_ID` for a saved ctl host. Unknown names fail with a
hint to use `--destination`; ambiguous names require the stable ID.
Place `--destination DESTINATION` before the subcommand for a temporary SSH
connection to an IPv4/IPv6 address, DNS name, or SSH-config alias, optionally
prefixed with `user@`:

```sh
ctl --destination 192.168.1.1 shell
ctl --destination user@mymachine.example.com exec -- uname -a
ctl --destination my-ssh-alias ctmux list
```

Temporary destinations use OpenSSH configuration, bypass the saved host catalog
even when names match, and do not save a host definition. `--destination`
conflicts with `--host` and `--method`; `--method` chooses a saved host's
connection method. `--remote-platform` works with either target selector.
Unix clients connecting to Windows destinations retain SSH endpoint configuration
and use a private master because configured master startup requires a POSIX shell.
Windows clients use direct SSH for remote commands. Their local `port` commands
use ctld-owned listeners and separate native SSH connections, preserving system
SSH configuration and requiring authentication already available without prompts.
The selectors apply to shells, execution, ctmux, registered tasks, managed ports,
remote VPN operations, and remote component maintenance. Omit both selectors
for local operations where supported. `ssh` and `scp` take their destinations
positionally and retain saved-host-first lookup followed by ordinary OpenSSH
lookup; they reject both ctl target selectors.

## Port forwarding

`port add` defaults to TCP. Choose `--protocol udp` for datagrams or
`--protocol any` to forward both TCP and UDP on the same local port:

```sh
ctl -H work port add 5353:127.0.0.1:5353 --protocol udp --id dns
ctl -H work port add 8080:127.0.0.1:8080 --protocol any --id service
ctl -H work port list
ctl -H work port remove dns
```

The list includes each forward's protocol. Repeating an add without `--id`
reuses a matching forward only when both its endpoints and protocol match.
UDP and `any` require updated local ctld and remote ctl-agent components.
Existing forwards without a protocol retain TCP behavior.

## Caller-owned SSH credentials

Applications can select an explicit endpoint and credential for temporary
`shell` and `exec` calls. Put these options before the subcommand:

```sh
ctl --destination operator@192.0.2.10 --port 2222 --identity-file ./instance-key exec -- uname -a
ctl --destination 'operator@::1' --port 2222 --identity-file ./instance-key shell --plain
```

`--user` and `--port` override the temporary endpoint. Without an explicit
credential, authentication retains the ordinary ctl-managed policy. Supplying
`--identity-file`, `--password-fd`, `--password-socket`, or `--password-pipe` instead selects a fresh,
caller-owned connection: no existing master, configured identities, identity
agent, alternative authentication method, saved credential or Keychain fallback
can rescue an incorrect supplied credential. Credential sources conflict.
The private key must be usable without an agent or a passphrase prompt. ctl does
not offer passphrase or PIN prompts, or retry with a different credential.

ctl resolves the SSH alias's endpoint and host-key settings, then uses an isolated
OpenSSH configuration. Host-key verification and known-hosts policy remain in
effect. When OpenSSH requires first-use confirmation, ctl displays its full host
authenticity and fingerprint prompt on the caller's controlling terminal and
reads the confirmation there: `/dev/tty` on Unix, or `CONIN$`/`CONOUT$` on Windows.
This works independently of redirected command stdin. The supplied password is
never used to answer a host-trust prompt. OpenSSH records an accepted key in its
configured known-hosts files as usual; changed-key, revoked-key, and strict
host-key policies retain OpenSSH's normal behavior.

Without a controlling terminal, a connection that needs host-trust confirmation
fails without prompting. For unattended use, provision trusted host keys in the
configured known-hosts files beforehand. Already trusted hosts and configured
noninteractive host-key policies continue to work. Host-trust confirmation is
separate from credential delivery: only that first-use trust prompt can read the
terminal; passwords use the supplied credential channel, and command stdin
remains available for application data.
Background channels cannot prompt while ctl's terminal UI owns input. An explicit
reconnect can ask for confirmation after the UI releases the terminal.

Default known-hosts paths retain profile names containing spaces. Ambiguous
custom known-hosts path lists are rejected instead of changing which files are trusted.
Configured proxy authentication is rejected in this mode; use a directly
reachable destination. This mode neither creates saved hosts nor edits SSH
configuration. Persistent `shell` sessions still require the remote ctl-agent
and ctmuxd; `shell --plain` and `exec` need only SSH.

On Unix, pass `--password-fd N` with an inherited readable **pipe or socket** at
FD N >= 3. File descriptors 0, 1 and 2 remain command stdin/stdout/stderr.
The parent writes exactly one password and closes its writing end. ctl claims
and closes the inherited descriptor before starting any subprocess, reads a
bounded payload until EOF, and rejects a missing EOF after five seconds. Regular
files are rejected. Example using Node's process API (Bun callers can use the
socket alternative below without depending on extra-FD stream ownership):

```ts
import { spawn } from "node:child_process";
import type { Writable } from "node:stream";

function execute(password: string, command_input: Uint8Array) {
  const child = spawn("ctl", ["--destination", "operator@192.0.2.10",
    "--password-fd", "3", "exec", "--", "cat"], {
    stdio: ["pipe", "inherit", "inherit", "pipe"],
  });
  (child.stdio[3] as Writable).end(Buffer.from(password, "utf8"));
  child.stdin!.end(command_input);
  return child;
}
```

For Bun or other socket-oriented Unix callers, use `--password-socket PATH`.
The caller creates a short, private directory with mode 0700; ctl verifies its
ownership and permissions, creates the Unix socket, and removes only its own
socket on completion or failure. The parent connects with `node:net`, sends the
password and closes the connection. It owns cleanup of the empty directory.
This is a socket endpoint, not a file containing the credential. Standard stdin
remains available throughout. Existing endpoints and public/symlink directories
are rejected.

On Windows, use `--password-pipe \\.\pipe\ctl-password-UNIQUE_NAME` instead.
ctl creates an exclusive local-only pipe with an owner-only DACL and
non-inheritable handles. The parent connects using `node:net` (also supported by
Bun), writes the password and closes the connection. Connect within five
seconds; transient not-found errors while ctl starts can be retried. Numeric
Unix descriptors are explicitly rejected on Windows. See the Bun handoff
fixture in `tests/fixtures/caller_handoff.mts` for both platform transports.

Passwords are 1..4096 UTF-8 bytes without NUL, CR or LF. Leading/trailing spaces
are preserved; no trimming or newline terminator is supported. Never put a
password in argv, environment variables or a file. ctl's internal askpass bridge
delivers the supplied password without a terminal password prompt. The password
buffer exists only in memory for this invocation, including persistent-shell
reconnections, and is zeroized when the invocation ends. It is never returned to
the caller, logged, audited, or saved. Terminal interaction, command input/output
and exit status remain independent of the password channel.

## Sessions and panes

Run `ctl workspace` or `ctl ctmux workspace` for the
[multi-host terminal overview](../../apps/tui/README.md#workspace).
Choose a saved host with **Tab** and **Enter** to connect using its preferred
route. Use **/** to search, **+** to create a session and **Ctrl+B d** to
return to the overview. `ctl -H build workspace` opens only the selected host.

Use `ctl session` to manage a group of terminals and `ctl pane` to work
with an individual terminal. Both use the same target as `ctl ctmux`.
For example, prefix each command with `ctl -H build` in place of `ctl`
to work on a saved host. The existing `ctl ctmux` and standalone `ctmux`
commands remain available.

```sh
ctl session create dev --cwd /srv/project
ctl session list --json
ctl pane list dev --json
# Set $editor to the terminal_id in this session.
ctl pane split "$editor" --vertical
ctl pane list dev
# Set $tests to the new terminal_id.
ctl pane move "$tests" --right "$editor" --percent 40
ctl pane send "$tests" 'cargo test' --enter --if-idle
ctl pane capture "$tests" --lines 50
```

| Task | Command |
| --- | --- |
| Start detached, optionally with a program | `ctl session create [NAME] [--cwd DIR] [-- PROGRAM ARGS...]` |
| Inspect sessions, viewers or layout | `ctl session list [--unused] [--json]`, `ctl session clients [SESSION] [--json]`, `ctl session view SESSION` |
| Attach to an existing terminal | `ctl session attach SESSION [--read-only] [--resize]`, then Ctrl+] to detach |
| Rename or end a whole session | `ctl session rename SESSION NAME`, `ctl session terminate SESSION` |
| Find stable IDs and layout revisions | `ctl pane list [SESSION] --json` |
| Inspect a pane or watch changes | `ctl pane state ID --json`, `ctl pane watch [ID] --topic status,layout,presence --json` |
| [Read rendered text](../../ctmux/cli/README.md#capture-pane-text) | `ctl pane capture ID [--lines N] [--join-wrapped] [--json]` |
| [Send input](../../ctmux/cli/README.md#send-pane-input) | `ctl pane send ID TEXT [--enter]`, `ctl pane send ID --stdin`, `ctl pane send ID --key Ctrl+C` |
| [Arrange running panes](../../ctmux/cli/README.md#arrange-running-panes) | `ctl pane move ID --below ANCHOR`, `ctl pane float ID`, `ctl pane detach ID`, `ctl pane dock ID` |
| Give a split its own session | `ctl pane promote ID --name scratch` |
| Close reversibly | Save the private JSON from `ctl pane close ID` and pipe it to `ctl pane undo --stdin` within 60 seconds. |

`list` and `watch` under `pane` use the 1.5.31 event feed. A list uses one
snapshot including hidden members. A watch follows an ID across sessions
or watches all terminals on that host if you omit the ID. Placement and
undo require 1.5.32, capture requires 1.5.33, and send requires 1.5.34.
With `--if-idle`, any input owner blocks the write, including a borrower
or a reconnecting viewer. A one-shot send neither declines a pending
[handoff](../../docs/ctmux-protocol.md#input-handoff-in-1535) nor extends
an idle loan.

## Persistent shells

```sh
ctl -H work shell                         # create a new persistent shell
ctl -H work shell --resume                # choose existing work; create if empty
ctl -H work ctmux --resume                # the same picker through ctmux
ctl -H work shell --session development   # attach by name, or create that name
ctl -H work ctmux rename-session -t development build
```

Inside the shell, **Ctrl+B s/w** or `:list-sessions` opens the session manager.
It can open, create, rename, or terminate sessions on the selected host.
For a new session, leave the name empty and press Enter for an automatic name.
Termination confirms the exact session and affects all its panes and viewers;
**Ctrl+B d** only detaches this client. Renaming requires ctmux 1.1.20.
`--resume` opens the manager without attaching or creating when sessions exist.
`ctl shell --resume` cannot be combined with `--session`, `--plain`, or `--cwd`.
`ctl ctmux --resume` cannot be combined with another ctmux subcommand.

Shell startup lets SSH authentication and gateway/VPN preparation finish under
their existing connection policy. Each ctmux exchange then gets its own
five-second deadline; initial pane checkpoints and lease confirmation have a
separate deadline. Quiet runtime connections remain bounded. Timeout messages
identify the endpoint, operation, and phase instead of only saying
`deadline has elapsed`.

An inconclusive SSH control-master check (`ssh_status_unknown`), including a
control-command timeout, keeps background checks and pane recovery retrying.
These checks remain passive: uncertainty does not start authentication, prepare
a VPN, or replace a master. Authentication, invalid configuration, and explicit
disconnects still suspend recovery until the corresponding user action.
For a disconnected pane, the footer offers **Enter to reconnect**. This retries
the existing session and permits SSH authentication, including Touch ID when
required by ctld. The TUI temporarily releases the host terminal for password,
confirmation, and gateway/VPN preparation, then restores the same session.
Rejected or canceled authentication returns to the disconnected TUI until the
next explicit retry. Background recovery stays quiet. Reconnecting never creates
a replacement shell.

## Install

Once the packages are published:

```sh
# macOS: install the matching signed helper from its published GitHub release.
cargo install --locked ctl-cli ctlup ctmuxd ctl-taskd
ctl setup

# Other Unix and Windows clients.
cargo install --locked ctl-cli ctlup ctld ctmuxd ctl-taskd
```

The `ctl-cli` package installs `ctl`. The separate `ctlup` package installs the
installation manager. `ctld`, `ctmuxd`, and `ctl-taskd` each have their own packages.
Keep terminal/task companion versions aligned with the CLI. These daemons should
share the CLI's binary directory; `ctl setup` installs the macOS helper under
`~/.tokn/ctl/components/ctld/` after verifying the complete signed app bundle.
A downloaded official release updates `current`; caching a selected checkout or
embedded app leaves shared selections unchanged. Setup never restarts a daemon.

For remote sessions and tasks, the controlled machine needs `ctl-agent`,
`ctmuxd`, and `ctl-taskd`. Remote VPNs also need `ctld`. Current full bundles
also install `ctl` and `ctmux` for inspecting state on the remote account.
In a new managed remote shell, these commands use the selected build:

```sh
ctl who             # Live inbound ctl service channels for this account
ctl who --json      # Connection IDs, reported client/device identity, source and start time
ctmux ls            # Terminal sessions managed by this account's ctmux daemon
ctmux clients       # Clients viewing those sessions
ctmux ls --unused   # Sessions with no current viewers
ctl task list       # Tasks managed by this account's task daemon
```

`ctl who` lists live service channels registered by updated gateways on this
account. If registration fails, the gateway reports the failure on stderr and
continues serving the channel. A client can own several channels. Older clients
can appear with an unknown label. From an
ordinary SSH login, use `~/.tokn/ctl/bin/ctl who` or add `~/.tokn/ctl/bin`
to `PATH`. Installation preserves the user's login shell configuration.

When `ctl` recognizes a missing or outdated agent on a Unix host, it prints a
`ctlup install` command for the selected host or SSH alias. Run it and
then reconnect. The updater verifies any saved machine ID and downloads the
runtime and updater from the same publication. Use `ctlup dev --host NAME`
to build a checkout for Linux x64 or ARM64 and install it on a saved host.
Use `ctlup install --from` for supplied build files.
Windows x64 SSH hosts also support managed installation; use
`ctlup install --ssh ALIAS --remote-platform windows` for a temporary
destination. Windows ARM64 currently supports portable desktop installation,
without whole-runtime bundles.

On macOS, Touch ID-protected credential storage
requires the signed, provisioned `ctld` helper; Cargo installation alone does
not supply its Keychain entitlement. Setup uses the same selected helper as
status, startup, and restart. With no eligible local, shared, or bundled helper,
macOS setup downloads the release matching this CLI's version and architecture;
that release must be published.
`CTLD_BIN` remains an explicit override. Ordinary macOS debug builds first prefer
the provisioned signed helper for their checkout, and signed development CLI
builds prefer their matching embedded helper. Shared discovery then prefers
a verified compatible shared `ctld.app`, then its own bundled helper, then a
nearby desktop bundle. Without an eligible signed app, macOS selects the official
release for explicit setup; it does not implicitly choose an unsigned sibling
or `PATH` executable. Use `CTLD_BIN` to explicitly choose a manually managed
helper. Other Unix platforms and Windows retain sibling/`PATH` discovery. Packaged desktops
prefer their own bundled helper after any explicit complete-bundle selection.
Shared apps must match the native architecture and advertise a shared ctld,
lifecycle, and helper contract. Remote VPN routes require
ctld `1.1.13` and helper `1.1.2`. Their build identity is checked
against their own installation manifest; their release version, commit, and
fingerprint need not equal the CLI's.

Official macOS CLI downloads carry the complete matching signed `ctld.app`
inside the `ctl` executable. They install it under the same managed directory
when a command needs the helper and no compatible shared app is selected, or
when `ctl setup` selects that embedded app, without downloading it. Running
compatible daemons and passive status reads are preserved. A dedicated
[build/release command](https://github.com/tokn-ai/ctl/blob/main/docs/ci-bundles.md#build-a-cli-with-ctld-embedded)
compiles and bundles the helper; ordinary Cargo installation does not embed it.

Run `ctlup dev` from the checkout root to prepare a native macOS build.

```sh
ctlup dev
~/.tokn/ctl/bin/ctl passwords
~/.tokn/ctl/bin/ctlup status --json
```

If `ctlup` opens the shared Xcode project on first use, choose your Apple Team
under **Signing & Capabilities**, build the provisioning target once, and
rerun `ctlup dev`. The manager builds
the complete native command set, signs the copied `ctld.app`, and activates one
verified installation under `~/.tokn/ctl/ctlup/store/runtime/`. Stable commands live in
`~/.tokn/ctl/bin`. This uses the same active selection as other `ctlup` updates,
and status reports the development build immediately. Cargo profiles and target
directory configuration are preserved. The macOS desktop launcher delegates
to the same path automatically; no notarization credentials are needed.
See [local development builds](../../docs/local-bundles.md).

Cleaning Cargo outputs does not remove the installed daemon's executable or its
askpass, identity-agent, and proxy helpers. Running services retain their
existing installation until explicitly restarted.

Older checkout selections and embedded development helpers remain readable in
the immutable development cache for compatibility. `ctl setup` prepares
the helper selected by the shared resolver, including these checkout helpers and
`CTLD_BIN` overrides; it does not replace that selection with a published release.
Status inspects the same candidate without preparing it. It shows the source,
path, and archive hash separately from the running build; `--json` includes
`available_selection`. `ctl setup --json` retains its installation fields and
adds `selection` with the same identity. The archive hash identifies signed app
bytes, the source fingerprint identifies compiled inputs, and the checkout ID
identifies a path. None proves a helper was rebuilt after source edits.

Setup preserves all running owners; existing daemons require an explicit
restart to use the selected replacement.

Use `ctlup install` to select a source for a complete build and `ctlup update`
to follow the recorded channel. Both default to this computer. Repeat `--host`
to select saved hosts through their existing authentication and preferred
routes, or use `--ssh` for a temporary SSH destination. The GUI uses the same
updater. `ctl components status/restart/stop` inspect and control running services.

Add `~/.tokn/ctl/bin` to `PATH` for the stable commands. Launchers use the profile's
`ctlup/state/installations.json` to find the selected runtime and the independent
updater. Current channel and checkout builds and installations leased by running
processes are retained. Signed macOS helper apps are retained intact. An update
changes future launches and preserves running services and sessions. Restart or
reconnect separately.

```sh
ctlup install
ctlup status --json
ctlup update --check
ctlup release show --channel stable
ctlup install --host work --host jump-a --channel stable
ctlup update --host work --method vpn
ctlup install --ssh my-ssh-alias
ctlup install --host work --from /path/to/bundle-set --json
ctlup prune
```

`--from` supplies a complete build directory or archive for an explicit offline
installation. Use `--local-build` for native binaries; local macOS builds also
require `--ctld-package` with the signed app and its receipt. `install --channel`
records a published source after success. Use `ctlup bundle fetch` to retain
complete target bundles for deployment. See the
[component update guide](https://github.com/tokn-ai/ctl/blob/main/docs/component-updates.md)
for source formats, cancellation, and per-host results.

Use `ctlup install app --channel stable` or `ctlup install app --channel nightly`
to install the published ctmux desktop app on macOS, Linux, and Windows (native
x64 or ARM64). `ctlup update app` follows the app's recorded channel. Use
`ctlup dev --app` to build and install the app from the current source checkout.
Nightly desktop downloads require authenticated `gh` access to the Actions
artifact for the selected source revision. See the
[desktop app install guide](https://github.com/tokn-ai/ctl/blob/main/docs/component-updates.md#install-or-update-the-desktop-app)
for install locations and platform requirements. On Windows, launch the portable
per-user install from `~/.tokn/ctl/apps/ctmux.lnk`. GUI launch requires the
WebView2 Evergreen Runtime.
Each Windows desktop release also includes a standalone `ctlup.exe` download
named for its bundle and native target, with matching metadata and checksum.

VPN profiles remain in the local catalog. Use `ctl --host GATEWAY vpn start NAME_OR_ID`,
`vpn list`, and `vpn stop NAME_OR_ID` to run and manage a profile on an SSH host.
Use `--destination SSH_DESTINATION` instead of `--host` for a temporary gateway.
The gateway needs updated ctl-agent/ctld components with a matching vpnd worker. Its
VPN SOCKS5 listener stays on remote loopback; traffic travels through SSH.
Remote VPNs keep running until explicitly stopped, including after SSH disconnects.
Profile creation and removal remain local operations.

An ordered saved route can include `--gateway JUMP_ID --gateway vpn:PROFILE_ID`.
The VPN executes on the preceding SSH gateway. A first VPN step executes locally;
the existing `--vpn PROFILE_ID` option still selects a local VPN before the route.

## Use

```sh
ctl --help
ctl host create
ctl host list
ctl passwords
ctl passwords show ID
ctl passwords remove ID
ctl passwords clear
ctl vpn create
ctl vpn list
ctl vpn start NAME_OR_ID
ctl vpn stop NAME_OR_ID
ctl skill
ctl skill --list
```

`host create` opens a questionnaire and saves a host definition without
connecting or saving credentials. For scripts, use
`ctl host create NAME DESTINATION` with connection flags. With `--json`, prompts
use stderr and the saved host JSON is written to stdout. `host method add` adds an alternate
connection method to an existing host.

`passwords` (or `passwords list`) lists locally saved SSH passwords, legacy SSH
credentials, and identity-file passphrases through the selected signed helper.
`show` displays metadata only. Human-readable tables use compact `p-` and `k-`
IDs alongside names, accounts, targets or key paths, and state. Use the printed
ID, a full ID from JSON, a unique full-ID prefix, or an exact unique name with
`show` and `remove`. `--json` is available for all four actions and retains full
IDs. Listing and showing discover owned items directly from Keychain attributes
without reading secret values or starting a daemon. Keychain can request
authentication to complete discovery. Entries with missing or malformed metadata
remain visible with an `unknown` state; `show` explains what could not be checked.
Discovery completeness is separate from metadata quality. A failed scan reports
its specific reason, and an empty partial list does not claim no credentials are
saved. No metadata import command is needed.

`passwords remove` opens a picker when its selector is omitted and removes one
saved secret after interactive confirmation. `passwords clear` previews discovered
entries and, after confirmation, clears all owned SSH credentials and identity
passphrases, including legacy copies. All password commands require ctld helper
contract `1.1.4` for authoritative discovery; update the selected signed helper
if an older helper rejects it. Both removal actions require an interactive
terminal and have no `--yes` bypass. They retain private key files, hosts, VPN profiles, running
connections, and never-save preferences. These commands manage the local macOS
Keychain, so omit `--host`, `--destination`, `--method`, and `--remote-platform`.

`vpn create` saves an OpenConnect, OpenVPN or Tailscale profile offline.
For OpenVPN it checks a self-contained `.ovpn` file before prompting for any
separate credentials. Password input is masked. Run
`ctl skill ctl-vpn --file references/setup.md` for setup on the machine
that runs the VPN. `vpn list`
combines saved profiles from `~/.tokn/ctl/vpns.json` (or
`CTL_VPNS_PATH`) with runtime connections and their current SOCKS5 endpoints. It
never starts a daemon. Saved profiles stay visible as disconnected when inventory
is complete, or unavailable when it cannot be checked. `vpn start` connects a
saved profile through the broker's `vpnd` worker. Supply its exact stable
ID or unique exact name. `vpn stop` also accepts runtime VPN IDs. Omitting the
start selector opens a picker in an interactive terminal; stop does the same
with a current daemon. An older daemon uses its untargeted single-connection stop
directly. Scripts must supply a start selector; an untargeted stop requires at most one local
connection. All five commands support `--json`; create remains interactive and
returns saved metadata, while list returns a snapshot
with sanitized merged `entries`, raw runtime `connections`, and inventory warnings.
Older daemons can report their local connection, but unmatched saved profiles
remain unavailable when the inventory is incomplete. The CLI encrypts the full
catalog on first load. Keep `vpns.json.key` with it and retain access to the
system credential store. Headless Linux uses a private key file.

Use `vpn remove NAME_OR_ID` to delete a saved profile. Omitting its selector
opens a profile picker. Removal always requires interactive confirmation,
defaulting to No, and retains reusable Tailscale identities. There is no `--yes`
bypass. Stop any unneeded remote instances on their gateways first. Remove
or replace references in all saved host methods, including alternate routes.
Deletion requires readable host settings, complete local inventory and a
stopped local VPN. Remove never starts a daemon or stops a VPN automatically.

The bundled skills and references are available without a daemon, connection,
or source checkout.

Part of [ctl and ctmux](https://github.com/tokn-ai/ctl). See the
[repository documentation](https://github.com/tokn-ai/ctl#readme) for setup,
platform support, and usage.

Licensed under MIT.
