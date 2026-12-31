# VPN setup

Read this for `ctl vpn create` settings or worker errors. Runtime operations
are in the parent [SKILL.md](../SKILL.md), available with `ctl skill ctl-vpn`.

## Choose where the VPN runs

A first VPN step runs locally. A VPN after an SSH hop runs on that hop.
Select that owner for start, list and stop. Use `ctl --host GATEWAY vpn list`
to inspect a gateway. Update ctl-agent and ctld on the gateway if a required
provider is missing. Keep the saved profile on the client.

Release bundles include `vpnd`. A source build needs a matching worker beside
ctld or a trusted absolute `CTL_VPND_BIN` on the VPN host. On Windows,
OpenConnect requires the default WSL distribution and the Linux worker.
OpenVPN and Tailscale run natively on Windows, macOS and Linux.

The first successful load or save migrates older profiles to encrypted
storage. Retain the adjacent `.key` file and the original OS credential store.
Headless Linux uses a private key file. Unlock the original vault if access
fails. Older clients cannot read the encrypted catalog.

## Saved OpenConnect settings

Run `ctl vpn create` in an interactive terminal and choose OpenConnect. The
questionnaire asks for a display name, gateway address, username, masked password,
optional authentication method, and optional IPv4 connectivity-check target. Creation
saves the profile privately without starting ctld or vpnd. Use
`CTL_VPNS_PATH` to select a file other than `~/.tokn/ctl/vpns.json`. Cancel
with Ctrl-C or Esc to leave the file unchanged.

A gateway address uses HTTPS; an HTTPS URL may include its port and path. The
authentication method is the gateway's Array login `method` field. Server
certificate verification remains enabled. Enter passwords literally in the
masked prompt; never put a secret into command arguments or diagnostic output.

Start the saved profile with `ctl vpn start NAME_OR_ID`. The optional target
requests an SSH banner check on port 22 through the tunnel. A failed check
leaves the VPN connected. It does not restrict traffic to that target.
Stop the worker before restarting with changed settings.

## OpenVPN import

Choose OpenVPN in `ctl vpn create` and enter the path to a self-contained
TLS client `.ovpn` file up to 24 KiB. Use TUN with inline certificates and keys.
Re-export profiles that use TAP, external file references, executable hooks
or interactive authentication. An inline `<auth-user-pass>` block supplies both
credentials. A bare `auth-user-pass` requires the separate masked login flow.
Keep both the original file and saved profiles private.

With split tunnels, check that VPN routes cover the destination and DNS
servers. Retry start after correcting the tunnel.

## Tailscale sign-in

Start the saved profile on the intended owner. Complete sign-in privately,
then list on the same owner to check for pending device approval or a usable
endpoint. Each machine keeps an encrypted identity per profile across
disconnects. Sign in once when moving from a container-based VPN. Any old
volume and the system Tailscale client's login remain separate.
