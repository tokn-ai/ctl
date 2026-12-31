# Managed VPNs

The desktop and `ctl vpn` share saved profiles. The selected `ctld` runs one
[vpnd](../vpnd/README.md) process for each active profile. Each worker has
a private userspace network stack and publishes a SOCKS5 listener on a random
loopback port. No system TUN device, route changes, container engine or
separate Tailscale installation is required.

## Get connected

1. In **VPN → Add connection**, choose a provider. The CLI equivalent is
   `ctl vpn create`. Saving OpenConnect and OpenVPN profiles works offline.
2. Connect from the desktop or run `ctl vpn start NAME_OR_ID`. For Tailscale,
   finish the browser sign-in on the indicated tailnet and obtain device
   approval if requested. The desktop checks the signed-in device before saving.
   A CLI profile signs in on its first start.
3. Check `ctl vpn list` for the current state and endpoint. Select the profile
   in a saved host route or configure an application with the displayed
   `socks5h://127.0.0.1:PORT` address. Keep the `h` so the proxy resolves names.
   Only traffic sent through this endpoint uses the VPN. Other local processes
   that can reach the loopback listener can also use it.
4. Use `ctl vpn stop NAME_OR_ID` or turn the switch off to disconnect. Closing
   the app, an SSH session or the start command leaves the broker running.
   Stopping or restarting the broker ends its tunnels. Reconnect and check
   the new port before reusing a proxy.

| Provider | What to supply | Runtime |
| --- | --- | --- |
| OpenConnect | Array Networks HTTPS gateway, username, password and optional authentication method. The optional IPv4 check reads an SSH banner on port 22 through the VPN. | OpenConnect on Linux and macOS. Windows launches the Linux worker through the default WSL distribution and needs loopback forwarding. |
| OpenVPN | A self-contained TLS client `.ovpn` file up to 24 KiB. Include certificates and private keys inline. Complete the login prompt if required. External hooks, TAP and interactive challenges are unsupported. | OpenVPN 3 Core with a userspace packet interface on Windows, Linux and macOS. |
| Tailscale | Optional device hostname and whether to accept advertised subnet routes. Keep login links private. | Embedded tsnet on Windows, Linux and macOS. Each profile has its own device on each VPN host. |

Use `ctl --host GATEWAY vpn list`, `start` and `stop` to manage a connection
on an SSH gateway. A VPN immediately following an SSH hop runs under that
account. Start sends that profile over the authenticated channel, so use only
trusted gateways. The loopback address is local to the gateway. Use a ctl route
to reach it over SSH. Remote list and stop use existing routes.

## Upgrading from container-based VPNs

- Stop connections with the old owner before updating. Update the client and
  the broker on each VPN host, including any remote components. Restart the
  updated owner when ready to interrupt its other connections.
- On the first successful load or save, ctl validates the private legacy
  profile file (schema 1 or 2) and atomically replaces it with encrypted
  schema 3. IDs, names, settings and host references stay the same. Older
  clients cannot read schema 3. Protect any backup as a secret.
- Sign in once for each Tailscale profile on each host. The new worker does
  not import or delete old container volumes. The old device registration
  can still exist. Verify the replacement device, permissions and routes
  before retiring the old device or its data.
- A passive status query only checks the selected owner. It never searches for
  containers or wakes WSL. Separate brokers no longer share running VPNs.
  Only one worker may use the same Tailscale state at a time.

## Credential storage

`~/.tokn/ctl/vpns.json` (overridable with `CTL_VPNS_PATH`) holds an
authenticated, encrypted catalog, including passwords, complete OpenVPN profiles
and sensitive URL fields. The host running Tailscale stores each reusable
identity separately in `tailscale/<digest>.state` under its ctl data directory.
Each file has an independent random 256-bit key. The catalog and managed tsnet
state use XChaCha20-Poly1305 with a fresh nonce for each write. The JSON
envelope uses Base64 for transport.

- On macOS, Windows and desktop Linux, the OS store holds the file key in
  Keychain, Credential Manager or Secret Service. The neighboring `.key` file
  identifies the entry. This also accommodates profiles and identities larger
  than a native password entry.
- On headless Linux, including a command-line WSL environment, a new key can
  instead live in the private `.key` file. Keep the directory private. Anyone
  who can read both files in this mode can decrypt them.
- Preserve the encrypted data, the corresponding `.key` file and access to
  the original vault. A missing key, a locked vault or failed authentication
  stops the read. ctl never creates a replacement key for an encrypted file.
  Check the login session and original references before retrying.
- When running Windows ctl, keep the catalog and Tailscale state in your
  Windows user profile. Paths on a `\\wsl.localhost` share can reject the file
  locks needed for profile updates and exclusive access to a Tailscale identity.
  This also applies when OpenConnect runs in WSL.
- Keep the original `.ovpn` and any legacy environment file private. Importing
  a profile leaves the source untouched. Deleting a saved profile does not
  revoke a Tailscale device or erase the host's reusable identity. Cancelling
  an unsaved enrollment requests cleanup of that draft identity.

## Worker deployment

Release bundles embed matched workers in `ctld`. Before launching a worker,
the daemon materializes and verifies it under `vpnd/<digest>` in its private
data directory. The profile and any identity key travel through a private
stdin pipe. Only bounded status events go back to the broker. Closing the
parent pipe stops the worker, including during sign-in. A Tailscale peer
snapshot is requested only on demand.

Linux release workers require glibc, even when paired with a static musl
broker. The full Linux worker also uses the system C++ runtime. Windows on
Arm uses the x64 worker under emulation and a native Arm worker in WSL.

For source builds, see [vpnd build requirements](../vpnd/README.md#build).
Build both binaries with `cargo build --locked -p ctld -p vpnd`. A development
broker can use a sibling `vpnd` or an absolute executable path in `CTL_VPND_BIN`.
On Windows, put the Linux binary named `vpnd-wsl` beside `ctld.exe` or set
`CTL_VPND_WSL_BIN` to its absolute Linux path in the default distribution.
Only point these variables at trusted, matching builds. Packaging builds can
set `CTL_BUNDLE_VPND` and, for Windows, `CTL_BUNDLE_VPND_WSL` to absolute
paths before compiling `ctld`.

The standalone `vpnd` JSON format is separate. Its WireGuard and Tailscale
exit-node options remain available through that standalone interface.
