import type { SshConnectionTarget, WorkspaceHost, WorkspacePortForward, WorkspaceSshGateway } from "../../lib/types";
import { expandSshRoute, hasVpnRoute, isHostRouteStep, isVpnRouteStep, orderedSshRoute, resolvedVpnExecutionTarget } from "../workspace/sshRoute";

export interface VpnUsage {
  methods: { host: string; method: string; forwards: string[] }[];
  owners: Map<string, { name: string; target: SshConnectionTarget }>;
}

/** Index every method, including inherited routes. Never turn a partially
 * resolved SSH chain into an execution target for a remote action. */
export function vpnUsage(
  hosts: readonly WorkspaceHost[], gateways: readonly WorkspaceSshGateway[], forwards: readonly WorkspacePortForward[],
) {
  const usage = new Map<string, VpnUsage>();
  const by_host = new Map(hosts.map((host) => [host.host_id, host]));
  function entry(id: string) {
    let item = usage.get(id);
    if (!item) {
      item = { methods: [], owners: new Map() };
      usage.set(id, item);
    }
    return item;
  }
  function references(target: SshConnectionTarget, ids: Set<string>) {
    const pending = [target];
    const visited = new Set<SshConnectionTarget>();
    while (pending.length) {
      const current = pending.pop()!;
      if (visited.has(current)) continue;
      visited.add(current);
      for (const step of orderedSshRoute(current)) {
        if (isVpnRouteStep(step) && step.vpn_connection_id?.trim()) ids.add(step.vpn_connection_id);
        if (!isHostRouteStep(step)) continue;
        const method = by_host.get(step.host_id)?.connection_methods.find((item) => item.method_id === step.method_id);
        if (method) pending.push(method.target);
      }
    }
  }
  for (const host of hosts) {
    for (const method of host.connection_methods) {
      const target = method.target;
      if (!hasVpnRoute(target) && !target.gateway_route?.some(isHostRouteStep)) continue;
      const ids = new Set<string>();
      try {
        const route = expandSshRoute({ ...target, host_id: host.host_id }, gateways, hosts);
        route.forEach((step, index) => {
          if (step.kind !== "vpn") return;
          ids.add(step.vpn_connection_id);
          const owner = resolvedVpnExecutionTarget(route, index);
          if (owner) entry(step.vpn_connection_id).owners.set(JSON.stringify(owner), { name: route[index - 1].name, target: owner });
        });
      } catch {
        // A missing gateway does not remove a saved dependency.
        references(target, ids);
      }
      for (const id of ids) {
        entry(id).methods.push({
          host: host.name, method: method.name,
          forwards: host.preferred_method_id === method.method_id
            ? forwards.filter((item) => item.host_id === host.host_id).map((item) => item.name) : [],
        });
      }
    }
  }
  return usage;
}
