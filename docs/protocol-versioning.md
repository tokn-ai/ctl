# Published protocol contracts

Product releases, internal protocol builds, and published wire contracts have
separate meanings. Product releases such as `0.1.0` identify shipped software;
they do not imply a wire change. Each protocol has an independent integer build
and an independent published `major.minor.build` version.

- The patch/build increases when the protocol changes during development.
  Some builds never ship, so gaps are intentional. Implementation changes that
  leave the protocol unchanged do not require a new contract.
  Running development daemons also keep their advertised contract: adding an
  operation requires a new version even while the pull request remains open.
- The minor identifies a release cycle. After the current contract is released
  or frozen, the first protocol revision for the next cycle advances the minor
  once and increments the build. Further revisions in that cycle increment only
  the patch/build. Releasing freezes the final version without another bump.
- The major increases for an explicitly announced breaking change. Every later
  implementation in one major must support **every earlier published contract**
  in that major, across minor versions. There is no rolling support window.

For example, after ctld `1.0.12` is frozen, the next release cycle starts with
`1.1.13`. Another development protocol change produces `1.1.14`. Releasing that
cycle freezes `1.1.14`; the first protocol change for the following cycle produces
`1.2.15`. An implementation of `1.1.14` must still implement the earlier published
`1.0.12` contract. An announced `2.0.21` breaking release can drop major-1 support.
The build counter does not reset with the minor or major. These are project
contract versions, not ordinary SemVer patch promises.

## First published contracts

No earlier integer-only development protocol was published. This first contract
includes the negotiation envelope; it does not promise compatibility with those
unpublished wire formats.

| Protocol name | Internal build | First published contract |
| --- | ---: | --- |
| `ctmux` | 13 | `1.0.13` |
| `ctmux_control` | 1 | `1.0.1` |
| `ctld` | 12 | `1.0.12` |
| `ctld_lifecycle` | 1 | `1.0.1` |
| `ctld_helper` | 1 | `1.0.1` |
| `task` | 4 | `1.0.4` |
| `task_control` | 2 | `1.0.2` |
| `ctl_identity` | 3 | `1.0.3` |
| `ctl_maintenance` | 2 | `1.0.2` |
| `ctl_remote_vpn` | 1 | `1.0.1` |
| `ctl_mesh` | 1 | `1.0.1` |
| `ctl_forwarding` | 1 | `1.0.1` |
| `ctl_transport` | 1 | `1.0.1` |
| `ctl_files` | 1 | `1.0.1` |
| `ctream_agent` | 1 | `1.0.1` |
| `ctream_sdk` | 1 | `1.0.1` |
| `ctream_daemon` (host-local) | 1 | `1.0.1` |
| `ctream_browser` | 1 | `1.0.1` |

The experimental [`ctl_mesh`](mesh.md) contract starts at `1.0.1` (internal
build 1). Only `ctl` advertises it. An SSH invocation selects an exact version
with `mesh peer` or `mesh enter`, `--protocol`, the expected machine UUID
and an optional pinned account UUID. The destination checks the version,
local opt-in and identities before proceeding. `enter` opens a plain shell.
`peer` sends the version and machine UUID, then handles one directory
exchange, queue submission or public-key grant or revocation. Each JSON
frame has a four-byte big-endian length and a 64 KiB limit. The caller
checks the greeting before sending any request. Offline directory and
public-key request files carry the same version. Older CLIs without this
contract cannot join the experiment. Existing SSH and daemon contracts
and product versions are unchanged.

`ctl_mesh` **1.0.2** (build 2) adds [signed groups](mesh-groups.md). The CLI
still advertises and speaks 1.0.1 (build 1) for unsigned directory profiles.
Creating or joining a signed mesh selects 1.0.2 and rejects unsigned
exchanges with no retry on 1.0.1. Older binaries cannot read the additional
trust state. The 64 KiB framing and destination and account pins are unchanged.

The signed mode adds a device-signed challenge, a signed call binding its
target, group, revision, member, operation and nonces, and a signed receipt.
Pair verifies a device without disclosing a directory. Pull and push transfer
owner-signed, recipient-scoped revisions. Submit and key operations carry
signed controller requests and grants require a UTC expiry. Shell preflight
returns a single-use ticket for `enter`. Offline artifacts include signed
device cards, recovery-signed ownership, scoped policy updates and signed key
requests. OpenSSH verifies user certificates independently. Product versions,
ordinary SSH, agent, helper, desktop and daemon contracts are unchanged.

`ctl_mesh` **1.0.3** (build 3) adds first enrollment over a verified saved SSH
login. `mesh add` invokes `mesh bootstrap --protocol 1.0.3` with the optional
saved account pin. The first frame includes the version, a nonce, the expected
authority and group revision, a proposed name and any known device ID. The
device signs an offer binding the first frame, a second nonce and its public
identity. The owner signs a commit binding that offer and the recipient's
scoped update. The device signs a receipt over the commit after saving it.
The 64 KiB framing, signature format and stored membership data are unchanged.

Both endpoints must support 1.0.3 for `add`. There is no fallback to unsigned
enrollment. The CLI continues to advertise 1.0.2 (build 2) for signed files,
ordinary signed peer operations and shell tickets, and 1.0.1 (build 1) for
unsigned profiles. Pushing pending revisions sends individual 1.0.2 updates.
Product releases and all other named protocols are unchanged.

`ctl_mesh` **1.0.4** (build 4) adds
[one-time invitations](mesh-groups.md#invite-a-machine-without-ssh) between
two `ctl` processes. The private invitation line contains `ctl-mesh/1.0.4/`,
a socket address, a slash and a 12-digit code in three groups of four.
`mesh join` opens TCP to the foreground `mesh invite` listener and writes
`ctl_mesh/1.0.4/invite\n`. Subsequent packets use a two-byte big-endian
length. The code authenticates SPAKE2 with the Ed25519 group, party A
`ctl_mesh/1.0.4/join` and party B `ctl_mesh/1.0.4/invite`. Its result
supplies the PSK to `Noise_NNpsk0_25519_ChaChaPoly_SHA256` with the initial
line as prologue. The handshake has empty payloads. Each encrypted transport
packet carries one JSON message and fits in 65,535 bytes including its tag.

The joiner sends its name. The owner signs an invitation covering the
handshake hash, the enrollment challenge with version 1.0.4, the public
authority, roles and tags. The device offer binds this signed invitation.
The owner then sends a signed commit with a recipient-scoped update and the
device acknowledges it after saving. Both ends must support 1.0.4 for this
exchange. There is no downgrade. The CLI retains SSH bootstrap at 1.0.3
(build 3), signed files, peer calls and shell tickets at 1.0.2 (build 2),
and unsigned directory operations at 1.0.1 (build 1). Stored membership,
product versions and other named protocols are unchanged.

`ctream_sdk` starts at 1.0.1 (build 1) for local automation clients invoking
the `ctream` executable. The SDK selects `do TARGET --protocol 1.0.1` and
optionally `--window ID`. The CLI reads one JSON operation from stdin and
returns its JSON result on stdout. It supports target capabilities, PNG
screenshots, pointer and keyboard input, and window accessibility actions.
An unknown contract fails before dispatch. Display and window lists continue
to use the existing CLI JSON output. The remote `ctream_agent` contract stays
at 1.1.13 (build 13) with its earlier operations retained.
See the [TypeScript SDK and CLI operation reference](../ctream/sdk/README.md).

The remote VPN addition starts the next development cycle with ctld `1.1.13`
(build 13) and helper `1.1.2` (build 2), retaining their frozen initial contracts.
During that same development cycle, helper `1.1.3` (build 3) adds explicit
clearing of saved SSH credentials and identity passphrases. It retains support
for both `1.0.1` and `1.1.2`; clients using the new clear operation require the
updated helper.
Helper `1.1.4` (build 4) adds the `discover` credential request and `discovered`
response for authoritative, attribute-only saved-password discovery. Its entries
include saved SSH credentials and identity passphrases, retain identifiable
items with unknown metadata, and report scan completeness and specific warnings
separately. No secret values are returned. Discovery requires `1.1.4`; helpers
implementing earlier contracts reject the new request. Existing requests and
responses are unchanged, and `1.0.1`, `1.1.2`, and `1.1.3` remain supported.
Further protocol changes before release increment only their patch/build.
A broker channel selecting ctld `1.0.12` supports the original SSH and local VPN
routes; remote VPN route steps
require `1.1.13`. Proxy helpers must explicitly advertise helper `1.1.2` before
remote VPN routes are passed to them. Other helper operations retain `1.0.1`
behavior. The independent remote VPN channel negotiates `1.0.1` before identity
and credentials, using a stable marker rather than changing the marker per build.

Sequential broker requests advance `ctld` from `1.1.14` (build 14) to
`1.1.15` (build 15), retaining `1.0.12`, `1.1.13`, and `1.1.14`.
After negotiating `1.1.15`, clients may send the next request after the previous
request completes, without another handshake. Requests are never pipelined;
prompt replies remain part of their current request. Request errors close the
connection. Earlier contracts still close after one request. The CLI shares
one broker connection across terminal and task channel preparation, discarding
it on errors or cancellation. Wire message fields are unchanged.

Live shell recovery advances `ctld` from `1.1.15` (build 15) to `1.1.16`
(build 16), retaining `1.0.12`, `1.1.13`, `1.1.14`, and `1.1.15`. The additive
`watch_recovery` request registers an exact SSH target for the lifetime of a
dedicated streaming socket. The daemon acknowledges `recovery_registered` and
later sends `recovery_authorized` with a `generation` after successful grouped
wake authorization or an explicit committed connection. `generation` is a
monotonic broker event revision, separate from the console epoch used for wake
eligibility. Manual successes notify current matching watches, including watches
registered in the same console epoch. Notifications permit quiet recovery and
do not grant Keychain access. This channel accepts no further requests and closes
its registration on EOF. It is separate from sequential broker requests and
carries neither saved secrets nor native authorization contexts. Clients require
negotiated `1.1.16` before sending it; earlier brokers retain ordinary quiet
reconnect behavior without automatic wake authorization. Existing operation
shapes and semantics remain supported. The independent helper contract stays
`1.1.5` (build 5), lifecycle stays `1.0.1` (build 1), and the product release
version is unchanged by this protocol addition.

Protocol-aware port forwarding starts the next release cycle after `v0.1.2`
froze `ctld 1.1.16` (build 16). It advances `ctld` to `1.2.17` (build 17),
retaining `1.0.12` and every published `1.1.13`–`1.1.16`
contract. `configure_port_forward.forward` adds `protocol` (`tcp`, `udp`, or
`any`), with omission retaining TCP. `any` forwards both TCP and UDP on the same
local port. `list_remote_listeners` adds the same protocol selector; omission
retains the original TCP-only discovery. Listener entries add `protocol` (`tcp`
or `udp`), with TCP omitted to preserve historical wire shapes. Clients require
negotiated `1.2.17` before requesting UDP, `any`, or protocol-aware discovery.
Earlier selected contracts retain TCP-only list and forwarding behavior; updated
clients use TCP discovery with older brokers and report UDP forwarding unavailable.
The remote agent retains its original argument-free `listeners` command and
adds `listeners --protocol any` for protocol-aware discovery.

UDP transport introduces the independent `ctl_forwarding` contract `1.0.1`
(build 1), advertised by the agent and negotiated on the fixed `forward-udp`
SSH endpoint before sending a validated destination and bounded datagrams.
During that same open development cycle, `1.0.2` (build 2) adds multiplexed
datagram and close frames with nonzero peer IDs. One SSH command session serves
up to 64 independent UDP peers, preserving datagram boundaries and empty
datagrams without consuming a session per source port. Association queues are
bounded, and traffic in either direction renews the 60-second idle deadline.
Updated agents retain `1.0.1` single-peer framing for earlier clients; updated
ctld requires explicitly negotiated `1.0.2` before using multiplexed forwarding.
Bundle eligibility permits older agents without a forwarding advertisement for
their existing services, but any advertised forwarding contract must explicitly
intersect the client's supported set. UDP capability is checked again on the
operation's channel. TCP continues using OpenSSH forwarding. The identity,
helper, lifecycle, and other named contracts, storage schema versions, and
product release version are unchanged.

Shared remote service streams advance `ctld` from `1.2.17` (build 17) to
`1.2.18` (build 18), retaining `1.0.12`, every published `1.1.13`–`1.1.16`
contract, and `1.2.17`. The additive `open_service { target, control_path,
service }` request opens `ctmux`, `task`, or `udp` on the exact previously
selected SSH master. A successful `service_opened` acknowledgement permanently
hands that local socket to raw service bytes until EOF. This dedicated socket
accepts no further broker requests. Clients require explicitly negotiated
`1.2.18` before sending the request. Earlier contracts retain their existing
operations and framing.

The fixed `ctl-agent multiplex` endpoint introduces the independent
`ctl_transport 1.0.1` contract (build 1). It emits the stable
`ctl-service-transport` marker and a bounded published-contract offer before
accepting a selection and Yamux streams. Each logical stream starts with one
fixed service selector byte, with 0 selecting ctmux, 1 task, and 2 UDP.
Ctmux and task streams retain their existing
identity negotiation and service contracts. UDP streams retain
`ctl_forwarding 1.0.1` and `1.0.2`, including destination validation and peer
framing. Existing `connect` and `forward-udp` endpoints remain supported.

The broker lazily opens two shared agent command channels on each selected
physical control socket, including aliases resolving to that socket. The
Sessions group carries ctmux and task streams; Forwarding carries UDP streams.
Both active groups consume two SSH exec slots, or three with an optional master
lease anchor. Native TCP forwarding consumes no exec slots; Any combines native
TCP with UDP on Forwarding. A target disconnect closes its own streams while
other aliases retain theirs.

Each group independently bounds active service handlers to 64 and aggregate
service receive windows to 16 MiB. The two groups total 128 handlers and 32 MiB,
plus one 256 KiB server admission slot per group for rejecting excess streams:
the combined server receive bound is 32.5 MiB. Capacity, agent failures, and
buffering remain independent between groups, while both share the physical
master's network bandwidth. Slow readers have independent logical stream
backpressure, and closing one stream preserves its siblings. Losing one agent
closes only its group's streams; losing the physical SSH master affects both.
Each unused group closes after five seconds, allowing the master's ordinary
idle policy to resume once neither group is active.

Only the Forwarding agent has UDP services: they share one 32 MiB owned datagram
payload budget and at most 512 peer or setup sockets, whose receive buffers total
at most another 32 MiB. The Sessions group does not duplicate these UDP budgets.
Excess data is dropped, while exhausted socket capacity uses existing forwarding
error and close responses. Splitting the two groups and setting these resource
limits changes implementation policy without changing serialized fields or
negotiation. The ctld `1.2.18` contract (build 18) and `ctl_transport 1.0.1`
contract (build 1) remain unchanged. The `ctmux`, `task`, `ctl_identity`,
`ctl_forwarding`, helper, lifecycle, storage, and product release versions are
also unchanged by this addition.

Quiet SSH establishment advances ctld from `1.1.13` (build 13) to `1.1.14`
(build 14), retaining `1.0.12` and `1.1.13`. The additive `ensure_master_quiet`
request may reuse a master or create one without Keychain authentication UI,
OpenSSH confirmation, password entry, or credential-save UI. If user approval is
required, it returns the existing `authentication_required` response. Ordinary
`ensure_master` retains its interactive behavior. Clients require negotiated
`1.1.14` before sending the quiet request; with earlier brokers, background
reconnects send only passive `master_status` and require explicit interaction
when a fresh SSH connection is needed. This broker addition does not change the
independent helper or lifecycle contracts, or the product release version.

Reconnect authorization revocation advances `ctld_helper` from `1.1.4` (build 4)
to `1.1.5` (build 5). Credential `forget`/`clear` and identity `save`/`forget`
retain their existing request and response shapes, but every owned-secret
mutation publishes a shared nonsecret revision before modifying Keychain. This
also revokes approvals retained by a separately running updated broker. New
clients require explicit helper `1.1.5` support before sending a mutating
request, including any supplied passphrase; passive metadata and discovery
operations retain their earlier contract requirements. Updated helpers retain
`1.0.1`, `1.1.2`, `1.1.3`, and `1.1.4`, and provide revocation for old clients'
mutating requests too. Legacy helper binaries and brokers cannot implement this
cross-process policy; replace them before relying on reconnect approval reuse.
The independent `ctld_lifecycle` contract remains `1.0.1` (build 1), and the
product release version remains separate.

Shared ctmux pane zoom advances its open development cycle from `1.1.14` to
`1.1.15` (build 15), retaining `1.0.13` and `1.1.14`. Zoom commands and shared
zoom fields/events require the negotiated `1.1.15` contract. Older clients keep
the ordinary split layout and new clients report zoom unavailable on older
daemons.

Shared pane sizing advances ctmux from `1.1.15` (build 15) to `1.1.16`
(build 16), retaining `1.0.13`, `1.1.14`, and `1.1.15`. Weighted split layouts
and attached keyboard `resize_pane` requests require `1.1.16`. Earlier clients
receive the authoritative pane rectangles with weights omitted; compatible arrangement
updates preserve existing proportions, and ambiguous weighted restructures are
rejected.

Exact divider dragging advances that development cycle to `1.1.17` (build 17),
retaining every earlier contract. Its `resize_divider` operation carries view
identity, expected revision, split path, boundary index, and an absolute cell
position. Layout ownership notifications also require `1.1.17` and contain
`lease_status.notification: true`. Direct replies omit this field, which defaults
to false. A connection selecting `1.1.16` retains weighted keyboard resizing and
response-only leases; the client rejects divider dragging before sending a frame.
This protects running build-16 daemons that cannot decode the new operation.

Application-requested modified keys advance ctmux from `1.1.17` (build 17) to
`1.1.18` (build 18), retaining every earlier published contract. The selected
contract now guarantees restoration of each pane's xterm `modifyOtherKeys` level
in checkpoint payloads. No JSON message or field is added; `ctmux_vt_state`
remains format version 1 and carries a standard ANSI keyboard-mode preamble.
Earlier selected contracts omit only that generated preamble, retaining their
existing payload and raw-output semantics. New TUI clients enable mode-aware
encoding and mode-query replies under `1.1.18` and later supported contracts;
older daemons remain usable with legacy input. Host Kitty keyboard negotiation
is local to the TUI's host terminal and is separate from the named ctmux IPC
contract.

Attached pane rearrangement advances ctmux from `1.1.18` (build 18) to
`1.1.19` (build 19), retaining `1.0.13` and `1.1.14` through `1.1.18`.
The additive `swap_pane` and `break_pane` operations carry a request ID and
`target` with session ID, view ID, expected revision, and terminal ID. The daemon
checks source view ownership and membership atomically with the edit. The
correlated `pane_move_result` carries a swapped view, both promoted and source
views after a break, or a rejection. The split tree and its weights remain fixed
when swapping; promotion retains the running terminal and its input attachment,
and releases that terminal's attachments from the source view resize lease.
Clients require negotiated `1.1.19` before sending these operations. All earlier
contracts, including existing stateless arrangement operations, retain their
message shapes and behavior. Other named protocols and the product release
version are unchanged.

Session renaming advances `ctmux` from `1.1.19` (build 19) to `1.1.20`
(build 20), retaining `1.0.13` and every published `1.1.14`–`1.1.19` contract.
The additive one-shot `rename_session { session, name }` request returns
`session_renamed { session }`. It changes the root name without changing the
session/view/terminal IDs, running processes, layout, geometry, or leases. Name
validation and uniqueness remain daemon-owned. Attached viewers receive the
new name in the existing `view_snapshot` shape with an advanced view revision
so delayed older snapshots cannot restore the old name. Renaming to the current
name is a no-op. Clients require negotiated
`1.1.20` before sending rename, and updated daemons reject rename on earlier
selected contracts. Existing session operations keep their shapes and behavior.
Other named protocols, product release versions, and storage schemas are
unchanged.

Styled history starts the next release cycle, advancing `ctmux` from frozen
`1.1.20` (build 20) to `1.2.21` (build 21), retaining `1.0.13` and every
`1.1.14`–`1.1.20` contract. Paged physical history rows add optional typed style
spans with character offsets, foreground/background colors, and terminal
attributes. New clients validate these ranges before reconstructing history.
The selected contract controls history encoding: previous contracts receive
byte-identical plain rows; `1.2.21` hashes and pages styled rows. When style data
exceeds the existing 16 MiB page-transfer bound, only the newest complete row
suffix is retained and all manifest counts, logical tail, and truncation metadata
are derived from that same window. The plain legacy history window is retained.
Live checkpoints, raw output, and normalized logical-history format version 1
are unchanged. Other named protocols and the product release version are
unchanged by this addition.

Session statistics advance `ctmux` from `1.2.21` (build 21) to `1.2.22`
(build 22), retaining `1.0.13` and every published `1.1.14`–`1.2.21` contract.
Only connections selecting `1.2.22` receive the optional `session_history`
field on `heartbeat_ack`. It contains the attached terminal's current owning
`session_id` and full `retained_bytes` across all panes, including hidden ones.
Bytes count complete retained logical UTF-8 text with one LF per line, excluding
styles, live grids and incomplete wrapped prefixes; the normalized-preview cap
does not limit this full retained-history count. Clients can compare their loaded
history to the server total without downloading it to measure it. Older selected
contracts keep the original `heartbeat_ack { nonce }` shape and clients report
the total as unavailable. Heartbeat nonce semantics and other operations are
unchanged. Other named protocols, storage schemas and product release versions
are unchanged.

Client presence starts the next cycle after v0.1.2, advancing `ctmux` from
`1.2.22` (build 22) to `1.3.23` (build 23). It retains every previous published
major-1 contract. The new one-shot `list_session_clients` request returns
`session_clients`, containing each session and its process-grouped viewers.
Each viewer has a client instance ID, optional device label, application name
and version, connected and reconnecting attachment counts, and a `legacy` flag.
Newly negotiated attach/resume requests may include the optional outer
`client_identity` field; all earlier selected contracts keep their original
request shapes. Ordinary `list_sessions` responses remain unchanged on every
contract. Read-only attachments count as viewers; one-shot queries do not.
Counts cover every pane in the session's current composition. Disconnected
attachments are reported separately during reconnect grace, and older daemons
report presence as unavailable rather than implying that sessions are unused.

Inbound SSH client labels advance `ctl_identity` from frozen `1.0.3` (build 3)
to `1.1.4` (build 4), retaining `1.0.3`. A selection of `1.1.4` may include
`client_identity` with the same bounded process and display metadata. Under
`1.0.3`, clients omit that field and updated gateways reject its use. The
receiving account identity and subsequent service byte stream retain their
existing shapes and framing. These are client-reported labels, separate from
the authenticated SSH account and the receiving environment's stable ID.

The independent `ctl_remote_vpn` contract likewise advances from frozen
`1.0.1` (build 1) to `1.1.2` (build 2), retaining `1.0.1`. Only its new
selection may include the optional `client_identity` field. Existing VPN
requests, replies, account identity and raw TCP relay semantics are unchanged.
These additions let updated gateways register live ctmux, task and VPN channels
without requiring an inbound broker daemon. All other named wire contracts and
the product release version are unchanged.

Storage schema versions are separate. Changing a protocol contract does not
rename or migrate an on-disk schema.

## Negotiation and release mapping

The first handshake or control request contains an offer:

```json
{
  "protocol": {
    "build": 23,
    "version": "1.3.23",
    "supported_versions": ["1.0.13", "1.1.14", "1.1.15", "1.1.16", "1.1.17", "1.1.18", "1.1.19", "1.1.20", "1.2.21", "1.2.22", "1.3.23"]
  }
}
```

The server selects the highest **explicitly implemented** shared contract and
returns it as `protocol_version`. The client verifies that selection. Equal
majors alone are insufficient, and an unpublished build is never inferred from
a numeric range. If no contract is shared, the connection fails before the
requested operation. New clients use old-server messages and semantics when an
older contract is selected; new servers preserve old-client messages and
semantics. Optional features must be gated by that selected contract.

Daemon status and session/task handshakes return actual advertisements, separately
from the selected contract. A server can advertise `1.3.23` while one connection
selects `1.0.13`; diagnostics must retain both facts.

Every component's `--component-info` output declares the release mapping:
`build.version` is the product release, while each entry of `protocols` contains
`name`, integer `build`, published `version`, and `supported_versions`. Signed
ctld distribution manifests include that same protocol map and verify it against
the executable after signature verification. `ctld --protocol-version` prints
its published IPC contract; `ctld --protocol-build` prints the internal integer.

Source revision, source fingerprint, archive checksum, and signature identify
and verify a binary. They do not determine wire compatibility. Compatible
helpers from different product releases may be reused when their advertised
contracts intersect the client's supported set. Verified replacement checks
still pin the complete inspected binary and its metadata.

Remote bundle schemas 2 and 3 record complete `--component-info` metadata for
each shipped component. Schema 3 adds `ctl` and `ctmux` to the original four
services; schema 2 retains its exact four-component shape. Updated consumers
read both, while consumers that only understand schema 2 cannot install schema
3. Managed complete-bundle schema 2 likewise adds the client pair while readers
retain managed schema 1. These distribution schema changes are independent of
named wire protocols. Standalone CLI repair can reuse a local or cached bundle from
a different product release or source revision after verifying its own identity,
target, archive and binary checksums, and agreement with the archived manifest.
Eligibility requires explicit shared service contracts and compatible contracts
between the gateway, task daemon, ctmux daemon, and ctld VPN broker. Agent and task executable
metadata includes their consumed companion contracts; running daemon diagnostics
continue to describe the actual owner serving a connection. Reuse never restarts
that owner. Schema-1 bundles lack compatibility advertisements and remain eligible
only for the exact clean client revision. Network updates resolve a Nightly or
Stable publication. Temporary PR builds are selected by artifact. A development
checkout can also build a dirty Linux x64 or ARM64 working tree locally. Existing
bundle-set schema 2 and managed complete-bundle schema 1 retain their shapes.
Local dirty builds use the managed schema directly. CI and release bundles use
clean source revisions.

Distribution discovery adds channel-document schema 1, independently of the
named IPC contracts and product release versions. It contains `schema_version`,
`channel` (`nightly` or `stable`), and an absolute `bundle_set_url` under the
configured GitHub Pages bundle root. The bundle set names sibling target archives
and their component metadata. The updater rejects unknown schemas, unexpected
channel identities, unsafe URLs, incompatible targets and corrupt archives
before installation. Nightly bundle IDs include the UTC commit date. Earlier
retained Nightly bundles keep their original IDs. Temporary PR builds are resolved
through GitHub Actions. The named service contracts, internal protocol builds,
SSH framing and daemon negotiation remain unchanged.

The updater state under `ctlup/state/installations.json` has storage schema 2.
It contains active runtime, desktop, and updater selections, source metadata,
and retained runtime registrations. Storage layout 3 adds the runtime path
index. Layout 4 adds an updater path index for readable updater directories.
Layout 5 groups runtime and updater payloads by build label, then target.
Layout 6 puts the locally executable updater directly under its build label.
Layout 7 does the same for desktop packages that support named-path leases,
with a schema-1 `desktop-object-paths.json` index for exact lookup.
Path indexes coexist with the earlier indexes so retained executables can
lease their original paths. A verified manager advertises layout 7 through
`installation-layout-version`. SSH provisioning requires a layout-7 target
updater. This capability has no separate internal build.

The schema-1 published desktop manifest adds an optional
`installation_layout_version` field. A value of 7 or later declares support for
leasing the desktop from a build-labeled path. Checkout builds advertise the
same capability next to their existing build result. Packages without the
field or checkout marker use digest paths. Prior manifest readers accept the
additional field.

Inventory uses schema 2 and the private `ctlup-show-v2` marker. The previous
`ctlup-show-v1` schema did not carry the exact active origin. New inventory
from `status --json` includes optional `active_origin` and reports missing
payloads through `missing_builds`. The private `inspect-runtime --json`
retains the `ctlup-command-v1` status payload for activation verification.
The private `runtime-source` command adds the `ctlup-runtime-source-v1` reply
with the selected ID, origin, target, and missing flag. It lets an update use
the destination's tracked channel. The private `catalog-json` response
continues to use `ctlup-catalog-v1`.

The private `prepare-install` operation validates the registry before transfer.
The private `export-manager --sha256` operation writes the exact verified
updater bytes when they are retained, or exits with code 10 when they are
absent. The receiver verifies the transferred size and digest again.
For direct published installs, the client sends the exact bundle-set metadata
and can supply cached bytes. The target verifies the archive and replies with
`ctl-published-install-v1`. Pre-install download unavailability uses
`ctl-published-unavailable-v1` and exit code 12. Installation progress, bundle
manifests, named service protocol versions, and their internal builds keep
their existing formats and versions.

## Discovery and SSH framing

The default ctld socket or Windows pipe is keyed by the protocol major, such as
`ctld-v1.sock`, so changing an internal build or compatible minor does not hide an
existing owner. Ctmux and task discovery endpoints are already stable. Explicit
socket overrides retain their meaning.

Identified SSH channels use the stable `ctl-ssh-identity\n` marker. The agent
then writes a bounded identity-contract offer; the client sends its selected
`protocol_version`, and the agent connects or starts the companion daemon before
writing environment identity and relaying the selected service. Negotiation
precedes opening or starting that service; identity confirms it is ready.
The framing marker does not change for compatible builds or minors.

Unpublished v2/v3 agents remain eligible for the explicit repair offer. A
read-only legacy identity probe verifies the pinned environment before upload;
it sends no service requests and promises no legacy contract compatibility.

## Developing and releasing contracts

Keep the named initial contract constants immutable. Increasing `PROTOCOL_BUILD`
does not automatically publish another version: the advertised latest contract
and supported set are separate constants. Internal development must continue
implementing the advertised contracts; a breaking prototype cannot claim an old
contract simply because its major has not changed.

When the protocol changes, add its named development contract, retain every
earlier published entry in that major, implement any required codec/behavior
adapters, and gate new operations or fields by the negotiated contract. Advance
the minor only when opening a cycle after the previous contract is frozen;
additional changes within the open cycle advance only the patch/build. Tests
must exercise old-client/new-server and new-client/old-server behavior using
historical messages, alongside unsupported selections and malformed offers.
Do not advertise a contract until its implementation and compatibility tests
exist.

Every PR description must include a protocol statement. For each affected named
contract, record the previous and new contract versions and internal builds,
describe changes to operations, fields, or negotiation behavior, and state which
earlier contracts remain supported. Identify an announced breaking change
explicitly, and keep product release versions separate from protocol versions.
If the protocol is unchanged, write `Protocol changes: none.`

At release, freeze the final development contract and record the exact protocol
map in the release metadata. Do not increment the minor again at this point.
Resource bounds on metadata are transport constraints, never a policy allowing
earlier published contracts to be removed.

Component inspection opens the next maintenance development cycle at `1.1.3`
(build 3), retaining the frozen initial `1.0.2` contract for published-owner
restart preparation. Product release `v0.1.1` shipped maintenance `1.1.3`,
freezing that cycle without another version bump. The inspection contract
supports a fixed `inspect_components` request and reports
historical numeric ctmux control metadata separately from published protocols.
Numeric-owner restart preparation is available under `1.1.3` and later retained
contracts; it pins the successful historical control stream and requires the same separate confirmation as a published owner. This is an
explicit maintenance bridge, not a claim that numeric session protocol 13
implements published session contract `1.0.13`.

Remote stop opens the next maintenance cycle after `v0.1.1`, advancing
`ctl_maintenance` from frozen `1.1.3` (build 3) to `1.2.4` (build 4). It adds
`prepare_ctmux_stop`, `stop_prepared` and `stopped` messages.
Preparation pins the existing ctmux owner, checks the remote identity and waits
for a separate `confirm`; it needs no replacement binary. Stop negotiates only
`1.2.4`. Restart retains its `1.0.2` and `1.1.3` contracts; inspection retains
`1.1.3`. Their existing wire shapes are unchanged. Local stop reuses the existing cooperative shutdown request and ack from
restart, without changing `ctld_lifecycle`, `ctmux_control` or `task_control`.
Product release versions are unchanged.

Product release `v0.1.2` freezes `ctmux` `1.2.22` (build 22) and
`ctl_maintenance` `1.2.4` (build 4), alongside the unchanged named contracts in
the [v0.1.2 protocol map](releases/v0.1.2.md#protocol-contracts). Release
preparation introduces no wire change and increments no protocol version or
internal build. Every earlier published contract in the same major remains
supported; the release notes record their exact supported sets.

Product release `v0.1.3` freezes `ctmux` `1.3.23` (build 23), `ctld` `1.2.18`
(build 18), `ctl_identity` `1.1.4` (build 4), `ctl_remote_vpn` `1.1.2`
(build 2), `ctl_forwarding` `1.0.2` (build 2), and `ctl_transport` `1.0.1`
(build 1). Release preparation increments no protocol version or internal
build. The [v0.1.3 protocol map](releases/v0.1.3.md#protocol-contracts) records
all named contracts and their supported versions.

Raw attachment payloads advance `ctmux` from frozen `1.3.23` (build 23) to
`1.4.24` (build 24), retaining every previous published major-1 contract.
Under selected `1.4.24`, the daemon sends `output` and `history_page` with a
binary header and raw bytes inside the existing length-prefixed framing.
It allows up to 64 KiB of snapshot data per history page. Earlier selected
contracts retain JSON output and history pages and the 16 KiB history page cap.
Sequence numbers, history offsets, checkpoints, acknowledgements, other
messages, and the independent `ctmux_control` contract retain their existing
semantics. See the [ctmux attachment framing](ctmux-protocol.md#raw-output-and-history-frames-in-1424).

Read-only file browsing opens the development cycle after `v0.1.3`. It advances
`ctld` from `1.2.18` (build 18) to `1.3.19` (build 19), retaining every prior
published contract. The existing `open_service` request adds the `files` service
value; clients and brokers require selected `1.3.19` before accepting it.
`ctl_transport` advances from `1.0.1` (build 1) to `1.1.2` (build 2), retaining
`1.0.1`. Logical service selector 3 selects Files only under `1.1.2`; selectors
0–2 retain their existing meanings and remain available under both contracts.
Both peers validate the selected contract before opening or dispatching Files.
An older selected broker or transport reports the service as unavailable while
retaining terminal, task, and UDP service support.

The independent `ctl_files 1.0.1` contract (build 1) introduces bounded read-only
`metadata`, `read_file`, `list_directory`, and `git_status` operations after
`ctl-file-service\n` and explicit contract selection. Each logical stream owns
one request and response; concurrent streams share the Files agent group, and
closing one stream cancels its operation without affecting siblings. The fixed
`ctl-agent files` endpoint exposes the same framing for direct transports.
The broker isolates Files in a third group with its own 64-handler/16 MiB
receive bound and idle lifetime. All three groups total 192 handlers and 48 MiB
of service receive windows, plus three 256 KiB server admission slots (48.75 MiB).
Existing agents remain eligible for their prior services without a `ctl_files`
advertisement; any advertised Files contract must intersect the client's set.
The identity advertisement gains a protocol entry using its existing fields;
`ctl_identity`, `ctmux`, `task`, forwarding, helper, lifecycle, storage schema,
and product release versions are unchanged by this addition.

OpenVPN support advances `ctld` from `1.3.19` (build 19) to `1.3.20` (build 20)
and `ctl_remote_vpn` from `1.1.2` (build 2) to `1.2.3` (build 3). Both retain
every earlier contract in their major. A start request may carry the new
`openvpn` provider, with a bounded self-contained client profile and optional
username and password, only under the new contracts. Responses on earlier
contracts omit OpenVPN providers and connections. Older selections retain
VPN control and routes for OpenConnect and Tailscale. The remote channel's
client identity selection also remains available from `1.1.2` onward.

The previous container manager used shared-runtime marker `2` for OpenVPN and
marker `1` for OpenConnect and Tailscale. Saved profile schema `2` gained the
OpenVPN variant. Clients from before the addition cannot read documents
containing the new variant.

The [vpnd migration](vpn.md) replaces that implementation without changing a
published operation, field, version, internal build or negotiation. The matched
worker's private pipes stay within the VPN host. Encrypted catalog schema `3`
is a local storage change. Older clients cannot read a migrated file.

Product release `v0.1.4` freezes `ctld` `1.3.20` (build 20),
`ctl_remote_vpn` `1.2.3` (build 3), `ctl_transport` `1.1.2` (build 2), and
`ctl_files` `1.0.1` (build 1). The [v0.1.4 protocol map](releases/v0.1.4.md#protocol-contracts)
records the existing named contracts, internal builds, and exact supported sets
shipped in the release.

Port usage advances `ctld` from frozen `1.3.20` (build 20) to `1.4.21`
(build 21). Responses to `configure_port_forward` and `list_port_forwards`
can include `last_used_at_ms` on each status, in Unix milliseconds. Local TCP
accepts and incoming UDP datagrams set it. Disable acknowledges the final
observation for a matching rule. An absent timestamp means no observation is
available. All earlier published contracts remain supported and omit this field.
The same contract adds optional `passive: true` to `list_remote_listeners`.
This skips SSH masters that require sharing confirmation. Earlier clients
omit the field and retain explicit discovery. New clients only send passive
requests when the broker supports them. The `ctl_forwarding` agent protocol
and release version are unchanged.

Windows display support advances the standalone `ctream_agent` protocol from
`1.0.4` (build 4) to `1.0.5` (build 5). The new contract adds the `windows-N`
display target to capture and input and a `windows` discovery variant with
`number`, `name`, and physical desktop `bounds`. Capture uses dimensioned P6 RGB
frames. Input uses the `ready` handshake and dimensioned pointer moves, button,
physical key, and reset commands. Windows window capture and accessibility
operations are not part of this contract.

The agent retains Linux contracts `1.0.1`, `1.0.2`, `1.0.3`, and `1.0.4`,
including the `1.0.4` normalized accessibility bounds. New clients attempt
`1.0.5` discovery and fall back to `1.0.1` for older agents; Windows discovery
and operations require `1.0.5`. Earlier selections never emit the new display
variant. WSL executable launch and configurable SSH command selection are
client settings, independent of the wire contract. Other named contracts and
product release versions remain unchanged.

Windows window support advances `ctream_agent` from `1.0.5` (build 5) to
`1.0.6` (build 6). The `windows` and `capture-window` operations now accept
`windows-N` targets. The new `input-window DISPLAY WINDOW` operation uses the
same `ready` handshake and dimensioned pointer/button/key/reset commands as
Windows display input, scoped to the selected window. Window IDs are opaque;
clients return the discovered ID unchanged. Window frames remain dimensioned
P6 RGB. Accessibility operations remain unavailable on Windows.

All earlier contracts `1.0.1`–`1.0.5` retain their operations and shapes,
including Linux accessibility bounds under `1.0.4` and `1.0.5`. Clients continue
to use `1.0.5` for Windows displays and discovery, with discovery fallback to
`1.0.1`; Windows window operations require `1.0.6`. The new optional Rust
`ForwardWindowInput` capability has no effect on existing custom drivers.
Other named protocols and product release versions remain unchanged.

Capture driver selection advances `ctream_agent` from `1.0.6` (build 6) to
`1.0.7` (build 7). It adds two operations:

- `capture-drivers DISPLAY` returns JSON entries with `id`, `name`, and
  `scopes`, where each scope is `display` or `window`. The catalog lists
  compiled providers for the target platform; it does not guarantee runtime
  access, installed helpers, or compositor support.
- `capture-with-driver DISPLAY DRIVER [WINDOW]` selects a display or window
  capture provider. `auto` chooses the stock default for that source scope.
  An explicit provider ID never silently falls back to another backend.
  Before frame bytes, a JSON line of at most 4096 bytes including its newline
  identifies the actual `driver`
  and `format`: `{"type":"ppm"}` or
  `{"type":"fixed_rgb","size":[960,540]}`. The handshake is emitted when
  the source first writes frame bytes, after lazy initialization succeeds.

Stock display defaults are `linux.x11.ffmpeg`, `linux.wayland.grim`, and
`windows.dxgi`; their window counterparts are `linux.x11.composite`,
`linux.wayland.image_copy`, and `windows.wgc`. Catalog entries report their
supported scopes; WGC display capture is not implemented in this step.
Invalid, unknown, or incompatible provider choices fail before a successful
capture handshake. Input selection and its existing handshake remain separate.
Provider IDs are extensible strings of 1–128 ASCII letters, digits, dots,
hyphens, or underscores. `auto` is a request selector, never an actual driver
reported by a successful handshake.

Contracts `1.0.1`–`1.0.6` retain their operations, frame bytes without the new
prefix, default providers, and input behavior. Clients can use retained capture
operations with earlier agents when **Auto** is selected. Explicit provider
selection requires `1.0.7` and cannot be claimed after a legacy fallback.
The welcome preview/Start lifecycle and public Rust backend module split
introduce no additional wire changes. Other named protocols and product
release versions remain unchanged.

The driver-first catalog advances `ctream_agent` from `1.0.7` (build 7) to
`1.0.8` (build 8). The new `1.0.8 capture-drivers` operation takes no display
argument and returns every provider compiled into the connected agent, even
when no compatible display session is running. Each JSON descriptor contains
`id`, `name`, `scopes`, and `systems`; `systems` is an array of `x11`, `wayland`,
or `windows`. The existing `display`/`window` scopes are unchanged. A provider
may declare multiple systems and scopes. Clients use this explicit metadata
for tags and source matching rather than interpreting provider IDs, so custom
provider names follow the same contract as bundled drivers.

The stock Linux agent advertises its X11 and Wayland providers; the native
Windows agent advertises DXGI and WGC. Catalog discovery does not open a GPU,
capture a frame, launch a helper, or validate session permissions. Source
discovery and capture initialization remain responsible for runtime access.

All contracts `1.0.1`–`1.0.7` retain their operations and response shapes.
In particular, `1.0.7 capture-drivers DISPLAY` still returns only `id`, `name`,
and `scopes`, and `capture-with-driver` still uses `1.0.7` and its existing
startup handshake. Clients may fall back to per-target `1.0.7` queries against
discovered sessions when the full catalog is unavailable; that fallback cannot
discover providers for systems with no discovered session. Older agents still
support Automatic through retained capture operations. Input, capture frame
formats, other named protocols, and product release versions are unchanged.

Desktop-wide Windows window selection advances `ctream_agent` from `1.0.8`
(build 8) to `1.0.9` (build 9). The `windows` target names the current Windows
desktop for window listing, capture, and input. `1.0.9 windows windows` returns
the same window records as the monitor-scoped operation. Capture and input
use the selected window ID regardless of monitor. `1.0.9 capture-drivers windows`
lists providers for this target using the existing target-specific reply, and
`1.0.9 capture-with-driver windows DRIVER WINDOW` uses the existing startup
handshake. Whole-display capture/input still require `windows-N`.

Contracts `1.0.1`–`1.0.8` keep their request and response shapes, including
`1.0.8 capture-drivers` and the monitor-specific `windows-N` operations. Clients
can still query and open per-monitor windows with older agents. Frame formats,
input events, other named protocols, and product release versions are unchanged.

The latency probe advances `ctream_agent` from `1.0.9` (build 9) to `1.0.10`
(build 10). `1.0.10 ping` opens a target-independent stream on Linux and
Windows. The agent writes and flushes a single `!` byte on startup. It then
echoes and flushes each `?` byte on the same channel until EOF. The client
excludes startup from the round-trip measurement. Contracts `1.0.1`–`1.0.9`
retain their request and response shapes. Older agents leave the latency
measurement unavailable while continuing to serve the existing operations.
Other named protocols and product release versions are unchanged.

macOS window support advances `ctream_agent` from `1.0.10` (build 10) to
`1.0.11` (build 11). The new `discover` request can report the `macos_desktop`
session on a macOS agent. The target-independent `capture-drivers` reply adds
`macos` as a supported system and advertises `macos.screencapturekit` with
window scope. `capture-drivers macos` returns the target-specific provider
list. `windows macos` returns existing window records with IDs of the form
`macos-PID-WINDOWID`. The PID binds the selection to its owning process.

`capture-window macos WINDOW` and `capture-with-driver macos DRIVER WINDOW`
stream PPM frames. Explicit driver selection uses the existing capture-start
metadata. `input-window macos WINDOW` uses the existing `ready` handshake and
dimension-aware input messages. Input requires a capture already active for
the same window and ends when the capture closes. The macOS operations require
a graphical agent session with Screen Recording permission for window capture
and Accessibility permission for input. Linux and Windows retain their
existing targets and discovery and catalog responses under `1.0.11`.

`1.0.1`–`1.0.10` retain their request and response shapes. In particular,
retained discovery and catalog requests omit macOS-specific values, and
`1.0.10 ping` keeps its byte protocol. Clients try `1.0.11` discovery and
catalog requests first and fall back to the existing versions against older
agents. Other named protocols and product release versions are unchanged.

Product release `v0.1.5` retains the desktop and runtime service contracts and
internal builds from `v0.1.4`. The updater uses installation layout 7 and
inventory schema 2. The separate ctream preview uses `ctream_agent` `1.0.11`
(build 11) and retains `1.0.1` through `1.0.10`. See the
[v0.1.5 protocol map](releases/v0.1.5.md#protocol-contracts).

X11 window input starts the next cycle after `v0.1.5`, advancing `ctream_agent`
from `1.0.11` (build 11) to `1.1.12` (build 12). The new contract accepts
`input-window :DISPLAY x11-ID`, where `ID` is the selected window's nonzero
hexadecimal XID. The agent writes and
flushes `ready\n` when the target is available. It then accepts
`move X Y WIDTH HEIGHT` using captured frame coordinates, `button CODE 0|1`,
`key NAME 0|1`, and `reset`. Reset and EOF release held inputs. The agent
delivers synthetic X11 events to the selected window using SendEvent.

Contracts `1.0.1`–`1.0.11` retain their request and response shapes. X11
listing and capture continue to use the existing contracts. Full-display
input still uses XTEST under `1.0.1`. X11 window input requires an updated
agent and a successful window handshake. Other named protocols and product
release versions are unchanged.

Compressed video advances `ctream_agent` from `1.1.12` (build 12) to `1.1.13`
(build 13). `1.1.13 video-codecs` takes no arguments and returns a JSON object
with a `codecs` list of compiled codec options. It does not launch FFmpeg or
check display permissions. The agent checks encoder availability when capture
opens, and the viewer offers codecs it can decode.

`1.1.13 capture-stream TARGET DRIVER OPTIONS_JSON [WINDOW]` accepts `auto` or an
explicit capture driver. `OPTIONS_JSON` is a JSON argument bounded at 4096 bytes.
Its `options` object specifies `codec` (`auto`, `av1`, or `h264`), `quality`
(`low`, `balanced`, or `high`), and `max_fps` (an integer from 1 to 120). The
agent applies `max_fps` to configurable capture sources as well as encoded
delivery. Event-driven sources may produce fewer frames when content is idle.
This uses the existing `1.1.13` field and preserves retained raw operation
defaults. The `codecs` list contains one or two distinct concrete codecs
(`av1` or `h264`) the viewer accepts. An explicit `h264` preference accepts only
`h264`.

Once the first segment starts, the agent writes a JSON line bounded at 4096
bytes with the actual `driver` and a `video` object containing the selected
`codec`, `encoder`, `quality`, and `max_fps`. The following binary stream uses
one-byte tags and little-endian `u32` fields.

| Tag | Fields after the tag |
| --- | --- |
| `1` | Cropped width and height in pixels, followed by a new NUT stream carried in subsequent data records |
| `2` | Data length from 1 to 65,536 bytes, followed by that many NUT bytes |
| `3` | No fields. Marks clean completion of a stream that produced video |

Each dimension is 1–16,384 pixels, with up to 33,554,432 pixels per frame. A
capture resize starts a new NUT segment, resetting the decoder. The viewer
crops encoder padding to the announced dimensions before fitting the image and
mapping input. Contracts `1.0.1`–`1.0.11` and `1.1.12` retain their existing
requests and responses. Older agents continue serving raw frames through the
retained capture operations. Input, other named protocols, and product release
versions are unchanged.

Reusable automation sessions advance `ctream_sdk` from `1.0.1` (build 1) to
`1.0.2` (build 2). The new local command `ctream session TARGET [--window ID]
--protocol 1.0.2` reads newline-delimited JSON operations and writes one flushed
reply per line, in order. The request fields and successful result types match
`do`. A successful reply contains `ok: true` and `result`. A failed operation
returns `ok: false` and an `error` string. The limit is 64 KiB per request,
excluding the newline. Partial and oversized records terminate the session.
EOF between records closes its input and capture channels. The CLI continues
to serve the original one-request `do --protocol 1.0.1` contract.

Acknowledged input advances `ctream_agent` from `1.1.13` (build 13) to
`1.1.14` (build 14). The read-only `input-capabilities` request takes no
target and returns `{"sync":true}` on updated stock agents. The new
`input-sync TARGET [WINDOW]` operation uses the selected backend's existing
input handshake and event syntax. After each `sync\n`, the driver flushes
`ok\n` once it has dispatched preceding events. An input failure ends the
channel. The acknowledgement covers input dispatch. The application may
update its rendered or accessible state later. EOF releases held input.

Contracts `1.0.1` through `1.1.13` retain their input handshakes and events,
capture formats, and other operations. On older agents the client can keep
capture open and use EOF to confirm each physical input batch on a separate
channel. Wayland accessibility remains per request. Other named protocols
keep their existing versions and builds.

Host attribution advances `ctream_sdk` from `1.0.2` (build 2) to `1.0.3`
(build 3) and `ctream_agent` from `1.1.14` (build 14) to `1.1.15` (build 15).
The local `session TARGET --agent-id ID [--window ID] --protocol 1.0.3` opens
one remote `1.1.15 attributed-session TARGET ID [WINDOW]` channel. The host
validates the label and target, executes the same bounded newline-delimited
operations, and returns the same success/error envelopes as SDK build 2.
The session label stays fixed for its lifetime. Named sessions require the
new contract on both ends. Older agents reject the request before acting.

The host assigns session and action IDs, serializes mutations for named
sessions under its OS account, and records operation metadata and outcomes.
Operators can read that account's recent history with `ctream-agent activity`.
On macOS, `1.1.15 session-capture macos WINDOW LEASE` and
`1.1.15 session-input macos WINDOW LEASE` bind the raw capture and acknowledged
input to the same private 32-hex-digit lease for one named session. The capture
streams PPM frames and input retains the `ready` and `sync`/`ok` messages.

CLI SDK contracts `1.0.1` and `1.0.2` and agent contracts through `1.1.14`
retain their operations. Unnamed sessions keep their earlier behavior. The
TypeScript package version for these changes is `0.1.1`.

Generated agent IDs advance `ctream_sdk` from `1.0.3` (build 3) to `1.0.4`
(build 4) and `ctream_agent` from `1.1.15` (build 15) to `1.1.16` (build 16).
The new default CLI session contract generates an ID when `--agent-id` is
omitted. The TypeScript SDK generates one per client and passes it to every
session. A tagged ID consists of a lowercase ASCII word, a literal `#`, and
four lowercase hexadecimal characters. The existing 64-character limit applies.
The host accepts these IDs on `1.1.16 attributed-session TARGET ID [WINDOW]`.
Journal entries and request and reply envelopes retain their existing shapes.
Classic explicit labels can still use SDK build 3 and agent build 15. An
explicitly selected SDK build 2 continues to open an anonymous session.
The package version is `0.1.1`.

Live participants advance `ctream_agent` from `1.1.16` (build 16) to
`1.1.17` (build 17) and `ctream_sdk` from `1.0.4` (build 4) to `1.0.5`
(build 5). The TypeScript package is `@tokn-ai/ctream-sdk` 0.1.2.
The new host command `1.1.17 live-room TARGET AGENT_ID [WINDOW]` registers one
connection for that exact source. Its first newline-delimited JSON event has
type `snapshot`, with `self_id` and a roster of `participant_id` and `agent_id`
pairs. Subsequent events have type `joined`, `left` or `action`. A host-assigned
participant ID identifies each connection, including connections using the same
agent label. Closing stdin leaves the room.

A viewer can write a visual action on stdin for fanout. Actions describe
pointer motion, presses, releases, clicks, drags, scrolling, or a keyboard,
text or accessibility operation. Pointer positions are normalized to the
selected source. Keyboard and semantic indicators omit key names, typed text
and control arguments. Records are limited to 64 KiB excluding the newline.
Overlay events are transient. Joining or reconnecting starts with the current
roster. Capture, input and journal formats retain their existing contracts.

The local `ctream watch TARGET [--window ID] [--agent-id ID] --protocol 1.0.5`
command relays the live channel. The SDK's `watch()` iterator consumes its
events. On an updated host, existing attributed sessions also announce
presence and successful actions to their source's viewers. Older hosts
continue to serve their supported capture and input operations.

Desktop turns advance `ctream_agent` from `1.1.17` (build 17) to
`1.1.18` (build 18), and `ctream_sdk` from `1.0.5` (build 5) to
`1.0.6` (build 6). The TypeScript package is `@tokn-ai/ctream-sdk` 0.1.3.
Agents accept `turn-session TARGET AGENT_ID [WINDOW]` and `turn-room TARGET
AGENT_ID [WINDOW]` at build 18. The CLI selects these with
`session|watch ... --protocol 1.0.6`. A session accepts `acquire_turn` with
optional `ttl_ms` (default 10,000, maximum 30,000), returns a private
`turn_id`, and accepts that ID on mutations and `release_turn`. Failures
can include `code` (`busy` or `stale_turn`) and the current owner's
`owner_id`. Observations stay available throughout a turn.

A turn-aware subscriber receives a roster snapshot and then a `turn` event
with the holder's participant record and Unix-millisecond `expires_at_ms`.
Both fields are null when the desktop has no owner. Holder changes reach all
window and display rooms in the desktop's input domain. Pointer and action
overlays remain limited to the selected source. A journaled action can carry
its public `action_id` to correlate it with host activity.

The updated host admits input on retained protocols through the same
authority. Older sessions can receive a busy error in their existing failure
format. Retained watches continue to receive their original event shapes.
Windows monitors share the interactive logon session. macOS windows share the
user desktop. Linux conservatively groups the host user's X11 and Wayland
targets together because remote connections cannot reliably identify which
X display belongs to the same compositor.
Linux input paths that launch an external driver helper use kernel pidfds
(Linux 5.3 or later) to keep its admission valid through cleanup if the
agent exits unexpectedly.

The native viewer's build-18 `viewer-input TARGET AGENT_ID [WINDOW]` channel
retains the input readiness header. A GUI sends `take-turn TTL_MS` and
`release-turn` on that same connection. Each `batch COUNT` or scoped
`batch turn COUNT` is followed by that many input lines. The host replies
with `ok` after delivery or a JSON error containing the conflict code and
optional owner. The viewer keeps capture open during contention. A
disconnection or expired turn fences subsequent requests. An interrupted
action can have an unknown outcome after dispatch. The host never retries it.
`ctream-agent activity --details` adds the effective host account and, for
actions in a turn, a public `turn_ref`. The account is the effective OS user
on the display host. Two callers using the same SSH account share this
principal. The host assigns each connection a session ID, and the clients
choose their agent labels. The private token stays off the
journal and the watch channel. Legacy history remains readable.

Desktop daemon dispatch advances `ctream_agent` from `1.1.18` (build 18)
to `1.1.19` (build 19), and `ctream_sdk` from `1.0.6` (build 6) to
`1.0.7` (build 7). The TypeScript package is `@tokn-ai/ctream-sdk` 0.1.4.
The display host runs one on-demand desktop daemon. Public SSH, CLI and
platform workers connect locally. The daemon owns admission, durable audit,
driver dispatch, and confirmed overlay publication. Reaching a turn boundary
does not replay or roll back prior input.

Build 19 `turn-session` adds a top-level public `action_id` to journaled
mutation replies, including identified refusals. The `result` on success
remains null. `turn-room` includes daemon-confirmed action overlays and their
IDs, and filters transient action hints submitted by clients. For a native viewer, build 19 acknowledges a delivered batch with
`ok ACTION_UUID` and returns the same public `action_id` on a journaled
error. A turn-management acknowledgement remains `ok`. Earlier native
channels retain their original acknowledgement format. On macOS the
`viewer-capture macos WINDOW LEASE DRIVER [VIDEO_JSON]` and
`viewer-input macos LABEL WINDOW LEASE` operations bind control to one
subscriber's active capture even when several subscribers share its source.

The native viewer uses `viewer-observe TARGET LABEL [WINDOW]` to create its
participant. Its first private response line contains an opaque attachment
capability, followed by ordinary confirmed roster, turn, and action events.
`viewer-control TARGET [WINDOW [MACOS_CAPTURE_LEASE]]` and
`viewer-session TARGET WINDOW` consume this capability on stdin before native
input or semantic session requests. Only the creator receives the capability,
and closing its observer revokes the attached control lane. The observer and
controller appear as one participant. Two viewers with the same label retain
distinct participant IDs. Standalone input and older watchers remain available.

`ctream-agent activity --details` retains the history shape and adds optional
`refusal_code` and `owner_id` on denied input. The desktop daemon commits an
initial redacted row before calling a driver. Lost acknowledgements leave it
`unknown`. Confirmed input, its observer event when available, and its
requester's receipt have the same public ID. Previous session, watch and
capture versions retain their wire formats. Input arriving on those protocols
is still subject to daemon arbitration and audit.

Planned online daemon upgrades introduce the private host-local `ctream_daemon`
handoff contract `1.0.1` (build 1). The previous per-connection daemon
transport was unversioned. A relay offers lane format 1 before its first
application request. It receives an explicit readiness response and sends
complete request records. Each output frame carries the number of complete
requests consumed during that physical connection. A terminal switch frame
authorizes the relay to resume its private lane on the successor. Only a
request beyond the predecessor's confirmed boundary can be sent there.
Ordinary transport loss retains the existing uncertain-delivery semantics.

The management handshake and checkpoint also use format 1. The host's
`launch_context` operation supplies the running daemon's desktop connection
settings to the launcher. A standby restores and validates a private
checkpoint before the predecessor commits
the change. Roster identities, attachments and unexpired turn deadlines
survive the transfer. The standby inherits the running desktop's Linux
session locators and the path to the existing host action journal. Native
capture resumes on a complete frame. The first rollout accepts legacy
connections and defers a requested handoff while they are open. New relays
can use the previous transport on older hosts. The external `ctream_agent`
contract remains `1.1.19` (build 19), `ctream_sdk` remains `1.0.7`
(build 7), and the TypeScript package remains `0.1.4`.

Startup rollback advances the host-local `ctream_daemon` contract from
`1.0.1` (build 1) to `1.0.2` (build 2). A running daemon advertises
`upgrade_format: 2` in its status. A compatible standby requests management
format 2, which keeps the predecessor available until activation. During
startup the bound endpoint answers status with state `starting` and tells
relays that their connections are pending. The host records the previous
executable and the single retry against the handoff ticket. If the retry
exits before activation, the host reselects the previous executable and
restores the checkpoint. Activation consumes the checkpoint before admitting
application requests. Lane and checkpoint formats stay at 1. A missing
`upgrade_format` selects the original format-1 handoff, and upgraded daemons
continue to accept format-1 standbys. The external `ctream_agent` contract
remains `1.1.19` (build 19), `ctream_sdk` remains `1.0.7` (build 7), and
the TypeScript package remains `0.1.4`.

Native screenshots advance `ctream_sdk` from `1.0.7` (build 7) to
`1.0.8` (build 8) and `ctream_agent` from `1.1.19` (build 19) to
`1.1.20` (build 20). Package `@tokn-ai/ctream-sdk` 0.1.5 selects build 8
for a single read by sending `{"operation":"original_screenshot","protocol":"1.0.8"}`
on its existing attributed or turn session. The operation takes its target
from the session and returns a fresh native-size PNG in the usual screenshot
envelope. It accepts no input, target override or turn token. The standalone
host command `1.1.20 original-screenshot TARGET [WINDOW]` returns one P6 RGB24
image with the same frame bounds as raw capture.

The CLI relays this read transparently. Streamed screenshots use the existing
request and session versions, including on older hosts. Older hosts reject
the new operation and can serve subsequent requests on the same connection.
On Linux and Windows, host-local `ctream_daemon` advances from `1.0.2`
(build 2) to `1.0.3` (build 3). A read-only `original_screenshot` opening
sends the selected target and optional window to the desktop daemon and
returns one bounded RGB24 frame or a capture error. This uses the desktop
session's permissions when the caller connects over SSH. On macOS the
permissioned GUI worker handles the read. All earlier contracts remain supported.

Timed chords, relative movement and human takeover advance `ctream_sdk` from
`1.0.8` (build 8) to `1.0.9` (build 9), `ctream_agent` from `1.1.20`
(build 20) to `1.1.21` (build 21), and the host-local `ctream_daemon` from
`1.0.3` (build 3) to `1.0.4` (build 4). The TypeScript SDK package is
`@tokn-ai/ctream-sdk` 0.1.6.

An attributed or turn session accepts `hold_keys` with `keys` and integer
`duration_ms` (1–30,000), and `move_relative` with signed 32-bit `dx` and
`dy`. Each request selects `protocol: "1.0.9"` and takes the usual optional
turn token on a turn session. Older hosts reject these requests in their
existing failure envelope. Delegated synchronized input workers accept
`move-relative DX DY`; the public raw input vocabulary stays compatible.
The journal records the operation and its public action ID. Key names stay
private. A completed hold broadcasts the existing `press_keys` overlay.
Build-21 `turn-room` and `viewer-observe` also deliver confirmed
`move_relative` overlays with the requested deltas. The SDK selects this
through `watch --protocol 1.0.9`. Older watch contracts omit this event
and continue receiving the actions they support.

Host management adds `stop_input` and `resume_input` and reports the
`input_stopped` latch in status. The daemon invalidates turns when stopped
and reports `input_stopped` on turn-aware refusals. A request already waiting
for admission when the stop occurs stays invalid after resume. An implicit
request first received by the daemon after resume is eligible for admission.
Capture and observation stay available.
The delegated driver can negotiate a check of its in-flight input permission.
Revocation allows the release of keys and buttons already held. Closing the
participant's input stream also interrupts a timed hold.
The desktop saves a stopped latch across restart and handoff. The private
observer opening and checkpoint can also carry a relative-motion subscription.
The optional checkpoint fields are omitted for retained sessions with input
enabled. A standby that cannot restore a checkpoint rejects the handoff
before the predecessor switches its sessions. Upgrading an offline stopped host
requires starting the current daemon so it can validate this handoff.

Scoped mouse gestures advance `ctream_sdk` from `1.0.9` (build 9) to `1.0.10`
(build 10), `ctream_agent` from `1.1.21` (build 21) to `1.1.22` (build 22),
and host-local `ctream_daemon` from `1.0.4` (build 4) to `1.0.5` (build 5).
The TypeScript package is `@tokn-ai/ctream-sdk` 0.1.7.

On an attributed or turn session, `button_down` and `button_up` take a
`button` and a gesture UUID in `gesture_id`. Between them,
`button_move_relative` takes that UUID and signed 32-bit `dx` and `dy`.
Each request opts in with `protocol: "1.0.10"` and can include the turn’s
`turn_id` on a turn session. The public reply for these operations includes
the daemon action ID on a journaled success or failure and the conflict code
on a refused admission. Other requests retain the session’s existing reply
envelope. The host pins the selected worker across requests and releases
the physical button on explicit release, disconnect, expiry or emergency stop.
An open hold delays a planned handoff until released or expired.

SDK `watch --protocol 1.0.10` and host build-22 `turn-room` and
`viewer-observe` add confirmed `button_down` and `button_up` actions containing
only the button name. Scoped motion uses the build-21 `move_relative` event.
Older observer contracts continue to receive only their negotiated events.
Build 5 records the observer’s event vocabulary across handoff and accepts
the new scoped input commands. Existing SDK requests and raw input workers
keep their previous contracts.

Before sending its first scoped input command, the host relay negotiates
`enable_mouse_buttons` for its controller lane on a separate local connection.
An older daemon can reject this probe while the session continues to serve
existing requests. After negotiation, the checkpoint records the lane’s
required support. A standby that cannot restore it declines the handoff
before the predecessor switches sessions.

The first `ctream_browser` contract is **1.0.1 (build 1)**. It authenticates
fully gathered WebRTC offers and answers with the pairing token and binds
source, access and agent identity. It carries one video track and reliable
channels for control, source events and original PNG transfers. Browser
sessions reuse the existing desktop contracts: `ctream_agent` 1.1.22
(build 22), `ctream_sdk` 1.0.10 (build 10), and `ctream_daemon` 1.0.5
(build 5). Existing native clients keep their negotiated behavior.
[Browser wire contract](../ctream/browser/README.md#wire-contract)

Native audio advances `ctream_agent` from **1.1.22 (build 22)** to
**1.1.23 (build 23)** with three independent Linux audio operations.

| Arguments after version | Result |
| --- | --- |
| `audio-applications` | A JSON array of playing applications with numeric `process_id` and string `name`. |
| `audio-capture system` or `audio-capture application PID` | A newline-terminated JSON header followed by raw PCM on stdout. Closing stdin ends capture. |
| `audio-microphone` | A newline-terminated JSON header on stdout includes the new virtual input's `source_name`. Write raw PCM to stdin and close it to release the source. |

Both headers declare `format: "s16le"`, `sample_rate_hz: 48000`, and
`channels: 2`. Samples alternate left and right. Application selection uses
the audio server's process ID independently of a video target or window ID.
A viewer opens one `audio-capture` operation per selected source. Each capture
can run and close independently of other captures and the microphone stream.
Clients request build 23 only for audio. Earlier operations and deployed
video-only clients retain their negotiated behavior. The `ctream_sdk`,
`ctream_daemon`, and `ctream_browser` contracts retain their existing versions.

Every PR description must state its protocol changes, or **None** when there
are no changes. Include the previous and new contracts and the compatibility
impact. Keep PR titles brief; put protocol details in the description.

## Ctmuxd hotreload

Local hotreload advances `ctmux_control` from frozen `1.0.1` (build 1) to
`1.1.2` (build 2). The daemon retains `1.0.1` with its existing cooperative
restart and managed-session operations. Clients must negotiate `1.1.2` before
sending `inspect_hotreload` or `activate_hotreload`.

`inspect_hotreload` returns `hotreload_status` with availability, daemon PID,
instance ID, executable generation, and the latest reload outcome. The
`activate_hotreload` request pins that owner and generation and identifies the
replacement executable and its SHA-256 digest. An accepted request can return
`hotreload_accepted`. The client confirms activation over a new connection by
checking the reload ID, same daemon identity, new generation, and replacement
build and digest. macOS and Linux support activation. The `ctmux` data contract
remains unchanged at `1.4.24` (build 24) with every previous published major-1
contract retained. See [daemon hotreload](daemon-hotreload.md).

## Ctmuxd workspace recovery

The development `ctmux_control` contract advances from `1.1.2` (build 2) to
`1.1.3` (build 3). The daemon still accepts `1.0.1` (build 1) for cooperative
restart and managed-session operations and `1.1.2` (build 2) for hotreload.

Under `1.1.3`, a failed hotreload can advertise `recovery_allowed` in
`hotreload_status`. The new `restart_for_recovery` request pins the same
daemon PID, instance ID, generation, failed reload ID, and workspace profile.
The daemon commits its workspace before ending the old processes and returns
`restart_accepted`.
The durable workspace file has its own private format version. The `ctmux`
data contract remains at `1.4.24` (build 24).

## Ctmux history archives

The open `ctmux` contract advances from `1.4.24` (build 24) to `1.4.25`
(build 25). `archive_session` adds an on-demand read-only snapshot. The
`archive_ready` response declares the compressed length and binary tag `0x03`
carries raw zstd chunks. Earlier major-1 contracts remain available with their
existing behavior. `ctmux_control` stays at `1.1.3` (build 3). The private
hotreload checkpoint carries durable history cursors and pending rows. An
image that writes those cursors requires an incoming image that can read them.
See [read-only archives](ctmux-protocol.md#read-only-archives-in-1425).

## Ctmuxd data frame statistics

`ctmux_control` advances from `1.1.3` (build 3) to `1.1.4` (build 4).
The owner-only `get_frame_statistics` request returns `frame_statistics`
with cumulative counts and encoded bytes by data frame type, reasons for
checkpoints, and repeated history bytes. Clients negotiate `1.1.4` before
requesting statistics. Older control contracts retain their operations.
The `ctmux` data contract remains at `1.4.25` (build 25), including support
for the previously published major-1 contracts.
See [data frame statistics](ctmux-local-control.md#data-frame-statistics-114).

## Incremental ctmux history

`ctmux` advances from `1.4.25` (build 25) to `1.4.26` (build 26).
History manifests can carry a delta against the last acknowledged scrollback
on an attachment. The new `history_delta_request` reuses binary history pages
to fetch changed bytes. `history_received` confirms verified history and
`history_delta_unavailable` allows a full transfer of the same snapshot.
Earlier major-1 contracts retain their existing history transfer.
`ctmux_control` stays at `1.1.4` (build 4).
See [incremental history](ctmux-protocol.md#incremental-history-in-1426).

## Ctmux background screen updates

`ctmux` advances from `1.4.26` (build 26) to `1.4.27` (build 27).
An opted-in attachment can send `set_delivery_mode` and receive binary
`screen_delta` frames with explicit raw start and end offsets. Streaming
remains the default, and all earlier published major-1 contracts retain
their existing delivery behavior. `ctmux_control` stays at `1.1.4` (build 4).
Its existing statistics maps can include the new frame names.
See [background screen updates](ctmux-protocol.md#background-screen-updates-in-1427).

`ctmux` `1.4.28` (build 28) extends `1.4.27` (build 27) with absolute
positions, SGR and selected single-column Unicode glyphs in `screen_delta`.
The tag and raw offsets are unchanged. Both peers must negotiate 1.4.28
to use this form. This daemon streams to 1.4.27 viewers, and new receivers
still accept the earlier ASCII format. `ctmux_control` stays at `1.1.4`
(build 4). See [styled screen updates](ctmux-protocol.md#styled-screen-updates-in-1428).

## Compact ctmuxd handoff

Private ctmuxd handoff version 2 frames each pane's saved terminal state
separately and stores emulator buffers as UTF-8 text with ASCII style,
blank-run and row records. History text and raw terminal bytes are carried in
length-prefixed fields. An updated writer selects it only when the verified
executable advertises support through the private format query. The reader
accepts version 1, and the writer can still use it for an older executable.
There are no named protocol changes.
See [large pane checkpoints](daemon-hotreload.md#large-pane-checkpoints).

## Product release v0.2.0

The release ships `ctmux` `1.4.28` (build 28) and `ctmux_control` `1.1.4`
(build 4), retaining the earlier contracts. Other desktop and runtime service
contracts and internal builds match v0.1.5. The desktop workspace moves from
schema 8 to 10. The updater retains installation layout 7 and inventory
schema 2. Release preparation adds no further protocol changes.
See the [v0.2.0 protocol map](releases/v0.2.0.md#protocol-contracts).

## Windows local WSL forwarding

The `ctld` contract advances from `1.4.21` (build 21) to `1.5.22` (build 22).
It adds `configure_wsl_port_forward` and `list_wsl_port_forwards` for Windows
loopback TCP and UDP listeners targeting the default WSL distribution. Both operations
require the new negotiated contract and reuse the existing forward status
replies. All earlier contracts remain available. Shell selection uses the
existing `ctmux` command arguments. Optional WSL services use the existing
Linux agent contracts. No other named protocol or product version changes.

## Terminal program status

The first `ctmux` change after v0.2.0 advances `1.4.28` (build 28) to
`1.5.29` (build 29). [Program status](ctmux-protocol.md#program-status-in-1529)
adds `program_status.records` and `program_status.completion_count` to
shell snapshots on inspection, attachment, resume and live updates.
All earlier major-1 contracts remain supported and omit the field. The
private hotreload checkpoint retains live reports and an optional partial
OSC. The receiving image must understand that partial observer when present.
`ctmux_control` remains `1.1.4` (build 4). Desktop worker reports are local.
No other named contract or product release version changes.

## Compact history transfers

`ctmux` advances from `1.5.29` (build 29) to `1.5.30` (build 30).
[Compact history pages](ctmux-protocol.md#compact-history-pages-in-1530)
add binary tag `0x05` for full and incremental history. The new
`history_zstd_request` permits tag `0x06` for one page and takes an optional
`baseline_hash` for delta literals. Raw pages remain valid. All earlier
major-1 contracts retain their existing encodings. Page offsets, limits,
delta copies and hashes still describe the original bytes.
`ctmux_control` stays at `1.1.4` (build 4). Its existing statistics maps
can include the new request name. No other named contract or product
release version changes.

## Read-only ctmux events

`ctmux` advances from `1.5.30` (build 30) to `1.5.31` (build 31).
[`subscribe_events`](ctmux-protocol.md#event-subscriptions-in-1531) opens a
dedicated read-only stream for a host, session or terminal. Sequenced `event`
frames carry an initial snapshot, membership and selected status, layout and
presence changes. A gap precedes a replacement snapshot after overflow.
All earlier major-1 contracts retain their existing behavior. The new request
requires negotiation of 1.5.31. `ctmux_control` stays at `1.1.4` (build 4).
Its statistics maps can include `subscribe_events` and `event`. No other
named contract or product version changes.

## Pane placement and undo

`ctmux` advances from `1.5.31` (build 31) to `1.5.32` (build 32).
[Pane placement and undo](ctmux-protocol.md#pane-placement-and-undo-in-1532)
add one-shot `edit_pane` and `pane_edited`, optional source and destination
guards, a `layers` layout root with floating and detached members, and
the event removal reason `closed`. Only the direct close receipt contains
the single-use undo ticket. Membership can exceed the number of rectangles.

All previously published contracts remain negotiable. Earlier clients
receive a grid or single-terminal projection, and layered archives omit
the optional layout. The 1.5.31 event stream maps a close to `moved`.
`ctmux_control` stays at `1.1.4` (build 4). Its statistics maps can include
the new frame names. Other named protocols and the product version stay
unchanged.

## Live pane capture

`ctmux` advances from `1.5.32` (build 32) to `1.5.33` (build 33).
[Pane capture](ctmux-protocol.md#pane-capture-in-1533) adds `capture_pane`
with a terminal or session selector, an optional row limit and an optional
soft-wrap flag. Its one-shot `pane_captured` reply contains bounded UTF-8
text, IDs, the active buffer, dimensions, output boundary, physical row
count and truncation flag. It acquires no leases.

Capture requires the new contract. All earlier published contracts remain
negotiable with their existing behavior. `ctmux_control` remains at `1.1.4`
(build 4). Its statistics maps can include `capture_pane` and `pane_captured`.
Other named protocols and the product version (`0.2.0`) are unchanged.

## One-shot pane input

`ctmux` advances from `1.5.33` (build 33) to `1.5.34` (build 34).
[Pane input](ctmux-protocol.md#pane-input-in-1534) adds `send_pane`
with an exact terminal ID, bounded UTF-8 input and an optional `if_idle`
guard. The daemon replies with `pane_sent` carrying the terminal ID and
byte count. The new `input_lease_held` error reports a rejected guarded
write. Attached input still requires ownership.

Clients send the new request under 1.5.34 or later. Earlier contracts remain
negotiable with their existing behavior. The grouped CLI commands reuse
existing operations for listing, watching, capture, session and layout
changes. `ctmux_control` stays at `1.1.4` (build 4) and its statistics maps
can include `send_pane` and `pane_sent`. Other named protocols and product
version `0.2.0` are unchanged.

## Negotiated ctmux input ownership

`ctmux` advances from `1.5.34` (build 34) to `1.5.35` (build 35).
[Input handoff](ctmux-protocol.md#input-handoff-in-1535) adds `request_input`
for acquisition and timed borrowing, `respond_input` for decisions and
`input_for_lease` for revision-checked writes and automatic terminal replies.
Input lease snapshots can include `input_control` and changes can arrive as
unsolicited `lease_status` notifications. Earlier major-1 clients keep their
existing wire shapes and passive acquisition. A connected older writer
receives no prompt. Its nonempty input vetoes a request during the same
five-second window, and silence allows the transfer. The private daemon
reload checkpoint preserves an active loan and its monotonic deadline.
`ctmux_control` stays at `1.1.4` (build 4). Its statistics maps can include
the three new frame names. Other named contracts and product version `0.2.0`
are unchanged.

## Local Tailscale peer discovery

The `ctld` contract advances from `1.5.22` (build 22) to `1.5.23` (build 23).
After negotiating this version, clients can send `list_tailscale_peers` to
read devices from connected local Tailscale leases. Profile-scoped
`tailscale_peers` batches end with `tailscale_peers_complete`, including an
`incomplete` flag for partial results. All earlier contracts remain supported.
Clients skip the request on older daemons and retain installed-client
discovery. The existing VPN status exchange, `ctl_remote_vpn`, other named
contracts and the product release version are unchanged.

## Windows terminal daemon hotreload

The first `ctmux_control` change after v0.2.0 advances `1.1.4` (build 4)
to `1.2.5` (build 5). On Windows, `inspect_hotreload` advertises support and
`activate_hotreload` can replace the daemon process. The applied outcome adds
`previous_pid`. Clients verify it against the prepared owner and check the new
PID, unchanged logical instance, next generation, reload ID, digest and build.
Windows still reports unsupported and refuses activation when an earlier
hotreload contract is negotiated. Unix uses the original PID and omits the
new field. Contracts `1.0.1`, `1.1.2`, `1.1.3` and `1.1.4` remain supported.
The Windows console-host protocol and bootstrap format each start at private
version 1. The `ctmux` data contract stays at `1.5.35` (build 35). Other named
contracts and product version `0.2.0` are unchanged.

## Per-attachment scrollback windows

`ctmux` advances from `1.5.35` (build 35) to `1.5.36` (build 36).
[On-demand scrollback](ctmux-protocol.md#on-demand-scrollback-in-1536)
adds optional `history_rows` to `attach_session`, `resume_attachment` and
`request_checkpoint`. The optional `history_manifest.deferred_rows` reports
transferable rows preceding the requested suffix. When a budget is set,
the inline preview array is bounded to 1 KiB. Existing verification,
delta, compression, presentation credit and completion rules apply to the
selected window. All earlier negotiated contracts and clients omitting
the depth at open retain their full-window behavior. The client events
`replace`, `advance` and `history_ready` are local. Binary frame tags and
automation subscriptions are unchanged. All other named contracts and
product version `0.2.0` are unchanged.
