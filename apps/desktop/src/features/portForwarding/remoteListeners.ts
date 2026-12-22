import type { LocalPortForward, TcpListenerCatalog } from "../../lib/types";

type Protocol = "tcp" | "udp";
type ListenerState = "listening" | "not_listed" | "unknown";

export type RemoteListenerObservation = (
  | { state: ListenerState; protocol?: never }
  /** The listed half of a TCP/UDP forward, when only one is present. */
  | { state: "partial"; protocol: Protocol }
) & { checked_at_ms?: number };

function address(host: string): string {
  if (!host.includes(":")) return host.toLowerCase();
  const literal = host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : host;
  if (!/^[a-f\d.:]+$/i.test(literal)) return host;
  try {
    // Normalize IPv6 compression and brackets without resolving names.
    return new URL(`http://[${literal}]`).hostname;
  } catch {
    return host;
  }
}

// Build this index once per host observation. A row lookup should never scan
// every socket on the host, even when several forwards share a destination.
export function indexListeners(result: TcpListenerCatalog, checked_at_ms: number) {
  const ports = new Map<number, Record<Protocol, Set<string>>>();
  let udp_supported = result.udp_supported === true;
  for (const listener of result.listeners) {
    const entry = ports.get(listener.port) ?? { tcp: new Set<string>(), udp: new Set<string>() };
    entry[listener.protocol ?? "tcp"].add(address(listener.bind_address));
    if (listener.protocol === "udp") udp_supported = true;
    ports.set(listener.port, entry);
  }
  return { ports, checked_at_ms, udp_supported, complete: result.warnings.length === 0 };
}

type Snapshot = ReturnType<typeof indexListeners>;

/** The SSH host can report sockets on its own interfaces, never the health
 * of a service or what a different host behind the tunnel is listening on. */
export function matchListener(snapshot: Snapshot, forward: LocalPortForward): RemoteListenerObservation {
  const { checked_at_ms } = snapshot;
  const host = address(forward.remote_host);
  const localhost = host === "localhost" || host === "localhost.";
  const ipv4 = /^127(?:\.(?:\d|[1-9]\d|1\d\d|2[0-4]\d|25[0-5])){3}$/.test(host);
  const ipv6 = host === "[::1]";
  const port = snapshot.ports.get(forward.remote_port);

  function observed(protocol: Protocol): ListenerState {
    const addresses = port?.[protocol];
    if (addresses?.has(host) ||
      (localhost && (addresses?.has("127.0.0.1") || addresses?.has("[::1]"))) ||
      ((localhost || ipv4) && addresses?.has("0.0.0.0")) ||
      ((localhost || ipv6) && addresses?.has("[::]"))) return "listening";

    // A wildcard doesn't establish ownership of an arbitrary destination.
    // An IPv6 wildcard might also accept IPv4; the listing omits IPV6_V6ONLY.
    if ((!localhost && !ipv4 && !ipv6) || (ipv4 && addresses?.has("[::]")) ||
      !snapshot.complete || (protocol === "udp" && !snapshot.udp_supported)) return "unknown";
    return "not_listed";
  }

  if (forward.protocol !== "any") return { state: observed(forward.protocol ?? "tcp"), checked_at_ms };
  const tcp = observed("tcp");
  const udp = observed("udp");
  if (tcp === udp) return { state: tcp, checked_at_ms };
  if (tcp === "unknown" || udp === "unknown") return { state: "unknown", checked_at_ms };
  return { state: "partial", protocol: tcp === "listening" ? "tcp" : "udp", checked_at_ms };
}
