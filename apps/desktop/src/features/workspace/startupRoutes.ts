import type { ConnectionTarget, SshConnectionTarget, WorkspaceHost } from "../../lib/types";
import { sameSshEndpoint } from "./remoteRecovery";
import { isHostRouteStep } from "./sshRoute";
import type { WorkspaceView } from "./workspaceModel";

// A null entry waits for the initial device lookup. Only targets captured at
// startup may be replaced, and only by that lookup's resolution of the same route.
export type StartupRoutes = ReadonlyMap<SshConnectionTarget, SshConnectionTarget | null>;

function usesTailscale(target: SshConnectionTarget, hosts: Map<string, WorkspaceHost>): boolean {
  if (target.tailscale_node_id) return true;
  const links = target.gateway_route?.filter(isHostRouteStep) ?? [];
  const visited = new Set<SshConnectionTarget>();
  for (const link of links) {
    const host = hosts.get(link.host_id);
    if (!host) continue;
    const method = host.connection_methods.find((item) =>
      item.method_id === link.method_id || host.source === "unavailable");
    if (!method || visited.has(method.target)) continue;
    if (method.tailscale_node_id) return true;
    visited.add(method.target);
    links.push(...(method.target.gateway_route?.filter(isHostRouteStep) ?? []));
  }
  return false;
}

export function pendingStartupRoutes(view: WorkspaceView): StartupRoutes {
  const hosts = new Map(view.hosts.map((host) => [host.host_id, host]));
  const routes = new Map<SshConnectionTarget, null>();
  for (const target of view.targets) {
    if (target.kind === "ssh" && target.unavailable && usesTailscale(target, hosts)) routes.set(target, null);
  }
  return routes;
}

export function resolvedStartupRoutes(pending: StartupRoutes, view: WorkspaceView): StartupRoutes {
  const targets = new Map(view.targets.flatMap((target) => target.kind === "ssh" ? [[target.host_id, target]] : []));
  return new Map([...pending.keys()].map((target) => [target, targets.get(target.host_id) ?? target]));
}

export function startupRoute(
  original: ConnectionTarget, current: ConnectionTarget, routes?: StartupRoutes,
): "pending" | "same" | "changed" {
  if (original.kind !== "ssh" || current.kind !== "ssh") return original.kind === current.kind ? "same" : "changed";
  const resolved = routes?.get(original);
  if (resolved === null) return "pending";
  const expected = resolved ?? original;
  return expected.host_id === current.host_id && expected.method_id === current.method_id &&
    expected.tailscale_node_id === current.tailscale_node_id &&
    expected.remote_info?.remote_id === current.remote_info?.remote_id &&
    Boolean(expected.unavailable) === Boolean(current.unavailable) &&
    sameSshEndpoint(expected, current) ? "same" : "changed";
}
