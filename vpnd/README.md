# vpnd

`vpnd` runs one VPN profile per process. Applications opt in by using its loopback SOCKS5 proxy. The daemon exchanges IP packets in userspace, requires no administrative privileges or system TUN adapter, and leaves host routes and DNS alone. It starts no Docker, Podman, or separate VPN clients.

This standalone preview has its own JSON input. Starting it does not change the desktop, `ctld`, existing VPN profiles or running connections.

## Build

From the workspace root, build the default providers with Rust, a C and C++17 toolchain, CMake and libclang for bindgen. On Debian or Ubuntu the native packages include `build-essential cmake libclang-dev pkg-config libssl-dev libxml2-dev zlib1g-dev`.

```sh
cargo build --locked -p vpnd
cargo test --locked -p vpnd
target/debug/vpnd --help
```

On Windows with MSVC, add the bundled [TAP header](windows/tap-windows.h) to the compiler include path. OpenVPN Core includes these declarations even with an external packet interface. No TAP driver is installed or required.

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
| `tailscale` | [Tailscale Rust client](https://docs.rs/tailscale/0.8.1/tailscale/#caveats) | Default feature, experimental opt-in required |

Use `--no-default-features` for WireGuard alone. Add individual providers with Cargo's `--features` option. For example, `cargo build --locked -p vpnd --no-default-features --features tailscale` builds both Rust engines. `vpnd --help` lists the providers in that binary.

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

Use `socks5h` for proxy-side DNS. VPN gateway and control-plane bootstrap can use host DNS. SOCKS destination names use tunnel DNS or the Tailscale peer map. Missing resolvers and excluded routes fail closed. No destination connection falls back to the host network.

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

**For testing only.** The [upstream client warns against relying on this release for privacy](https://docs.rs/tailscale/0.8.1/tailscale/#caveats). This version uses DERP relays. Use a test tailnet and set `experimental` to `true` explicitly.

```json
{
  "provider": "tailscale",
  "experimental": true,
  "hostname": "vpnd-test",
  "accept_routes": false
}
```

Run interactively to receive a sign-in URL on stderr. For unattended login, supply an `auth_key` in the private JSON input or use an authorized `state_file`. Without a state file the node is ephemeral. To reuse a node identity, set `state_file` to an absolute, dedicated path in a private directory. On Unix the file must have permissions `0600` and a single hard link. Keep it separate from other Tailscale installations. Peer addresses and names use the device's peer map. Set `accept_routes` to `true` to allow routes reported by that map.

## Test scope

The tests use generated keys, loopback sockets and isolated userspace stacks. They cover a second WireGuard peer with in-tunnel DNS including TCP retry, TCP half-close and IPv6 UDP, a local TLS AnyConnect gateway, Tailscale identity reuse, OpenVPN option parsing, route exclusions and offline profile validation. They do not sign into a live tailnet or need an external VPN account.
