# ctld

Per-user SSH connection and credential broker for ctl.

Installs `ctld`, the companion daemon used by `ctl` and the ctmux desktop app.
It owns shared SSH connections, port forwards, and per-profile VPN workers.
Port forwards select TCP, UDP, or Any (both). TCP uses OpenSSH forwarding;
UDP uses ctld-owned loopback sockets and one negotiated remote `ctl-agent`
datagram channel per rule, multiplexing independent peer sockets. Existing
rules without a protocol retain TCP behavior.

On Unix, ctld accepts local TCP clients and opens a stdio forwarding channel
on the selected private or shared OpenSSH master. It uses the
[OpenSSH multiplexing protocol](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.mux)
directly, so accepting a client requires no additional SSH process.
Stopping a rule closes its own listener and channels.

The optional `last_used_at_ms` status records the latest local TCP accept or
incoming UDP datagram, in Unix milliseconds. Any combines the two. The
timestamp survives reconnects of the same rule and is returned on disable.
It measures local use even if the destination refuses the connection. Status
checks never send traffic to a forwarded destination.

For [managed VPNs](https://github.com/tokn-ai/ctl/blob/main/docs/vpn.md),
`ctld` starts one `vpnd` per active profile. Bundles embed the matching
worker. When building from source install a matching `vpnd` alongside `ctld`
or set `CTL_VPND_BIN` to the trusted executable's absolute path.

Windows runs a per-user owner on a restricted local named pipe. OpenVPN and
Tailscale run natively. OpenConnect uses the Linux worker through the default
WSL distribution. Status and lifecycle operations never start a worker. Native
Windows local forwarding uses ctld-owned TCP listeners, a native `ssh -N -T`
health connection per forward, and a separate `ssh -W` process for every accepted
TCP connection. Authentication is noninteractive and requires credentials already
available to system OpenSSH, such as configured keys or its agent. Each process
reads the original SSH configuration, including aliases, hostname overrides and
proxy routes; ctld does not reconstruct a configuration snapshot. It suppresses
unrelated configured forwards and reserves `LocalCommand` for its internal
post-authentication readiness nonce. Windows Job Objects own SSH and proxy
process lifetimes through listener removal, daemon stop and daemon crash.

Windows OpenSSH does not support ControlMaster. Broker multiplexing and recovery
watches retain an explicit unsupported error; Windows clients use direct SSH for
interactive shells and remote commands. See [Windows support and CI](../../docs/windows-ci.md).

On Unix (including WSL), ctld keeps each committed private SSH master alive
with one local control-socket lease. After a restart on the same daemon socket,
ctld automatically reclaims the lease if the same master still answers.
Recovery opens no remote shell and reads no credentials. With ctld down and no
other clients, OpenSSH expires the master after five idle minutes. Disconnect
forgets the lease. Configured shared masters keep their owner's lifetime policy.
See the
[lifetime and authorization investigation](../../docs/connection-authorization-reuse.md).

Active `ctl` TUI shells register their exact SSH routes through the ctld 1.1.16
recovery-watch contract. On macOS, full wake and unlock can request one grouped
native authorization for exact saved-credential bindings of those open shell
routes. It prefers selectors remembered from successful connections and may
passively rediscover configured bindings after restart or expiry. DarkWake and
inactive hosts do not request it. Subsequent reads and SSH recovery are quiet;
cancellation or failure does not start another prompt loop.
Successful explicit `ctl` connections also notify matching open shells after
SSH readiness commits, including reuse of a live master. Notifications allow
quiet retries without granting credential access or opening native UI.
The batch retains independently revocable host grants, without caching passwords,
passphrases, or decrypted keys. Desktop embedded terminals keep their existing
Connect host flow. See [credential approval](../../docs/credentials.md#reconnect-approval).

On macOS, saved credentials and Touch ID require the signed helper with the
`dev.tokn-ai.ctl.ctld` identity and matching Keychain entitlement/provisioning.
`cargo install ctld` builds the executable but does not configure Apple signing.
Official version releases provide a Developer ID signed, notarized, and stapled
`ctld.app` for both macOS architectures. Run `ctl setup` to prepare the selected
helper under `~/.tokn/ctl/components/ctld/`; the desktop app is not required.
Setup preserves the complete bundle. Downloaded official releases update
`current` and the architecture/API selection. Preparing a selected embedded or
checkout app leaves shared selections unchanged. No setup operation restarts the
daemon. When there is no eligible local, shared, or bundled helper, setup
downloads the release matching the CLI's version and architecture.

`CTLD_BIN` explicitly overrides helper discovery. Ordinary macOS debug CLI
builds then prefer the checkout's provisioned signed helper; signed development
CLIs prefer their matching embedded helper. Shared discovery prefers a verified
compatible shared `ctld.app` before a bundled release or nearby desktop app.
With no eligible signed app, macOS selects an official release awaiting explicit
setup. Manually managed or unsigned helpers require `CTLD_BIN`; implicit sibling
and `PATH` discovery is retained on other platforms.
Compatibility requires the native target and explicitly shared ctld, lifecycle,
and helper contracts. Remote VPN routes require ctld `1.1.13` and helper `1.1.2`.
The installed helper's version and source
fingerprint need not match the CLI's. Its signature, provisioning, and build
metadata are still checked against its own installation manifest.

Prepare a native development installation with `ctlup dev`, or use
`pnpm ctld:build` to bootstrap and delegate to it on macOS. This builds all six
runtime commands and the manager, signs the copied `ctld.app`, and activates
the verified build under `~/.tokn/ctl/ctlup/store/runtime/`. Commands are exposed through
`~/.tokn/ctl/bin`; the desktop launcher delegates to the same builder.
Preparation preserves running services. See
[local development builds](../../docs/local-bundles.md).

Older checkout helper selections and embedded signed development helpers remain
readable through the immutable
`~/.tokn/ctl/components/ctld/development/<archive-sha256>/` cache. Setup, status,
startup, and restart use one shared Rust resolver, so setup prepares the same
checkout, embedded, shared, or explicit override chosen for activation. Status
only inspects it and reports its source, path, archive hash, and build metadata
separately from the running owner. The desktop prefers its own bundled helper
after any explicit complete-bundle selection. Source builds remain available for
development and other platforms.

A daemon launched by an older client from a deleted build directory can still
serve existing masters, but cannot execute its askpass or isolated-agent helper.
New connections fail with an explicit helper availability error before credential
access. Prepare a valid replacement and use `ctl components restart ctld` when
ready to interrupt its connections and VPNs; updating files does not restart it.

Part of [ctl and ctmux](https://github.com/tokn-ai/ctl). See the
[repository documentation](https://github.com/tokn-ai/ctl#readme) for setup,
platform support, and usage.

Licensed under MIT.
