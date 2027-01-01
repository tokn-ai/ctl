# Signed mesh groups

Use signed groups when some machines should accept connections while others
initiate them. An owner signs changes to each group. Other devices can verify
and deliver those changes without the owner online. This CLI experiment
syncs on request. Only `ctl mesh invite` listens for an incoming connection,
while that command is running.

**Security boundary.** Group policy governs the signed `ctl mesh` commands.
OpenSSH still authenticates the account. Anyone with an unrestricted shell on
that account can typically edit its files, use its credentials or change
`authorized_keys`. Use separate accounts for different trust levels. Keep a
way to reach the target independently while testing. A router account with
administrative SSH credentials is privileged even if it only has the `route`
role in ctl.

## Start with saved SSH hosts

Use this path when you already have [verified, noninteractive SSH
access](mesh.md#pair-machines) to each account. Both ends need a `ctl`
that lists `ctl_mesh` 1.0.3 in `ctl --component-info`. On the owner,
start with a saved host named `prod`.

```sh
ctl mesh create home
ctl mesh add prod --role target --tag linux,vultr
ctl mesh status
ctl mesh ssh prod
```

1. **Create** prompts for a new recovery key file. Keep it private and offline.
   Anyone with it can replace the owner. A fresh profile uses the device
   name if it is a valid machine name, otherwise `owner`. It grants the
   owner `control,approve` in the first group. Override these defaults with
   `--name` and `--role`. An initialized profile keeps its machine ID and name.
2. **Add** asks for confirmation and uses the selected saved host's SSH
   account as the trust anchor. It checks the signed device identity, signs
   membership, pairs the local route and delivers the view over one SSH login.
   It leaves SSH login keys alone. A new target takes the saved host's name
   unless you specify `--name`. An existing name is preserved. The default
   role is `target`. Use `--fingerprint SHA256:...` to require a separately
   verified device card as well.
3. **Status** shows the members visible here, their roles and tags, and the
   selected route. An SSH greeting counts as `online`. A route that requires
   authentication to check can show `unknown`, as can static SSH settings on
   Windows. A missing binding is `unbound`, a broken binding is `stale` and
   a forbidden gateway is `blocked`. A local machine that received its
   removal is `removed`. Use `--no-probe` for a local-only report and
   `--json` for scripts. Delivery tracks signed acknowledgements separately.

For a script on a fresh profile, supply a new recovery file and confirm each
intended SSH account explicitly. This example uses three saved hosts.

```sh
ctl mesh create home --name desktop --recovery-key /private/offline/home.key
ctl mesh add prod --role target --tag linux,vultr --yes
ctl mesh add gateway --role route,approve --yes
ctl mesh add nas --route LAN --route Tailnet --route Gateway --yes
ctl mesh sync --push
ctl mesh status --no-probe
```

Here `gateway` and `nas` are additional saved hosts. Configure the three
methods on `nas` locally before adding it. The last one can use the paired
`gateway` as a hop. Address choices, Tailscale bindings and SSH credentials
stay local. Other controllers need their own saved routes and SSH access.

**After adding more machines**, run `ctl mesh sync --push` to update earlier
paired group members before using them. Each membership change signs a new
revision. The owner or a replica can send that revision to all paired
members whose receipt is missing. For unpaired members use a
[fresh invitation](#invite-a-machine-without-ssh) or a signed export.
Failed deliveries stay unconfirmed. Repeat the push to retry them. If a
first enrollment was interrupted, repeat the same `mesh add` command to
finish it. An identical add keeps the original membership revision.

**Existing accounts.** A named create requires `--replace-unsigned` to
discard an unsigned directory with peers. Remote enrollment refuses disabled
profiles, unsigned directories with peers or pending requests, and accounts
owned by a different mesh authority. For those unsigned directories, review
existing grants before using [manual enrollment](#manual-enrollment).

## Invite a machine without SSH

Use this path to enroll a laptop that cannot log in to any targets yet.
Both machines need `ctl_mesh` 1.0.4 in `ctl --component-info` and a direct
TCP path from the laptop to the owner. Only the two `ctl` processes take
part. There is no discovery service, relay or background listener.

On the owner, create a group first with `ctl mesh create home` if needed.
Then run the following and choose a local IP the laptop can reach.

```sh
ctl mesh invite --role control
```

On the laptop, run the next command. Paste the **private invitation line**
at the hidden prompt. Keep it out of shell history, logs and screenshots.

```sh
ctl mesh join --name laptop
```

1. On the laptop, check the owner, group, roles and tags. Compare the mesh
   fingerprint with the one on the owner's terminal before accepting.
2. On the owner, compare the device fingerprint with the one on the laptop
   and confirm the new membership. Pressing Enter alone declines either prompt.
3. Run `ctl mesh status` on both machines. The owner records delivery as
   `confirmed` once the laptop signs a receipt. An `unbound` device has no
   local SSH route. Joining shares the signed group view and leaves SSH login
   keys, saved routes and VPN identities on their original machines.

Run `ctl mesh sync --push` on the owner to update previously paired targets.
For SSH access, [pair a saved host or request a public key grant](#pair-and-connect).
To refresh an unpaired laptop, invite it again with the same roles, tags
and machine name, or deliver a [signed export](#manual-enrollment).

**Other ways to enter the invitation.** Add `--qr` to display the same
line as a QR code. Use a trusted local reader to scan it as text. To type
only the 12 digits, run the displayed `ctl mesh join --at IP:PORT` command
on the laptop. Hyphens in the code are optional. A fresh profile defaults
to its device name or `device`. An initialized profile keeps its ID and name.

**Limits and retries.** The default role is `target`. Use `--group NAME`
to choose among several groups. The owner can set `--bind IP` and `--port PORT`
to select a reachable address and port. The default port is chosen by the OS.
Loopback works only on the same computer or through a tunnel. The default
lifetime is five minutes including both approvals. Set `--ttl` to 1–600 seconds.
The listener closes after the first authenticated connection or three failed
attempts. A decline or timeout needs a fresh code. If the owner already saved
membership, repeat with the same device, name, roles and tags to finish
delivery without signing another revision.

**Automation.** Without a terminal use `invite --bind IP --yes` and
`join --code-stdin --yes`. Transfer the invitation line from standard output
through a private channel. Avoid `--qr` when standard error is logged.
On the owner, `--yes` admits the first authenticated code holder. On the
laptop, it accepts the inviting owner and the proposed roles. To pin the
identities independently, use `invite --fingerprint SHA256:...` for a known
device card and `join --trust SHA256:...` for the verified mesh fingerprint.

## Choose roles

A machine can belong to multiple groups. Select all needed roles in one
`--role` list. A group owner can change membership and export the directory
without having login or SSH approval rights.

| Role | Allowed actions and visible records |
| --- | --- |
| `control` | Initiate shells and request access to targets. See targets, gateways, approvers and replicas. |
| `target` | Accept authorized mesh shells. See approvers and verify a connecting controller when it presents its membership. |
| `replicate` | Hold the full group directory and deliver signed views to other members. |
| `route` | Serve as a paired SSH gateway for saved host routes. This role grants no shell, signing or approval rights on its own. |
| `approve` | Review controller requests, install or revoke public keys on paired targets, and issue SSH certificates. See controllers and targets. |

Each device also sees itself and the owner. A controller can also be a
target with `--role control,target`. Roles combine within one group only.
Use `--group NAME` on add, invite, pair, sync, ssh, route, request and revoke when
multiple groups exist. A unique signed name can stand in for a machine ID.
Use the ID to disambiguate duplicates. Tags such as `--tag linux,vultr`
describe machines and confer no permissions. A group name or tag starts with
an ASCII letter or digit and can include dots, hyphens and underscores, up to
32 characters.

## Manual enrollment

Use one ctl profile per account on each machine. The examples assume a
MacBook owning a group, a laptop controlling it and a Unix server accepting
connections. Use this workflow when a direct invitation is impractical or
a device supports only the original signed exchange. All participants need support for
`ctl_mesh` 1.0.2. Confirm with `ctl --component-info`. When running a CLI that
supports only 1.0.2, use machine IDs for `--expect` and `--from`, and push to
one named machine at a time.

**Existing profiles.** `mesh init` by itself keeps the original
[unsigned mode](mesh.md). Creating or joining replaces its peer directory,
local pairings and pending requests. Saved hosts, SSH config and existing
authorized keys remain. Revoke any old permanent grants before switching.
A signed profile refuses unsigned operations, including older clients. Use a
fresh profile for an independent trial.

On the owner, choose a new file on private storage for the recovery key.

```sh
ctl mesh init macbook
ctl mesh create --recovery-key /private/offline/mesh-recovery.key
ctl mesh grant work self --role control,approve
ctl mesh groups
```

Record the mesh fingerprint as `MESH_PIN`. Move the **private recovery key**
offline and keep it separate from the owner. Anyone holding it can replace
the owner. ctl never includes it in an invitation or sync.

On the laptop, save the printed machine ID as `LAPTOP_ID` and note the
fingerprint written to the terminal as `LAPTOP_PIN`.

```sh
ctl mesh init laptop
ctl mesh identity > laptop.json
```

On the server, repeat with `ctl mesh init prod` and
`ctl mesh identity > prod.json`. Record `PROD_ID` and `PROD_PIN`. Send both
public cards to the owner. Compare the fingerprints directly on the devices
or over an independently trusted channel.

On the owner, sign the memberships and export separate invitations.

```sh
ctl mesh grant work laptop.json --fingerprint "$LAPTOP_PIN" --role control
ctl mesh grant work prod.json --fingerprint "$PROD_PIN" --role target --tag linux,vultr
ctl mesh export --group work --for "$LAPTOP_ID" > laptop-view.json
ctl mesh export --group work --for "$PROD_ID" > prod-view.json
```

Deliver each file to its intended recipient. On the laptop run the following,
using the mesh fingerprint verified directly with the owner.

```sh
ctl mesh import laptop-view.json --trust "$MESH_PIN"
ctl mesh groups --json
ctl mesh list
```

On the server import `prod-view.json` with the same `--trust` pin. Each
profile pins one mesh. To add a second group, grant the existing device card
roles there and import that group's view. Subsequent imports check the saved
root automatically. The owner can replace roles and tags by repeating `grant`
with the full desired set. After a rename, send a new card and verify the new
fingerprint to update the device name in the group. A change to a member's
name, tags or roles invalidates existing key grants involving that member
when targets receive the update. An identical grant leaves the revision intact.

## Pair and connect

The [SSH prerequisites and route setup](mesh.md#pair-machines) still apply.
Use verified OpenSSH host keys and a noninteractive login for the initial
exchange. After creating a local saved host named `prod-access`, a controller
with existing SSH access can run the following.

```sh
ctl mesh pair prod-access --expect prod --group work
ctl mesh route prod --group work
ctl mesh ssh prod --group work
```

Pairing verifies a device and stores the selected local methods. It does not
fetch a directory. For a saved host hop, first pair the gateway with its
chosen method. Each SSH hop in a ctl-managed route must be a paired host
with the `route` role in the selected group. Local VPN steps stay independent.
OpenSSH configuration outside the saved route, including its own proxy
commands, remains under local control. Hostnames, IPs, VPN credentials,
Tailscale identities, SSH login keys and account bindings stay local.

If the laptop cannot log in yet, choose one enrollment method below.

### Expiring public key

On the laptop use a dedicated local Ed25519 SSH key and transfer the request
file to the approver. The private login key stays on the laptop.

```sh
ctl mesh request prod --group work --public-key ~/.ssh/id_ed25519.pub > request.json
```

The approver pairs its own saved host for `prod` using its existing SSH
access. Review the request and verify `KEY_PIN` directly with the laptop.

```sh
ctl mesh approve prod request.json
ctl mesh approve prod request.json --fingerprint "$KEY_PIN" --hours 8
```

Alternatively send the request directly with `--via APPROVER` instead of
redirecting it. The approver must be paired and have the `approve` role.
Review with `ctl mesh requests` and use `--from laptop` in place of
`request.json`. A pending request is valid only for its signed group revision.

The Unix target must use `~/.ssh/authorized_keys` and support the OpenSSH
[UTC expiry option](https://man.openbsd.org/sshd.8#expiry-time).
The default lifetime is 24 hours, with a range of 1 to 168 hours. Repeating
approval renews the same key. A different or independently restricted entry
requires manual review. Windows devices can control, replicate, approve and
issue certificates. Automatic edits of Windows SSH authorization files are
unsupported.

### Short-lived OpenSSH certificate

The target explicitly delegates certificate issuance for its account to a
group approver. On the Unix target use the approver's machine ID.

```sh
ctl mesh trust-issuer work "$APPROVER_ID" --hours 24
```

On the approver, verify the same signed request and issue a certificate.

```sh
ctl mesh approve prod request.json --fingerprint "$KEY_PIN" --certificate --hours 4 > id_ed25519-cert.pub
```

Return only the certificate to the laptop and place it beside the matching
`id_ed25519` private key, or select it in OpenSSH config. The certificate
permits a terminal and has one principal scoped to the target profile and
signed group revision. Issuer trust expires independently. **Every group
revision invalidates that group's issuer entry on receipt.** Review and
trust the issuer again if appropriate, then use a fresh request and certificate.
To withdraw trust early, run `ctl mesh untrust-issuer work "$APPROVER_ID"` on
the target. A separate permanent key can still authenticate independently.

## Distribute changes and revoke access

The owner or a replica can export a new view for each affected device.
Use `ctl mesh import FILE` on the receiving profile. A paired member can also
pull from the owner or a replica with `ctl mesh sync macbook --group work`.
To push directly to a paired target from the owner or a replica, run
`ctl mesh sync prod --group work --push`.

For example, on the owner, remove a lost laptop and update paired members.

```sh
ctl mesh remove laptop --group work
ctl mesh sync --group work --push
ctl mesh status --group work
```

You can omit `--group work` for a single group. The original
`ctl mesh remove work "$LAPTOP_ID"` form still works.
Send the revision to **every** target, approver and replica. For a removed
member, export by ID to deliver its empty view if reachable. Removal applies
to one group. Check other groups separately. A target that skips the removal
and later receives a re-admission still withdraws the previous grants.

`confirmed` means this profile received a signed acknowledgement during
enrollment or a push for that revision. `unconfirmed` includes offline imports
and updates sent by another replica. Existing SSH sessions are independent
of delivery. Receiving a revision removes matching managed keys whose
controller, target or approver membership changed. If a tagged entry was
edited, inspect it locally and
retry the update. Removing the mesh marker makes a key unmanaged. Check
such entries manually. To withdraw one key without removing a member, an approver
can run `ctl mesh revoke prod "$LAPTOP_ID" --group work --fingerprint "$KEY_PIN"`.

**Offline limits.** A disconnected machine uses its last accepted policy.
A target can continue accepting issued credentials until it processes an
update or their local expiry passes. An out-of-date approver and target can
still renew access under their old policy. Keep clocks accurate. Neither
revocation nor expiry closes an existing SSH connection or its multiplexed
channels. Terminate those separately if necessary. `forget` drops the local
route and related pending requests. `disable` stops mesh commands and clears
pending requests and shell tickets. Neither removes installed keys.

## Recover ownership

Keep a record of the highest owner generation. On the replacement profile,
use the private recovery key to choose a strictly higher generation.

```sh
ctl mesh recover --recovery-key /private/offline/mesh-recovery.key --epoch 2
```

Recovery starts with empty memberships. A newly initialized profile can also
recover. Re-enroll trusted devices and distribute the new signed views.
The first accepted update at the higher generation clears all older groups
on that recipient. Old owner signatures then stop working there. A device
that has not received the update still trusts the previous owner. Without
the recovery key, a lost owner requires starting a new mesh and re-establishing
trust on each machine.

## Storage and limits

Device and issuer signing seeds use the OS credential store, with private
files on headless Linux. Keep the local mesh data directory private and
never clone it between devices. Local rollback of the entire profile also
rolls back its saved revision checks.

Signed updates carry the public authority, group name and revision, an index
of hashed membership records and the permitted public records. The index
reveals group size and changes even to target-only members. Use a trusted
channel for confidential directory contents. The experiment allows 32 groups,
64 members per group, eight tags per member and 256 visible peers per profile,
subject to the 64 KiB exchange and 1 MiB local state limits. There is no
background sync, automatic credential renewal or shared policy editor.
