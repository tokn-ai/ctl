import { useEffect, useEffectEvent, useRef, useState } from "react";
import type { ConnectionTarget, PortForwardTarget } from "../../lib/types";
import type { useWorkspace } from "../workspace/useWorkspace";
import type { PortForwardingController } from "./usePortForwarding";
import { useRemoteListeners } from "./useRemoteListeners";

type Workspace = Pick<ReturnType<typeof useWorkspace>,
  "viewRef" | "refreshHostDiscovery" | "isClosing" | "ready" | "closing" | "port_forwards">;

export function usePortInspection(
  workspace: Workspace,
  controller: PortForwardingController,
  targets: readonly PortForwardTarget[],
  isConnected: (target: ConnectionTarget) => boolean,
  visible: boolean,
) {
  const [refreshingHosts, setRefreshing] = useState<ReadonlySet<string>>(new Set());
  const pending = useRef(new Set<string>());
  const discovery = useRef<Promise<void> | null>(null);

  const running = new Set<string>();
  const enabled = new Set<string>();
  const configured = new Set<string>();
  for (const rule of [...workspace.port_forwards, ...controller.runtime_forwards]) {
    configured.add(rule.host_id);
    if (rule.enabled) enabled.add(rule.host_id);
    if (controller.statuses.get(rule.forward_id)?.state === "active") running.add(rule.host_id);
  }
  const routes = workspace.ready && !workspace.closing
    ? targets.filter((target) => configured.has(target.host_id!) && !controller.pausedHosts.has(target.host_id!))
      .map(controller.selectedTarget)
    : [];
  const connected = routes.filter((target) => target.kind === "local_wsl" || running.has(target.host_id!) || isConnected(target));
  const { listenerFor, refreshListeners } = useRemoteListeners(connected.filter((target) => target.kind === "ssh"));
  const observed = connected.filter((target) => enabled.has(target.host_id!) || running.has(target.host_id!));

  // Last-use times come from the local broker. Keep them current while looking
  // at Ports without triggering a remote socket listing or waking idle hosts.
  const updateUsage = useEffectEvent(() => {
    if (document.hidden || controller.refreshing || workspace.isClosing()) return;
    for (const route of observed) {
      if (!pending.current.has(route.host_id!)) void controller.refreshHost(route);
    }
  });
  useEffect(() => {
    if (!visible || !observed.length) return;
    const timer = window.setInterval(updateUsage, 60_000);
    return () => window.clearInterval(timer);
  }, [visible, observed.length]);

  async function refresh(requested: readonly PortForwardTarget[]) {
    const batch = requested.filter((target) => !pending.current.has(target.host_id!));
    if (!batch.length || workspace.isClosing()) return;
    for (const target of batch) pending.current.add(target.host_id!);
    setRefreshing(new Set(pending.current));
    try {
      // An unavailable route can only recover after workspace discovery has
      // replaced the projected target, including any linked Tailscale gateway.
      if (batch.some((target) => target.kind === "ssh" && target.unavailable)) {
        discovery.current ??= workspace.refreshHostDiscovery().finally(() => { discovery.current = null; });
        await discovery.current;
      }
      if (workspace.isClosing()) return;
      await Promise.all(batch.map(async (previous) => {
        const target = workspace.viewRef.current.targets.find((item) =>
          item.kind === previous.kind && item.host_id === previous.host_id);
        if (target?.kind === "local_wsl") return controller.refreshHost(target);
        if (target?.kind !== "ssh") return;
        if (previous.kind === "ssh" && previous.unavailable && !target.unavailable) {
          // React may not have rendered the newly resolved route yet. Selecting
          // it observes the existing daemon and never replays saved rules.
          await controller.selectTarget(target);
        } else {
          await Promise.all([controller.refreshHost(target), refreshListeners(target)]);
        }
      }));
    } finally {
      for (const target of batch) pending.current.delete(target.host_id!);
      setRefreshing(new Set(pending.current));
    }
  }

  return {
    listenerFor, refreshingHosts, lastUsedAt: controller.lastUsedAt,
    refreshHost: (target: PortForwardTarget) => refresh([target]),
    refreshAll: () => refresh(targets),
  };
}
