# Experimental SSH mesh

`ctl mesh` lets each machine keep a copy of a small directory of machine
IDs and names. Each machine decides how to reach a destination. A laptop
can try a LAN address, a Tailscale device, then an SSH gateway. A router
that already has access can also install the laptop's **public** key after
you review and approve it.

This CLI experiment is opt-in. Use `ctl mesh init` to start an unsigned directory.
It opens no listener and runs no background sync. Ordinary `ctl -H`,
`ctl ssh`, the desktop, the keychain and VPN profiles keep their existing
behavior.

For controller-only and target-only devices, see [signed mesh groups](mesh-groups.md).
With existing SSH access, `ctl mesh create home` and `ctl mesh add HOST`
can set up both ends without an intermediate unsigned directory.
The owner can also [invite a machine without SSH](mesh-groups.md#invite-a-machine-without-ssh).
Only `ctl mesh invite` starts a temporary TCP listener for a single enrollment.
Signed groups add verified device identities, scoped sync, recovery and expiring
SSH authorization. The rest of this page describes the original unsigned
directory mode, which remains available until you create or join a signed mesh.

## Pair machines

Suppose a laptop can log into a home server called `router`. The router
can already log into `prod`. Install a mesh-capable `ctl` on each account.
For remote commands the Unix SSH shell must find `ctl` on PATH, in
`~/.tokn/ctl/bin` or in `~/.tokn/ctl/current`. Windows SSH accounts need
`ctl.exe` on PATH and a cmd.exe SSH shell.

1. On the production account, run `ctl mesh init prod`. Save the printed
   machine ID as `PROD_ID` for the commands below.
2. On the router, run `ctl mesh init router` and save its ID as `ROUTER_ID`.
3. On the laptop, run `ctl mesh init laptop` and save its ID as `LAPTOP_ID`.

Compare IDs on the machines themselves. Each ID belongs to one local
ctl data profile. It remains stable across renames and address changes.
A saved host ID selects a record in a local catalog. A saved `remote_id`
pins the destination's ctl account. Mesh checks that pin when present and
checks the mesh machine ID on the destination before opening a shell or
performing an exchange. OpenSSH authenticates the server and account.

Use existing saved hosts where possible. The examples below create them
for new profiles. Verify each SSH host key in advance. Pairing, sync and key
operations use fresh, noninteractive SSH connections with strict host-key
checking. Configure a local SSH key or agent that can authenticate without
a prompt. Mesh keeps agent forwarding off.

On the router, bind the production machine to the router's own SSH address.

```sh
ctl host create prod-lan 10.20.0.8 --user deploy
ctl mesh pair prod-lan --expect "$PROD_ID"
```

On the laptop, pair the router using a local OpenSSH alias.

```sh
ctl host create home home-router --ssh-config
ctl mesh pair home --expect "$ROUTER_ID"
ctl mesh list
```

The laptop now has a **paired** router and an **unbound** production
machine. Learning a name or ID creates no route and grants no access.
Use the ID if names collide.

## Request a public key installation

Skip this step if the laptop can already authenticate to the destination.
The experiment accepts one plain OpenSSH Ed25519 public key. Keep its
private key on the laptop. Use a dedicated key if you want to revoke this
machine independently. On the laptop, send a request to the paired router.

```sh
ctl mesh request prod --public-key ~/.ssh/id_ed25519.pub --via router
```

On the router, inspect the pending request. Review the requesting machine
ID, destination ID and fingerprint directly with the laptop owner.
The requester name alone proves nothing.

```sh
ctl mesh requests
ctl mesh approve prod --from "$LAPTOP_ID"
```

The previous command is a preview. To grant SSH access to the router's
**saved destination account**, supply the independently verified fingerprint.
To discard the request instead, run `ctl mesh reject prod "$LAPTOP_ID"`.

```sh
ctl mesh approve prod --from "$LAPTOP_ID" --fingerprint "$FINGERPRINT"
```

The router uses its own SSH credentials for this operation. On a Unix
destination, ctl adds a tagged key to the account's `~/.ssh/authorized_keys`.
It preserves unrelated lines and refuses to duplicate an existing restricted
key. The SSH server must use that file for public-key access. Windows machines
can request and approve keys. Automatic edits of Windows SSH authorization
files are outside this experiment.

The router accepts at most 32 pending requests, one per requester and
destination. For an offline handoff, omit `--via` and redirect the request
JSON to a file. On the router, use `ctl mesh approve prod request.json`
to preview it, then add `--fingerprint "$FINGERPRINT"` to approve.
Treat access to the router's SSH account as privileged. The review flow
does not isolate users who already share control of that account.

## Choose routes locally

After approval, set up the laptop's connection methods. Here the laptop
can reach production directly at a different address, or use the router
to reach the router-side address. Read the two IDs of the saved `home`
host and its preferred method from `ctl host show home --json`. Use
`host_id` for `HOME_HOST_ID` and `preferred_method_id` for `HOME_METHOD_ID`.
Configure the hop's identity in OpenSSH, as for other saved host hops.

```sh
ctl host create prod-access 192.168.50.8 --user deploy --method-name LAN
ctl host method add prod-access Router 10.20.0.8 --user deploy \
  --gateway "host:$HOME_HOST_ID/$HOME_METHOD_ID"
ctl mesh pair prod-access --expect "$PROD_ID" --route LAN --route Router
ctl mesh route prod
ctl mesh ssh prod
```

If you also have a saved method named `Tailnet`, put it between the two
methods by pairing again with `--route LAN --route Tailnet --route Router`.
Each local Tailscale method uses its own node and VPN binding. Mesh looks
up current addresses for the target and its hops through local discovery.
It skips missing or explicitly offline devices. Connect the relevant VPN
first. No reusable Tailscale identity, tailnet inventory or IP is copied.

Only the ordered methods you specify are eligible, up to eight. Omitting
`--route` binds only the current preferred method. Reordering a host's
preferences leaves that choice intact. A missing saved host or method
requires re-pairing. Use `ctl mesh list --json` to inspect local bindings.

The route check can skip a failed SSH greeting, an unreachable socket or
a disconnected VPN before login. An inconclusive check keeps the selected
method, including when an SSH jump needs authentication. On Windows,
explicit mesh route selection uses `ssh -G` to read effective SSH settings,
which can evaluate local `Match exec` directives. Once login begins, mesh
never retries a different path on a host-key error, rejected credentials,
identity mismatch or interrupted operation. A router hop still requires
the laptop to authenticate to the final destination.

## Sync, revoke and disable

- `ctl mesh sync router` pulls the router's directory. Add `--push` to
  offer your directory to the router in the same exchange. A directly
  verified peer can update its own name. Third-party and offline records
  only introduce new, unbound machines.
- `ctl mesh export` and `ctl mesh import FILE` transfer a directory offline.
  Use `-` to read from stdin. The directory contains a protocol version,
  source ID and name, and peer IDs and names. Pending requests, credentials,
  public keys, accounts, addresses and routing settings stay out of it.
- `ctl mesh rename NAME` renames this profile. `ctl mesh forget MACHINE`
  removes a peer, its local binding and related pending requests. Sync
  may learn its name again. Neither command removes authorized keys.
- To withdraw the laptop's key, run the following on an authorized router
  before forgetting or disabling the destination.

```sh
ctl mesh revoke prod "$LAPTOP_ID" --fingerprint "$FINGERPRINT"
```

Revocation removes only an exact tagged entry with the matching fingerprint.
Existing sessions and any independently installed keys remain active.
After an interrupted approval or revocation, check the target before retrying.

`ctl mesh disable` stops new mesh operations on this profile and clears its
pending requests. It keeps installed keys, the local ID and route bindings.
Run `ctl mesh init NAME` to re-enable it. The local store is
`~/.tokn/ctl/mesh/state.json` under the selected `CTL_DATA_DIR` when set.
Keep that file private to one profile. Copying it would duplicate the ID
and local bindings.
