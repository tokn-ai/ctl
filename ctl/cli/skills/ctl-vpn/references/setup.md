# VPN setup

Read this for `ctl vpn create` settings or image errors. Runtime operations
are in the parent [SKILL.md](../SKILL.md), available with `ctl skill ctl-vpn`.

## Choose where the VPN runs

A first VPN step runs locally. A VPN after an SSH hop runs on that hop.
Use Docker or Podman with the same account and engine as ctld on that machine.
For a remote owner, check `ctl --host GATEWAY vpn list` and update ctl-agent and
ctld on the gateway if the provider is unsupported. Keep the saved profile on
your client. Use the same owner selector for start, list and stop.

Build the image for your provider from a matching ctl source checkout on the
VPN machine. The scripts prefer Docker and fall back to Podman.

| Provider | Setup |
| --- | --- |
| OpenConnect | `./docker/openconnect/run.sh build` builds `localhost/ctl-openconnect:local` |
| OpenVPN | `./docker/openvpn/run.sh build` builds `localhost/ctl-openvpn:local` |
| Tailscale | The engine pulls the pinned image on first use |

The installed ctl binary does not include the build scripts. ctld checks
image compatibility before sending credentials. If the image is missing or
outdated, rebuild it in the correct engine and retry. Keep certificate
verification enabled.

## Saved OpenConnect settings

Run `ctl vpn create` in an interactive terminal and choose OpenConnect. The
questionnaire asks for a display name, gateway address, username, masked password,
optional authentication method, and optional IPv4 connectivity-check target. Creation
saves the profile privately without starting ctld or a container. Use
`CTL_VPNS_PATH` to select a file other than `~/.tokn/ctl/vpns.json`. Cancel
with Ctrl-C or Esc to leave the file unchanged.

A gateway address uses HTTPS; an HTTPS URL may include its port and path. The
authentication method is the gateway's Array login `method` field. Server
certificate verification remains enabled. Enter passwords literally in the
masked prompt; never put a secret into command arguments or diagnostic output.

Start the saved profile with `ctl vpn start NAME_OR_ID`. The optional target
requests an SSH host-key handshake on port 22 after startup. Leaving it empty or
a failing probe does not prevent the VPN/proxy from running; it does not restrict
proxy traffic to that target. The proxy follows the container's routing table,
including a full-tunnel default route if supplied by the VPN.

ctld sends the saved configuration privately over attached stdin. The container
generates its environment file in tmpfs; that file disappears when the container
exits. Release all interested daemons before restarting with changed routing
settings.

## OpenVPN import

Choose OpenVPN in `ctl vpn create` and enter the path to a self-contained
TLS client `.ovpn` file up to 24 KiB. Use TUN with inline certificates and keys.
Re-export profiles that use TAP, external file references, executable hooks
or interactive authentication. An inline `<auth-user-pass>` block supplies both
credentials. A bare `auth-user-pass` requires the separate masked login flow.
Keep both the original file and saved profiles private.

The Linux engine needs `/dev/net/tun` and nftables. Check the engine VM on
Docker Desktop or Podman Machine. With split tunnels, check that VPN routes
cover the destination and DNS servers. Retry start after correcting the tunnel.

## Tailscale sign-in

Start the saved profile on the intended owner. Complete sign-in privately,
then list on the same owner to check for pending device approval or a usable
endpoint. Each machine keeps its own device login in a volume. Disconnecting
retains it. An installed Tailscale client used to discover SSH devices has a
separate login.
