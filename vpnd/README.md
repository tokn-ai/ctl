# vpnd

`vpnd` runs one VPN profile per process. Applications opt in by using its loopback SOCKS5 proxy. The daemon exchanges IP packets in userspace, requires no administrative privileges or system TUN adapter, and leaves host routes and DNS alone. It starts no Docker, Podman, or separate VPN clients.

The CLI and desktop use `vpnd` through `ctld` for [managed VPNs](../docs/vpn.md).
This page covers standalone use. The standalone JSON input and optional
Tailscale state file are separate from ctl's encrypted profiles and identities.

## Build

From the workspace root, build the default providers with Rust, Go 1.27.4 or newer, a C and C++17 toolchain, CMake and libclang for bindgen. Cargo compiles the pinned [tsnet module](tsnet/go.mod) into a static archive with cgo. Running the binary requires neither Go nor an installed Tailscale service. On Debian or Ubuntu the native packages include `build-essential cmake libclang-dev pkg-config libssl-dev libxml2-dev zlib1g-dev`.

```sh
cargo build --locked -p vpnd
cargo test --locked -p vpnd
target/debug/vpnd --help
```

On Windows with MSVC, put MinGW-w64 GCC and GNU objcopy on PATH for the Go archive. For example, use the MSYS2 UCRT64 toolchain. On Windows 11 Arm, install the x64 Rust target with `rustup target add x86_64-pc-windows-msvc` and use the x64 C/C++ build tools. The desktop scripts build the VPN worker for x64 under emulation and keep the app and broker native. Then add the bundled [TAP header](windows/tap-windows.h) to the compiler include path. OpenVPN Core includes these declarations even with an external packet interface. No TAP driver is installed or required.

```powershell
$env:CL = "$env:CL /I`"$PWD\vpnd\windows`""
cargo build --locked -p vpnd
cargo test --locked -p vpnd
```

MinGW builds use `-I<absolute path to vpnd/windows> -Wa,-mbig-obj` in the target's C++ flags. The header comes from [OpenVPN tap-windows6](https://github.com/OpenVPN/tap-windows6/blob/0cad8664c2a51832df61f2e1853b6da317d1c129/src/tap-windows.h) under its [MIT license](windows/COPYRIGHT.MIT).

| Provider | Engine | Availability |
| --- | --- | --- |
| `wireguard` | [BoringTun](https://docs.rs/boringtun/0.7.1/) | Always included, one peer |
| `openvpn` | [OpenVPN 3 Core](https://docs.rs/openvpn-connect/0.1.2/) with external TUN callbacks | Default feature |
| `openconnect` | [OpenConnect](https://docs.rs/anyconnect/0.1.2/) with a private datagram socket pair | Default on Unix. On a Windows host, run the Linux build inside WSL for this provider |
| `tailscale` | [Tailscale tsnet](https://pkg.go.dev/tailscale.com/tsnet) | Default feature, embedded in the Rust process |

Use `--no-default-features` for WireGuard alone. Add individual providers with Cargo's `--features` option. For example, `cargo build --locked -p vpnd --no-default-features --features tailscale` builds WireGuard and Tailscale. Builds with the `tailscale` feature disabled can omit Go. `vpnd --help` lists the providers in that binary.

## Run

Keep credentials in a private file or pipe a single JSON object to standard input and close the pipe. The input limit is 256 KiB. The examples use placeholders.

```sh
target/debug/vpnd --check --config profile.json
target/debug/vpnd --config profile.json --listen 127.0.0.1:1080
```

Without `--config`, the daemon reads stdin. `--check` performs local validation and exits without connecting. It cannot verify server compatibility or credentials. By default, `vpnd` binds `127.0.0.1:0` and selects a free port. After the provider is ready, stdout emits one line such as `socks5h://127.0.0.1:1080`. Send diagnostics to a private destination. Ctrl+C or SIGTERM on Unix stops the session. If the provider exits, the listener closes. Restart with the same profile to reconnect.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://service.internal/
```

The proxy accepts SOCKS5 CONNECT and UDP ASSOCIATE on numeric IPv4 or IPv6 loopback. It has **no client authentication**. Any local process that can reach the listening port can use the VPN. Use it only on a trusted host. Each UDP association follows its TCP control connection, pins one client endpoint, drops fragments, and accepts responses only from destinations that client contacted.

Use `socks5h` for proxy-side DNS. VPN gateway and control-plane bootstrap can use host DNS. SOCKS destination names use tunnel DNS or Tailscale’s live MagicDNS index. Missing resolvers and excluded routes fail closed. No destination connection falls back to the host network.

## Profiles

### WireGuard

Supply a single-peer wg-quick configuration as `config`. `Address` accepts one IPv4 and one IPv6 address. `AllowedIPs` restricts outgoing destinations and authenticated incoming source addresses. DNS entries must be IP addresses. `ListenPort`, `MTU`, `PresharedKey`, and `PersistentKeepalive` are optional. Scripts, file references, and extra peers are rejected. Readiness requires a successful handshake.

```json
{
  "provider": "wireguard",
  "config": "[Interface]\nPrivateKey = <base64-private-key>\nAddress = 10.40.0.2/32\nDNS = 10.40.0.1\n[Peer]\nPublicKey = <base64-public-key>\nEndpoint = vpn.example.net:51820\nAllowedIPs = 10.40.0.0/16\nPersistentKeepalive = 25\n"
}
```

### OpenVPN

Supply the full text of a self-contained client `.ovpn` file. The daemon uses [ctl's profile validator](../ctl/ipc/src/openvpn_profile.rs) and OpenVPN Core. Include CA and client material inline. Only layer 3, non-interactive profiles are supported. Omit both credential fields for certificate-only or inline logins.

```json
{
  "provider": "openvpn",
  "config": "client\ndev tun\nremote vpn.example.net 1194 udp\nauth-user-pass\n<ca>\n-----BEGIN CERTIFICATE-----\n...\n-----END CERTIFICATE-----\n</ca>\n",
  "username": "alice",
  "password": "<password>"
}
```

### OpenConnect

The default protocol is `array`, matching ctl's Array Networks profiles. Set `protocol` to `anyconnect` for Cisco AnyConnect or ocserv. `auth_method` selects the Array method or the AnyConnect group when supplied. The gateway must have a trusted TLS certificate. Interactive MFA, SSO, and browser-based logins are unsupported.

```json
{
  "provider": "openconnect",
  "protocol": "anyconnect",
  "url": "https://vpn.example.net/group",
  "username": "alice",
  "password": "<password>"
}
```

### Tailscale

The [official tsnet library](https://tailscale.com/docs/features/tsnet) runs a separate userspace node for this profile. It can connect directly to peers and fall back to DERP relays. It neither needs a host `tailscaled` nor reuses its login. The build disables Tailscale log uploads.

```json
{
  "provider": "tailscale",
  "hostname": "vpnd",
  "accept_routes": false
}
```

Run interactively to receive a sign-in URL on stderr. For unattended login, supply an `auth_key` in the private JSON input or use an authorized `state_file`. Keep Tailscale environment credentials out of the daemon’s environment. To use a different coordination server, set `control_url` to its HTTPS URL. Plain HTTP is accepted only for numeric loopback addresses.

Without a state file the node is ephemeral. Set `state_file` to an absolute path in a private, dedicated directory to reuse the identity. On Unix the file must have permissions `0600` and a single hard link. On Windows, state updates on `\\wsl.localhost` and `\\wsl$` use a same-directory rename because those shares lack Windows file replacement support. Only one process should use each file. Keep it separate from other Tailscale installations.

By default the proxy can reach peers by Tailscale IP, short MagicDNS name or full DNS name. Set `accept_routes` to `true` to also use approved subnet routes. This setting is independent of exit node selection. The daemon keeps the Tailscale LocalAPI private.

To send internet traffic from SOCKS clients through an [approved exit node](https://tailscale.com/docs/features/exit-nodes/use), add `"exit_node": "office-gateway"` to the profile.

| `exit_node` value | Behavior |
| --- | --- |
| Omitted or `""` | Disable exit routing, including when restarting with a saved identity. |
| `"office-gateway"`, `"office-gateway.example.ts.net"` or a Tailscale IPv4 or IPv6 address | Select that peer by name or IP. The peer must offer exit routes. |
| `"auto:any"` | Follow [Tailscale’s recommended exit node](https://tailscale.com/docs/features/exit-nodes/auto-exit-nodes) as it changes. Requires a tailnet with recommendations and an eligible gateway. |

`--check` validates the selector syntax offline. After the node joins the tailnet, `vpnd` waits up to 15 seconds for Tailscale to select a gateway and install its routes. If either is missing, startup fails without announcing a SOCKS endpoint. MagicDNS peer names still resolve directly. Other names use the exit node’s DNS proxy or the [resolvers configured for use with exit nodes](https://tailscale.com/docs/reference/dns-in-tailscale). Missing routes or DNS answers fail closed. SOCKS traffic never bypasses the tunnel to use the host’s LAN or DNS resolver.

Profiles from the earlier Rust client may keep the `experimental` field. It is ignored. The old identity format is incompatible with tsnet. Choose a new `state_file` and sign in once to create a new identity. The old file is left untouched.

## Test scope

The tests use generated keys, loopback sockets and isolated userspace stacks. They cover a second WireGuard peer with in-tunnel DNS including TCP retry, TCP half-close and IPv6 UDP, a local TLS AnyConnect gateway, OpenVPN option parsing, route exclusions and offline profile validation. `cargo test --locked -p vpnd --test tailscale` runs the compiled daemon against a local Tailscale control server, DERP and STUN fixtures and a second tsnet node. It checks MagicDNS, TCP, UDP, identity reuse, subnet routing, manual and automatic exit selection, split DNS and route withdrawal. The tests require no external VPN account.
