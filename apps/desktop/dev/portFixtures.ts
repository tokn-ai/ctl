import type {
  ConnectionTarget, HostCatalogDocument, LocalPortAvailability, LocalPortForward, PortForwardProtocol,
  PortForwardStatus, SessionSummary, SshConnectionTarget, TcpListenerCatalog, WorkspaceDocument,
} from "../src/lib/types";

type Owner = Pick<SshConnectionTarget, "host_id" | "destination">;

function sameOwner(left: Owner, right: Owner) {
  return left.host_id === right.host_id && left.destination === right.destination;
}

/** Keep daemon-owned listeners independent of the sample workspace's saved rules. */
export function previewPorts(
  mode: string | null,
  workspace: WorkspaceDocument,
  hosts: HostCatalogDocument,
  sessions: SessionSummary[],
) {
  if (mode === "empty") workspace.port_forwards = [];
  const tailscale = mode === "tailscale-recovery";
  if (tailscale) {
    const staging = hosts.hosts.find((host) => host.host_id === "preview-staging")!;
    staging.connection_methods[0].tailscale_node_id = "sample-staging";
  }
  let discoveryFailed = tailscale;
  if (mode === "recovery") {
    const metrics = workspace.port_forwards?.find((rule) => rule.forward_id === "preview-metrics");
    if (metrics) metrics.enabled = true;
  }
  if (mode === "windows") {
    const staging = hosts.hosts.find((host) => host.host_id === "preview-staging")!;
    for (const method of staging.connection_methods) method.target.remote_platform = "windows";
    for (const { target } of sessions) {
      if (target.kind === "ssh" && target.host_id === staging.host_id) target.remote_platform = "windows";
    }
  }

  const runtime = new Map<string, { owner: Owner; status: PortForwardStatus }>();
  const now = Date.now();
  const usage = new Map([
    ["preview-api", now - 3 * 60_000],
    ["preview-db", now - 4 * 3_600_000],
    ["preview-cli-redis", now - 53 * 60_000],
  ]);
  let serviceStopped = mode === "service-stopped";
  let fail_list = mode === "offline";
  let fail_start = mode === "recovery";
  let fail_stop = mode === "recovery";

  function check(port: number, protocol: PortForwardProtocol = "tcp", exclude_id?: string): LocalPortAvailability {
    // In the Ports scenarios a local web server already owns TCP 3000.
    const busy = (mode !== null && port === 3000 && protocol !== "udp") ||
      [...runtime.values()].some(({ status }) => {
        const { forward, state } = status;
        const bound = forward.protocol ?? "tcp";
        return state === "active" && forward.forward_id !== exclude_id && forward.local_port === port &&
          (bound === "any" || protocol === "any" || bound === protocol);
      });
    return { port, available: !busy, message: busy ? "The local port is already in use." : null };
  }

  function start(owner: Owner, forward: LocalPortForward, connected: boolean): PortForwardStatus {
    let status: PortForwardStatus;
    if (!connected) {
      status = { forward, state: "waiting_for_authentication", message: "Connect this host to activate the forward." };
    } else if (fail_start && forward.forward_id === "preview-db") {
      fail_start = false;
      status = { forward, state: "error", message: "SSH could not open the listener. Try again." };
    } else {
      const { available, message } = check(forward.local_port, forward.protocol, forward.forward_id);
      status = { forward, state: available ? "active" : "error", message };
    }
    status.last_used_at_ms = usage.get(forward.forward_id);
    runtime.set(forward.forward_id, { owner, status });
    return structuredClone(status);
  }

  if (mode !== null && mode !== "empty") {
    start({ host_id: "preview-dev", destination: "dev-server" }, {
      forward_id: "preview-cli-redis", bind_address: "127.0.0.1", local_port: 16379,
      remote_host: "redis.internal", remote_port: 6379, protocol: "tcp",
    }, true);
  }

  return {
    check,
    devices() {
      if (discoveryFailed) {
        discoveryFailed = false;
        return { devices: [], warnings: [], state: "error" };
      }
      return { devices: tailscale ? [{
        node_id: "sample-staging", name: "Staging server", dns_name: "staging.example",
        addresses: ["192.0.2.45"], online: true, os: "linux",
      }] : [], warnings: [], state: "available" };
    },
    configure(target: SshConnectionTarget, input: LocalPortForward, enabled: boolean, connected: boolean): PortForwardStatus {
      // Native IPC drops the workspace name, host and saved enable preference.
      const { forward_id, bind_address, local_port, remote_host, remote_port, protocol = "tcp" } = input;
      const forward = { forward_id, bind_address, local_port, remote_host, remote_port, protocol };
      if (enabled && target.remote_platform === "windows" && protocol !== "tcp") {
        throw new Error("Use TCP forwarding on Windows.");
      }
      if (enabled) return start(target, forward, connected);
      if (fail_stop && forward_id === "preview-api" && runtime.get(forward_id)?.status.state === "active") {
        fail_stop = false;
        throw new Error("SSH could not cancel the listener. The forward is still active.");
      }
      runtime.delete(forward_id);
      return { forward, state: "waiting_for_authentication", message: null, last_used_at_ms: usage.get(forward_id) };
    },
    list(target: SshConnectionTarget) {
      if (fail_list && target.host_id === "preview-dev") {
        fail_list = false;
        throw new Error("The forwarding service did not respond. Retry to check the current status.");
      }
      return [...runtime.values()].filter((item) => sameOwner(item.owner, target))
        .map(({ status }) => structuredClone(status));
    },
    connectionChanged(target: ConnectionTarget, connected: boolean) {
      if (target.kind !== "ssh") return;
      for (const { owner, status } of runtime.values()) {
        if (!sameOwner(owner, target) || (connected && status.state !== "waiting_for_authentication")) continue;
        start(owner, status.forward, connected);
      }
    },
    listeners(target: SshConnectionTarget): TcpListenerCatalog {
      if (target.remote_platform === "windows") throw new Error("Use manual TCP forwarding on Windows.");
      const hideDatabase = serviceStopped && target.host_id === "preview-dev";
      if (hideDatabase) serviceStopped = false;
      return {
        udp_supported: true,
        listeners: [
          { bind_address: "0.0.0.0", port: 5173, protocol: "tcp" },
          { bind_address: "127.0.0.1", port: 5353, protocol: "tcp" },
          { bind_address: "127.0.0.1", port: 5353, protocol: "udp" },
          ...hideDatabase ? [] : [{ bind_address: "127.0.0.1", port: 5432, protocol: "tcp" as const }],
          { bind_address: "0.0.0.0", port: 8080, protocol: "tcp" },
          { bind_address: "127.0.0.1", port: 9090, protocol: "tcp" },
        ],
        warnings: [],
      };
    },
  };
}
