# Proposal 0018: Replace daemon code while preserving live work

- Status: Proposed
- Created: 2026-10-12
- Experimental proof: [Unix PTY executable replacement](../../ctmux/daemon/examples/README.md)

## Summary

The first production command is `ctlup hotreload ctmuxd` on macOS, Linux and Windows.
It activates a verified replacement while retaining shell processes and PTYs.
Clients can briefly disconnect and reattach. Extending the same model to ctld
would allow its SSH connections and VPN tunnels to survive replacement.

This extends [Proposal 0012](0012-component-maintenance.md). Installation,
destructive restart, and live replacement remain separate operations.

## Motivation

Selecting a newer binary currently leaves a compatible running owner in place.
The existing restart paths deliberately terminate resources: ctld stops VPN
ownership and forwards, while ctmuxd terminates every session. Neither operation
can activate new code while preserving ongoing work.

## Design

Investigate full Unix program-image replacement using `exec`, with an explicit,
versioned runtime export/import format and an allowlist of inherited descriptors.
This replaces the executable and threads in place: the daemon PID remains the
same, preserving parenthood of existing shell and SSH children. No old frontend,
PTY owner, reaper, authorization worker, or forwarding worker remains running.
The user accepts keeping the same PID when all old code is replaced.

Exec requires an explicit transfer of runtime state. Rust/Tokio objects, parser
state, relay buffers, leases, and timers disappear when the program image changes.

Keep three private implementation boundaries inside the existing daemons:
component-owned semantic state export/import, an ownership-aware Unix resource
adapter, and one reload coordinator with an early restoration bootstrap.
Ordinary domain commands use the existing admission boundary rather than growing
individual reload branches. Client protocol DTOs and renderer dumps are not the
runtime state format. This structure must precede production activation support.

The isolated first proof is present as two executable examples and integration
tests. It validates actual image replacement, an unchanged PTY/shell, partial
output restoration, continued input, repeated exec, a returned exec error, and
original-child reaping. This does not accept or implement production hotreload;
the proposal remains Proposed while full runtime migration is unproven.
The initial OS proof passed on macOS and Linux, and strict workspace Clippy
passed. No production daemon or connection was changed by the experiment.

The next component gate is implemented: AVT exports/imports complete opaque
emulator and parser state, and ctmux-core exports/imports input-mode and
alternate-screen observer state. Thirteen AVT state tests cover a serialized
prefix checkpoint followed by a suffix compared with uninterrupted processing,
including partial controls, inactive screen buffers, resize, and deferred history
cleanup. Import validates invariants and tunable resource bounds; encoded input
must also be bounded by its caller before deserialization.

The A/B proof carries these state exports and separate pending UTF-8 bytes
through executable replacement, checking continuation against uninterrupted raw
output replay. Ctmuxd also has a bounded private checkpoint for one terminal's
runtime state, including physical and logical history, raw journal, frozen
delivery checkpoints, and shell metadata. The multi-pane daemon fixture now
composes that checkpoint with the session registry, attachment tokens and lease
deadlines, managed runs, and shell-reporter FIFO state. It carries both listeners
through exec and resumes clients on fresh transports. Production ctmuxd verifies
the candidate and drains admitted commands before parking its PTY workers and
transferring this state. Ctld's forwarding, SSH, VPN and helper resource handoff
remains future work.

The composed state-transfer proof passes on macOS and Linux, including six actual
image replacements. Existing daemon observer tests, AVT/core tests, strict
workspace Clippy and formatting checks pass. Protocol changes: none.

Windows uses a [persistent console host](../daemon-hotreload.md#windows-console-ownership)
from the first pane launch. The host owns the native consoles and provides
direct pipe and process handles. It stays on its initial build until the
endpoint closes. A verified daemon with a new PID takes over all terminal
I/O, parsing, state and client handling. The previous daemon exits. Older
Windows owners lack this transfer mechanism and refuse live replacement.

Ctld adopts the same OpenSSH masters and VPN containers, preserves anchor pipes,
and restores active forwarding streams including buffered bytes and half-close
state. Established `ctld --proxy-route` helpers also execute old ctld code;
complete replacement must upgrade those helpers or refuse while unsupported
helpers remain active. Existing OpenSSH and VPN engine programs are external
resources, not components upgraded by daemon hotreload.

Ctmuxd retains the original PTYs and shell children, imports all terminal and
history state, and restores session/view/terminal identities, layouts, revisions,
logical attachments, leases, deadlines, shell reporters, and task associations.
Renderer checkpoints are not complete runtime backups.

On macOS, existing network connections survive without reading credentials.
The native `LAContext` cannot be preserved by copying application approval
metadata. The user permits fresh Touch ID on the next protected credential use
after hotreload. Hotreload itself must not open authentication UI, retain old
authorization code, export plaintext credentials, or manufacture replacement
consent. In-flight native authentication makes preparation busy.

`ctlup hotreload ctmuxd` uses the shared Rust lifecycle client. Passive status
reports the executable build and reload generation independently of PID and
installed bytes. Proposed remote operations remain pinned to the machine and
account through fixed maintenance operations.

## Invariants

1. Hotreload preserves existing live resources; ordinary restart stays explicit
   and destructive. There is no hidden cold-restart fallback.
2. Successful activation replaces the entire selected daemon. Unix keeps the
   PID. Windows reports the PID transition and retains only the dedicated
   console host for its endpoint.
3. Exactly one owner reads, writes, mutates, or reaps each resource. Descriptor
   inheritance does not bypass owner validation or lifetime fencing.
4. A consumed output/relay byte is exported or committed before quiescence;
   input and uncertain mutations are never replayed.
5. Session identities, output sequences, history generations, lease ownership,
   child identities, VPN container IDs, and SSH correlation IDs stay stable.
6. Disconnect, pause, authentication-required, sleep, and credential/trust
   revocation policies are not cleared merely by changing executable generation.
7. Candidate validation, incompatible state, and unsupported resource failures
   preserve the original owner. Reload uncertainty is inspected by reload ID,
   not automatically repeated.
8. If exec returns an error, the old image can resume. After the kernel passes
   its replacement boundary, no old in-memory owner remains; failures during
   image replacement or arbitrary replacement crashes are not promised to be
   recoverable without losing daemon-owned resources.

## Protocol impact

`ctmux_control` adds hotreload inspection and activation in 1.1.2/build 2. The
released 1.0.1/build 1 remains supported for existing operations. The `ctmux`
data contract stays at 1.4.24/build 24. The private runtime checkpoint follows
its own versioning. A future ctld or remote hotreload would need corresponding
changes to `ctld_lifecycle` or `ctl_maintenance`.

## Out of scope

Retaining a previous daemon as a worker, upgrading OpenSSH or a VPN engine image,
restoring sessions after an arbitrary daemon crash or machine restart,
force-killing unsupported owners, and retrofitting handoff into already-running
legacy binaries that cannot cooperate.

## Unresolved questions

- What bounded quiescence and restoration budget can be demonstrated on both
  macOS and Linux with representative terminal and forwarding loads?
- Which runtime checkpoint formats will supported replacement pairs accept,
  including deliberate exec-back after a safe import failure?

## Detailed specifications

- [Hotreload investigation and proof gates](../daemon-hotreload.md)
- [Component maintenance](../component-updates.md)
- [Protocol versioning](../protocol-versioning.md)
- [Terminal protocol](../ctmux-protocol.md)
- [Credentials and scoped approval](0011-credentials-reconnect.md)
