# ctl SSH transport

The `ctl ctmux`, persistent `ctl shell`, and `ctl task` commands carry a versioned
`ctmux-proto` or `ctl-task-proto` stream through an OpenSSH
remote command. There is no separate network listener, TLS identity, pairing format,
or outer application-authentication protocol. CLI and desktop service connections
use the stable `ctl-ssh-identity` framing marker,
followed by a bounded contract offer, the client's selection, and environment
identity before the selected service handshake. Direct command connections
request this framing with `--identity`; brokered logical streams retain the same
identity contract. Raw direct connections without identity retain the fixed
`ctl-ssh-v1` framing marker and negotiate the service directly.
Startup output cannot be mistaken for protocol frames. See
[published protocol contracts](protocol-versioning.md). The remote generates its
UUID in `~/.tokn/ctl/remote-id`. Stable commands under `~/.tokn/ctl/bin` use the
runtime selected in `~/.tokn/ctl/ctlup/state/installations.json`. See
[remote identity and recovery](ctmux-workspace.md#remote-identity-and-address-recovery).

## Connection command

`ctl ctmux` uses the canonical ctmux command implementation with a ctl-selected
transport. When global `--host`/`-H` selects a saved remote target, or top-level
`--destination` selects a temporary SSH destination or config alias, broker-backed
Unix clients open one-shot requests and interactive attachments as logical
streams in the Sessions group described below. Retained direct service
connections use the system OpenSSH client with the equivalent fixed argument
sequence for the default Unix remote platform:

```text
ssh -T \
  -o ClearAllForwardings=yes \
  -o ForwardAgent=no \
  -o ForwardX11=no \
  -o PermitLocalCommand=no \
  -o RemoteCommand=none \
  -- <destination> \
  'PATH="$HOME/.tokn/ctl/bin:$PATH"; export PATH; command -v ctl-agent >/dev/null 2>&1 || { printf "ctl-ssh-nf\n"; exit 127; }; exec ctl-agent connect --identity'
```

With `--remote-platform windows`, the suffix is `ctl-agent.exe connect --identity` instead
of `exec ctl-agent connect --identity`. This is an enumerated server-platform choice, independent
of the client OS, and currently requires the Windows server's default cmd.exe
shell. Both choices retain the same SSH options and binary protocol. Omitting
`--remote-platform` preserves Unix behavior; the option requires `--host`.

`ctl task` uses the same OpenSSH settings and target selection with an explicit
fixed service suffix:

| Domain | Unix remote command | Windows remote command |
| --- | --- | --- |
| ctmux | fixed PATH setup and presence check, then `exec ctl-agent connect --identity` | `ctl-agent.exe connect --identity` |
| task | fixed PATH setup and presence check, then `exec ctl-agent connect --service task --identity` | `ctl-agent.exe connect --service task --identity` |

The service is an enum selected by the command domain. Neither a socket path nor
an arbitrary service or shell command is accepted from the client.

`<destination>` is an OpenSSH destination or `Host` alias. Host-key checking,
user authentication, certificates, agents, proxy jumps, and ports remain
OpenSSH configuration. On Unix clients, `ctl` uses an explicit private OpenSSH
control master owned by `ctld`. Desktop methods with **Use SSH-config master**
enabled can instead reuse a configured master, preserving
`ControlMaster`, `ControlPath`, and `ControlPersist`; unconfigured sharing falls
back to a private master. This preference defaults on for SSH-config aliases
and off for direct and Tailscale methods. `ctl` never disables host-key
verification. These service transports disable agent forwarding and additional
forwards, and use only their fixed remote service command. The separate
`shell --plain`, `exec`, `ssh`, `scp`, and `port` entry points provide ordinary
shell/command/copy/forward operations without extending `ctl-agent`'s protocol.

After an explicit Connect, ctld saves the selected configured control socket in
bounded, owner-only endpoint metadata scoped to its daemon socket and target.
When ctld restarts on the same socket, status and existing-session requests can
check that exact endpoint without evaluating SSH configuration, authenticating,
or starting a VPN. A saved endpoint is only a discovery hint: it must still pass
the local OpenSSH control check. Shared endpoints remain externally owned, and
Disconnect removes the hint before releasing ctld's listeners. Explicit Connect
reevaluates configuration; passive checks keep using the previous selection.
Connections established before this metadata support need one explicit Connect
to register their endpoint. A committed private master has one local mux-client
lease held by ctld, so it does not expire merely because its application channels
are idle. The lease opens no remote shell and performs no credential access.
Explicit Disconnect and endpoint replacement release it and clear the private
lease record. Shutdown or a crash closes the descriptor, allowing OpenSSH's
five-minute `ControlPersist` timeout to resume once no clients remain. A new
ctld on the same socket [reclaims private leases](connection-authorization-reuse.md#broker-restart)
in the background when the recorded socket identity and local mux check agree.
Recovery never starts a new SSH connection. Network keepalives still bound
broken transports. Sleep or locking revokes credential
approval without intentionally tearing down an established SSH connection.
Configured shared masters retain their owner's OpenSSH lifetime and keepalive
policy; passive status checks never acquire a lease.

The lease relies on OpenSSH's local mux clients being counted as active channels
by [channel_still_open](https://github.com/openssh/openssh-portable/blob/V_9_9_P1/channels.c#L841-L880),
which suspends its [ControlPersist idle timer](https://github.com/openssh/openssh-portable/blob/V_9_9_P1/clientloop.c#L225-L251).
This is a broker implementation detail; no ctl protocol messages or versions change.

Without `--host` or `--destination`, transport-requiring `ctl ctmux` commands connect directly to
the current user's owner-only local `ctmuxd` endpoint and do not start SSH or
`ctl-agent`. The `ctmux-proto` request, attachment, detach, and reconnect behavior
above that transport is shared by both targets.

Local `ctl task` commands similarly use the per-user ctl-taskd endpoint. Remote task
create/start and other multi-request operations reopen the task stream on the
same target. `task attach` first obtains the interactive session ID from ctl-taskd,
then opens the ctmux transport on that target. A remote daemon's socket path is
metadata, never a client-side endpoint.

Background channels require the exact master selected by `ctld` and cannot
silently open a fresh SSH connection if it disappears. A broken SSH transport
cannot resume an existing channel. For ctmux attachments, `ctl` starts a
replacement channel and uses the `ctmux-proto` attachment token described below.

## Remote command

Updated broker-backed clients lazily open three shared `ctl-agent multiplex` SSH
command channels for the selected physical OpenSSH control socket. The Sessions
transport carries ctmux views, task connections, and their supplemental service
requests; the Forwarding transport carries UDP rules; the Files transport carries
read-only file, directory, and Git status requests. Aliases resolving to the
same socket reuse these groups. Each channel independently negotiates the
`ctl_transport 1.1.2` contract after `ctl-service-transport\n`; Yamux then carries
independently flow-controlled logical streams. Each stream selects ctmux (0),
task (1), UDP (2), or files (3) before exchanging that service's framing. Files
requires selected `1.1.2`; retained `1.0.1` accepts only selectors 0–2.

When all groups are active, they consume three SSH exec session slots on the
physical master, or four when the master also has a lease anchor. Adding views,
UDP rules, or file requests within a group adds logical streams rather than SSH
exec sessions.
TCP forwarding uses native OpenSSH forwarding channels and consumes no exec
session slots. An Any rule combines native TCP with UDP on the Forwarding group.

The dedicated local ctld `open_service` request requires ctld `1.2.18` and pins
both the target and selected control path. Selecting `files` additionally
requires ctld `1.3.19`. After `service_opened`, the broker
socket carries only that logical service until it closes. Closing a view closes
its stream while other views and rules retain their streams. Disconnecting a
target closes that target's streams; another alias sharing the socket retains
its streams. Each group has its own capacity, failure handling, and buffering:
at most 64 active service handlers and a 16 MiB aggregate service receive window.
Across all groups these limits total 192 handlers and 48 MiB. Each server also
reserves one 256 KiB internal admission slot to reject excess replacements
without closing sibling services, bringing the combined server receive bound
to 48.75 MiB. A full or failed group leaves the other groups available; all still
share the physical SSH connection's network bandwidth.
The broker closes each idle transport after five seconds. Losing one agent
transport closes its group's streams; losing the physical SSH master affects
all groups. All continue to use the exact authenticated OpenSSH master.
Earlier brokers and agents retain their published direct command endpoints.

UDP services on the remote Forwarding agent share a 32 MiB datagram payload
budget and at most 512 sockets, including setup sockets. Receive buffers are
separately bounded to 32 MiB across those sockets. These UDP budgets belong only
to the Forwarding group and are not duplicated for Sessions or Files. Excess UDP data is
dropped; new services or peers are rejected through existing forwarding responses
when the socket budget is exhausted. Other service streams remain available.

`ctl-agent connect` is a disposable, stateless process launched once per SSH
channel. The default service connects to the fixed per-user `ctmuxd` data endpoint;
`--service task` connects to the fixed per-user `ctl-taskd` endpoint. It starts only
the selected absolute-path companion daemon when necessary. Without `--identity`,
it writes `ctl-ssh-v1\n` to stdout after the daemon is ready, then copies raw bytes
in both directions. With `--identity`, it negotiates the identity contract before
starting the daemon and emits environment identity only after the daemon is ready:

```text
SSH stdin  -> ctl-agent connect -> ctmuxd data endpoint
SSH stdout <- ctl-agent connect <- ctmuxd data endpoint

SSH stdin  -> ctl-agent connect --service task -> ctl-taskd endpoint
SSH stdout <- ctl-agent connect --service task <- ctl-taskd endpoint
```

Completion or failure of either copy direction ends the relay and closes its
local IPC stream. Diagnostics use stderr exclusively. The connect command accepts
no arbitrary local socket, forwarded address, or service outside the ctmux/task
enum. The sibling owner-only `ctmuxd` maintenance endpoint is never exposed.
Taskd accesses that endpoint locally for managed interactive-session lifecycle;
the gateway itself cannot route to it.

### Read-only files and Git status

Each Files logical stream handles one independently cancellable operation. It
first performs the existing `ctl_identity` negotiation and publishes the account
identity, which the caller verifies before sending a file operation. The agent
then emits `ctl-file-service\n` and a bounded length-prefixed JSON offer for
`ctl_files 1.0.1` (build 1). After the client selects that contract, one bounded
JSON request and response use the same four-byte big-endian length framing.
The fixed `ctl-agent files` command exposes the same protocol without Yamux.
It accepts no path or arbitrary command in SSH command arguments.

Requests select `metadata`, `read_file`, `list_directory`, or `git_status` with
`path` and optional `cwd`. Relative paths require an absolute working directory
from the originating terminal. File reads add byte `offset` and `length` and
return base64 bytes with total size and EOF; directory requests add `offset`
and `limit` and return entries and an optional next offset. Git status returns
structured path/status entries. Failures return a typed error code and message.
The service performs no file writes or Git mutations.

Paths are limited to 16 KiB, file reads to 4 MiB, directory pages to 1,000 entries,
directory offsets to 100,000, and frames to 16 MiB. Startup has a ten-second
deadline and operations a thirty-second deadline. Concurrent requests use
separate logical streams over the shared Files transport. Each Files agent
admits at most eight operations through response delivery and returns `busy`
when that budget is exhausted. Closing one stream
cancels that request, including its Git subprocess, and leaves other requests
and terminal streams active. Closing the owning preview or collapsing a tree
request can therefore release remote work without disconnecting the host.

### Port discovery and UDP forwarding

The original `ctl-agent listeners` command returns TCP endpoints. The additive
`--protocol tcp|udp|any` option selects discovery transports, with each UDP
entry carrying `protocol: "udp"`; missing protocol retains TCP. Linux uses
unconnected UDP sockets and listening TCP sockets, and macOS uses `lsof` without
reading process arguments or environment.

`ctl-agent forward-udp` emits `ctl-udp-forwarding\n` and negotiates the independent
`ctl_forwarding 1.0.2` contract before accepting a bounded JSON destination
`{ host, port }`. Setup returns `ready` or a structured `error`. A successful
channel switches to bounded peer frames: a one-byte kind and nonzero eight-byte
big-endian peer ID, followed for datagrams by a four-byte big-endian payload
length and up to 65,507 payload bytes. Kind 1 carries a datagram, including an
empty one; kind 2 closes that peer association. Each rule carries up to 64
independent connected remote UDP sockets on one logical stream of the shared
agent transport. The retained direct `forward-udp` endpoint uses one SSH command
session for the same peer framing. Both peers release associations after 60 seconds
without traffic in either direction. The retained `1.0.1` contract uses one
remote UDP socket with the original length-prefixed datagram framing; new ctld
clients require explicit `1.0.2` support before sending a destination. This endpoint requires an authenticated SSH
command channel and accepts no shell commands or arbitrary local IPC paths.
The local ctld contract `1.2.17` adds `tcp`, `udp`, and `any` forwarding rules;
`any` forwards both transports on the same local port. Earlier selected
contracts keep TCP-only messages and semantics.

Starting with `ctld 1.4.21`, a forward status can include `last_used_at_ms`
on configure (including disable) and list. It records the most recent TCP
accept or incoming UDP datagram at the local listener, in Unix milliseconds.
Both transports of an Any rule share one timestamp. This measures client
attempts even when the destination refuses the connection. Listing sockets
and configuring the listener do not update the timestamp. Earlier negotiated
contracts omit the field. No per-connection messages are sent to the desktop.

The same contract permits `passive: true` on `list_remote_listeners`. This
requires an existing master and returns `authentication_required` for
masters configured to request sharing confirmation. The default remains
explicit discovery. Both modes use the selected socket without rereading
SSH configuration or opening a fallback connection.

Starting with `ctld 1.5.22`, Windows clients can use
`configure_wsl_port_forward` with `forward` and `enabled`, or
`list_wsl_port_forwards` without parameters. These operations address the
default WSL distribution and carry no SSH target. All listeners bind to Windows
loopback. TCP connects through `wsl.exe`, while UDP uses the existing
`ctl_forwarding 1.0.2` datagram service inside WSL. A combined rule becomes
active only when both listeners are ready. Replies reuse
`port_forward_configured` and `port_forwards`,
including `last_used_at_ms`. Listing rules never starts WSL. Both peers
require the negotiated contract before using either operation.

### Local Tailscale device discovery

With `ctld 1.5.23`, `list_tailscale_peers` takes no arguments. The daemon reads
only its connected local Tailscale leases. Each `tailscale_peers` response
contains a `connection_id` and up to 16 `peers` with `node_id`, `name`,
`dns_name`, `addresses`, `online` and `os`. A connected profile with zero
visible peers sends an empty batch. A final `tailscale_peers_complete` frame
ends the response. Its `incomplete` flag indicates that a probe failed, a
peer was invalid or the 8,192-peer limit was reached with peers remaining.
Clients discard unfinished responses. Ordinary VPN status, heartbeat and
remote VPN operations remain unchanged. Discovery never acquires a lease.

### Remote VPN requests

`ctl-agent vpn` is a separate, narrow SSH command. It emits the stable `ctl-vpn\n`
marker and a bounded published-contract offer. The client selects a retained
remote VPN contract. The agent validates the selection before writing the bounded
account identity. The client checks the saved owner identity before sending
settings or credentials. A
single length-prefixed JSON request selects `list`, `start` with a structured
saved profile, `stop` with an exact runtime VPN ID, or `connect` with a saved
profile ID and TCP destination. Responses use bounded JSON frames; successful
`connect` switches to raw bidirectional bytes. DNS names are passed to the VPN's
SOCKS listener and resolved remotely.

OpenVPN profiles require remote VPN contract `1.2.3` and broker contract
`1.3.20` at the VPN owner. Earlier contracts show OpenConnect and Tailscale
connections and expose only those providers to stop and route requests. The
agent negotiates a corresponding legacy broker contract when relaying one
of these earlier remote requests.

The agent selects its account's fixed local ctld endpoint. List, stop, and
connect never start ctld or a VPN; start may start the installed sibling ctld.
The remote owner keeps the VPN running independently of the disposable SSH
channel. VPN endpoints must be numeric loopback `socks5h` addresses, resolved
fresh for each stream. Other broker operations and arbitrary socket paths are
not exposed. The remote bundle includes ctld for this service.

Before execution, the Unix wrapper checks the managed and legacy PATH. If
`ctl-agent` is absent, it writes the fixed `ctl-ssh-nf\n` control marker to
stdout and exits. Clients map that marker to the install flow without parsing
localized shell diagnostics.

The endpoint is a Unix socket or an owner-restricted Windows named pipe.
Windows discovers `ctmuxd.exe` or `ctl-taskd.exe` beside `ctl-agent.exe`. Auto-start
detaches the daemon from the console and requests breakaway from the SSH job,
with null standard streams. If job policy disallows breakaway, startup fails explicitly. The
SSH gateway itself remains disposable and the maintenance pipe remains local.

Clients search for the readiness marker within the first 64 KiB of startup
stdout, tolerating banners and shell startup text, including text without a
final newline. Authentication and service markers share this limit. Buffered
identity and service bytes after readiness remain untouched; the service
protocol is strict. Platform probing, installation progress, inspection, and
restart preparation similarly discard only the prelude before their fixed
markers. After stdout starts, 30 seconds without another byte fails readiness;
time spent waiting for SSH authentication before stdout or answering the
authentication callback does not count. Startup files should still send
diagnostics to stderr.

An unsupported `ctl-ssh-*` marker fails immediately with a component update
instruction. The unpublished `ctl-ssh-v2` and `ctl-ssh-v3` agents must be replaced
with current `ctl-agent`, `ctmuxd`, and `ctl-taskd` components; they cannot serve the
current identified protocol. Missing readiness or excessive startup output
includes a bounded, escaped stdout preview and available SSH stderr diagnostics.

## Authorization boundary

SSH authenticates the device and user. `ctl-agent` adds no authorization or
capability registry; its environment ID only associates saved hosts with sessions. It runs with the SSH account's existing authority and
can reach only that account's fixed ctmux data or task endpoint.

This does not grant a successfully authenticated SSH account new local
authority: the same account can already connect to those owner-only sockets.
Task access permits registering and running commands with that account's
authority. Deployments using an SSH forced command must explicitly allow the
task form as well as the ctmux form to enable remote task execution. The Docker
target allowlists the two Unix commands above, including their fixed `--identity`
forms, and never evaluates the supplied SSH command as shell input.

## Reconnect lifecycle

`ctmuxd`, not `ctl-agent`, owns reconnect state. A successful initial attachment
returns an opaque memory-only token. After an unexpected transport loss,
`ctmuxd` retains that logical attachment and its input/layout leases for the
negotiated liveness interval, 30 seconds by default.

A replacement SSH channel sends `resume_attachment` with the token and the
renderer-applied raw output sequence. A valid token:

- reuses the same daemon-private attachment ID;
- immediately supersedes the prior transport generation, including a
  half-open one;
- preserves the attachment's existing input and layout leases;
- independently replays output from the renderer's requested sequence.

An explicit `detach` releases the attachment immediately and is confirmed by
`detached`. If the reconnect grace expires, `ctmuxd` forgets the token and
releases both leases. Tokens are random, session-scoped, never persisted or
logged, and disappear with `ctmuxd`; an invalid or expired token receives
`attachment_resume_rejected`, after which a client may open a new attachment
normally.

The PTY, shell, journal, checkpoints, and shell-awareness state remain owned by
`ctmuxd` throughout. No keyboard input is replayed after reconnect.

Task lifecycle requests and background log streams do not inherit ctmux's
attachment tokens or automatic resume. A closed task channel leaves the daemon
and its processes running. Clients can inspect task status and reopen logs;
`task logs <task> --after <sequence>` selects a cursor within the retained in-memory
log. Interactive task attachment uses the ctmux lifecycle above.

See [Proposal 0006](proposals/0006-remote-tasks.md) for the service boundary and
[remote setup](remote-mvp.md) for packaging, working directories, and persistence.
