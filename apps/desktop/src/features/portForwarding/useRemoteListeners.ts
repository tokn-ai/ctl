import { useCallback, useEffect, useRef, useState } from "react";
import { listRemoteListeners } from "../../lib/tauri";
import type { SshConnectionTarget, WorkspacePortForward } from "../../lib/types";
import { sameSshEndpoint } from "../workspace/remoteRecovery";
import { indexListeners, matchListener, type RemoteListenerObservation } from "./remoteListeners";

export type { RemoteListenerObservation } from "./remoteListeners";

const HOUR_MS = 60 * 60 * 1_000;

type Snapshot = {
  target: SshConnectionTarget;
  index: ReturnType<typeof indexListeners>;
};

function sameRoute(a: SshConnectionTarget, b: SshConnectionTarget) {
  return a === b || (a.method_id === b.method_id && a.tailscale_node_id === b.tailscale_node_id &&
    a.remote_info?.remote_id === b.remote_info?.remote_id && sameSshEndpoint(a, b));
}

function watchListeners(target: SshConnectionTarget, publish: (snapshot?: Snapshot) => void) {
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending: Promise<void> | undefined;

  function refresh() {
    // Share manual and scheduled reads. Defer the first read through React's
    // StrictMode effect replay so only a still-connected host is queried.
    pending ??= Promise.resolve().then(async () => {
      if (disposed) return;
      clearTimeout(timer);
      let snapshot: Snapshot | undefined;
      try {
        const result = await listRemoteListeners(target, true);
        snapshot = { target, index: indexListeners(result, Date.now()) };
      } catch {
        // A disconnected master or unsupported agent means unknown. Do not
        // reauthenticate or report a change to the forwarding rule.
      }
      if (disposed) return;
      publish(snapshot);
      pending = undefined;
      timer = setTimeout(refresh, HOUR_MS);
    });
    return pending;
  }

  void refresh();
  return { target, refresh, dispose() { disposed = true; clearTimeout(timer); } };
}

/** The caller supplies connected SSH routes with saved or live forwards. The native
 * list command requires an existing master and never connects to a destination. */
export function useRemoteListeners(connectedTargets: readonly SshConnectionTarget[]) {
  const watchers = useRef(new Map<string, ReturnType<typeof watchListeners>>());
  const [snapshots, setSnapshots] = useState(new Map<string, Snapshot>());
  const hosts = new Map<string, SshConnectionTarget>();
  for (const target of connectedTargets) {
    if (target.host_id && !target.unavailable && target.remote_platform !== "windows") hosts.set(target.host_id, target);
  }

  useEffect(() => () => {
    for (const watcher of watchers.current.values()) watcher.dispose();
    watchers.current.clear();
  }, []);

  useEffect(() => {
    function publish(host: string, snapshot?: Snapshot) {
      setSnapshots((previous) => {
        if (!snapshot && !previous.has(host)) return previous;
        const next = new Map(previous);
        if (snapshot) next.set(host, snapshot);
        else next.delete(host);
        return next;
      });
    }

    for (const [host, watcher] of watchers.current) {
      const current = hosts.get(host);
      if (current && sameRoute(current, watcher.target)) continue;
      watcher.dispose();
      watchers.current.delete(host);
      publish(host);
    }
    for (const [host, target] of hosts) {
      if (!watchers.current.has(host)) {
        watchers.current.set(host, watchListeners(target, (snapshot) => publish(host, snapshot)));
      }
    }
  }, [hosts]);

  const refreshListeners = useCallback(async (target?: SshConnectionTarget) => {
    if (target) await watchers.current.get(target.host_id!)?.refresh();
    else await Promise.all([...watchers.current.values()].map((watcher) => watcher.refresh()));
  }, []);

  function listenerFor(forward: WorkspacePortForward): RemoteListenerObservation {
    const snapshot = snapshots.get(forward.host_id);
    const target = hosts.get(forward.host_id);
    if (!snapshot || !target || !sameRoute(target, snapshot.target)) return { state: "unknown" };
    return matchListener(snapshot.index, forward);
  }

  return { listenerFor, refreshListeners };
}
