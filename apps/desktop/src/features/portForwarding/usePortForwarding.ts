import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { configurePortForward, listPortForwards } from "../../lib/tauri";
import { errorMessage, localizedErrorText } from "../../lib/errors";
import { LocalizedError, message, type DisplayText } from "../i18n/messages";
import { targetLabel } from "../targets/targets";
import { sameSshEndpoint } from "../workspace/remoteRecovery";
import { startupRoute, type StartupRoutes } from "../workspace/startupRoutes";
import { useNotificationEnvironment } from "../notifications/NotificationContext";
import { PortUsage, sameForward } from "./portUsage";
import type {
  ConnectionTarget,
  PortForwardStatus,
  PortForwardTarget,
  WorkspacePortForward,
} from "../../lib/types";

type UpdateForwards = (
  update: (current: WorkspacePortForward[]) => WorkspacePortForward[],
) => void;

interface HostOperation {
  generation: number;
  target: PortForwardTarget;
  pending: Promise<void>;
  checking?: number;
}

export interface PortForwardFeedbackOptions {
  feedback?: "inline" | "notification";
}

export type PortForwardObservation = Omit<PortForwardStatus, "message"> & { message: DisplayText | null };

interface HostSnapshot {
  target: PortForwardTarget;
  checked: boolean;
  error?: DisplayText;
  statuses: ReadonlyMap<string, PortForwardObservation>;
  runtimeIds: ReadonlySet<string>;
}

type PendingAction = "start" | "stop";
type CheckMode = "observe" | "reconnect" | "restore";
const PAUSED_FORWARD = message("ports.paused");

export interface PortForwardingController {
  runtime_forwards: readonly WorkspacePortForward[];
  statuses: ReadonlyMap<string, PortForwardObservation>;
  busy: ReadonlySet<string>;
  pending: ReadonlyMap<string, PendingAction>;
  checkedHosts: ReadonlySet<string>;
  pausedHosts: ReadonlySet<string>;
  hostErrors: ReadonlyMap<string, DisplayText>;
  refreshing: boolean;
  lastRefreshedAt: number | null;
  lastUsedAt(forward: WorkspacePortForward): number | undefined;
  selectedTarget(target: PortForwardTarget): PortForwardTarget;
  refreshAll(): Promise<void>;
  refreshHost(target: PortForwardTarget): Promise<void>;
  selectTarget(target: PortForwardTarget): Promise<void>;
  refreshTarget(target: PortForwardTarget): Promise<void>;
  restoreAll(): Promise<void>;
  pauseHost(host_id: string): Promise<void>;
  resumeHost(host_id: string): void;
  setEnabled(
    target: PortForwardTarget,
    forward: WorkspacePortForward,
    enabled: boolean,
    options?: PortForwardFeedbackOptions,
  ): Promise<void>;
}

function sameRoute(left: PortForwardTarget, right: PortForwardTarget) {
  if (left.kind !== "ssh" || right.kind !== "ssh") return left.kind === right.kind;
  return sameSshEndpoint(left, right) && left.unavailable === right.unavailable &&
    left.tailscale_node_id === right.tailscale_node_id &&
    left.remote_info?.remote_id === right.remote_info?.remote_id;
}

export function usePortForwarding(
  ready: boolean,
  targets: readonly ConnectionTarget[],
  forwards: readonly WorkspacePortForward[],
  updateForwards: UpdateForwards,
  startupRoutes?: StartupRoutes,
  currentWorkspace?: { readonly current: { port_forwards: readonly WorkspacePortForward[] } },
  preferenceScope: string | null = null,
): PortForwardingController {
  const notifications = useNotificationEnvironment()?.store;
  const usage = useMemo(() => new PortUsage(preferenceScope), [preferenceScope]);
  useEffect(() => {
    if (ready) usage.sync(forwards);
  }, [ready, forwards, usage]);
  const [snapshots, setSnapshots] = useState<ReadonlyMap<string, HostSnapshot>>(new Map());
  const [pending, setPending] = useState<ReadonlyMap<string, PendingAction>>(new Map());
  const [refreshing, setRefreshing] = useState(false);
  const [lastRefreshedAt, setLastRefreshedAt] = useState<number | null>(null);
  const snapshotsRef = useRef(snapshots);
  const pendingRef = useRef(pending);
  const forwardsRef = useRef(forwards);
  const pendingRestore = useRef<Map<string, PortForwardTarget> | null>(null);
  const operationsRef = useRef(new Map<string, HostOperation>());
  const pausedHostsRef = useRef(new Set<string>());
  const refreshCountRef = useRef(0);
  const refreshGenerationRef = useRef(0);
  const runtimeTargetsRef = useRef(new Map<string, PortForwardTarget>());
  const runtimeTargets = new Map(targets.flatMap((target) => target.kind !== "local"
    ? [[target.host_id!, target] as const]
    : []));
  for (const [hostId, operation] of operationsRef.current) {
    const previous = runtimeTargetsRef.current.get(hostId);
    const next = runtimeTargets.get(hostId);
    if (previous === next || (previous && next && sameRoute(previous, next))) continue;
    if (!next || !sameRoute(operation.target, next)) {
      operation.generation += 1;
      if (next) operation.target = next;
    }
  }
  runtimeTargetsRef.current = runtimeTargets;
  forwardsRef.current = forwards;

  // Save-and-start can run between a committed workspace change and its render.
  const currentForwards = useCallback(
    () => currentWorkspace?.current.port_forwards ?? forwardsRef.current,
    [currentWorkspace],
  );

  // A second operation can start before React renders the result of its predecessor.
  const publish = useCallback((hostId: string, snapshot?: HostSnapshot) => {
    const next = new Map(snapshotsRef.current);
    if (snapshot) next.set(hostId, snapshot);
    else next.delete(hostId);
    snapshotsRef.current = next;
    setSnapshots(next);
  }, []);

  // Passive checks and stale dialogs follow the last explicitly selected SSH method.
  const selectedTarget = useCallback((target: PortForwardTarget) => {
    const current = runtimeTargetsRef.current.get(target.host_id!);
    if (!current) throw new LocalizedError("ports.host_missing");
    return operationsRef.current.get(target.host_id!)?.target ?? current;
  }, []);

  useEffect(() => {
    for (const [id, snapshot] of snapshotsRef.current) {
      const target = runtimeTargetsRef.current.get(id);
      if (!target || !sameRoute(selectedTarget(target), snapshot.target)) publish(id);
    }
    for (const id of pausedHostsRef.current) {
      if (!runtimeTargetsRef.current.has(id)) pausedHostsRef.current.delete(id);
    }
    for (const [id, operation] of operationsRef.current) {
      if (runtimeTargetsRef.current.has(id)) continue;
      // A removed host may reappear before listener cleanup finishes. Keep its
      // queue in that case, but never its old route or observations.
      void operation.pending.then(() => {
        if (!runtimeTargetsRef.current.has(id)) operationsRef.current.delete(id);
      });
    }
  }, [publish, selectedTarget, targets]);

  // Serialize listener ownership changes and invalidate a batch between awaited calls.
  const runHostOperation = useCallback((
    target: PortForwardTarget,
    run: (isCurrent: () => boolean) => Promise<void>,
    check?: CheckMode,
  ) => {
    const hostId = target.host_id!;
    if (!runtimeTargetsRef.current.has(hostId)) return Promise.resolve();
    const operation: HostOperation = operationsRef.current.get(hostId) ?? {
      generation: 0, target, pending: Promise.resolve(),
    };
    operationsRef.current.set(hostId, operation);
    if (!sameRoute(operation.target, target)) operation.generation += 1;
    operation.target = target;
    const generation = operation.generation;
    // Opening the sidebar during a restore can share the list already queued
    // for this route. A start, stop or route change always breaks that sharing.
    if (check === "observe" && operation.checking === generation) return operation.pending;
    operation.checking = check ? generation : undefined;
    const isCurrent = () => operation.generation === generation;
    const task = operation.pending.then(async () => {
      if (isCurrent()) await run(isCurrent);
    });
    const pending = task.catch(() => undefined);
    operation.pending = pending;
    if (check) void pending.then(() => {
      if (operation.pending === pending) operation.checking = undefined;
    });
    return task;
  }, []);

  const pauseHost = useCallback((host_id: string) => {
    pendingRestore.current?.delete(host_id);
    const operation = operationsRef.current.get(host_id);
    if (!pausedHostsRef.current.has(host_id)) {
      pausedHostsRef.current.add(host_id);
      if (operation) operation.generation += 1;
      const previous = snapshotsRef.current.get(host_id);
      publish(host_id, previous && { ...previous, checked: false, error: undefined });
    }
    // Wait for invalidated enables to cancel before disconnecting the SSH master.
    return operation?.pending ?? Promise.resolve();
  }, [publish]);

  const resumeHost = useCallback((host_id: string) => {
    if (pausedHostsRef.current.delete(host_id)) publish(host_id);
  }, [publish]);

  const checkTarget = useCallback((target: PortForwardTarget, mode: CheckMode) => {
    const hostId = target.host_id!;
    if (pausedHostsRef.current.has(hostId)) return Promise.resolve();
    return runHostOperation(target, async (isCurrent) => {
      const host = targetLabel(target);
      const reportRestoreFailure = (feedback: DisplayText) => {
        if (mode === "restore" && currentForwards().some((forward) => forward.host_id === hostId && forward.enabled)) {
          notifications?.notify(`port:restore:${hostId}`, {
            severity: "error", title: message("ports.restore_failed"), source: message("ports.title"), message: feedback,
          });
        }
      };
      const failures: { name: string; error: string | null }[] = [];
      const statuses = new Map<string, PortForwardObservation>();
      const runtimeIds = new Set<string>();
      try {
        if (target.kind === "ssh" && target.unavailable) throw new Error(target.unavailable);
        if (mode !== "observe") {
          for (const forward of currentForwards()) {
            if (forward.host_id !== hostId || !forward.enabled) continue;
            if (!isCurrent()) return;
            let status: PortForwardStatus;
            try {
              status = await configurePortForward(target, forward, true);
            } catch (failure) {
              if (!isCurrent()) return;
              // A rejected rule has no daemon record. Keep its diagnostic alongside
              // the successfully queried rules and continue restoring this host.
              statuses.set(forward.forward_id, { forward, state: "error", message: localizedErrorText(failure) });
              failures.push({ name: forward.name, error: errorMessage(failure) });
              continue;
            }
            if (!isCurrent()) {
              await configurePortForward(target, forward, false);
              return;
            }
            if (status.state === "error") {
              failures.push({ name: forward.name, error: status.message });
              statuses.set(forward.forward_id, status);
            }
          }
        }
        if (!isCurrent()) return;
        const listed = await listPortForwards(target);
        if (!isCurrent()) return;
        const saved = new Set(currentForwards().map((item) => item.forward_id));
        for (const status of listed) {
          const id = status.forward.forward_id;
          if (!saved.has(id)) runtimeIds.add(id);
          statuses.set(id, status);
        }
        usage.observe(hostId, statuses.values());
        publish(hostId, { target, checked: true, statuses, runtimeIds });
        if (failures.length) {
          const names = failures.map(({ name }) => name).join(", ");
          const details = failures.flatMap(({ name, error }) => error ? [`${name} — ${error}`] : []).join(" ");
          reportRestoreFailure(details
            ? message("ports.restore_failed_list", { host, names, details })
            : message("ports.restore_failed_no_detail", { host, names }));
        }
      } catch (failure) {
        if (!isCurrent()) return;
        const error = localizedErrorText(failure);
        publish(hostId, { target, checked: false, error, statuses, runtimeIds });
        reportRestoreFailure(message("ports.diagnostic", { name: host, error }));
      }
    }, mode);
  }, [currentForwards, notifications, publish, runHostOperation, usage]);

  const checkBatch = useCallback(async (mode: CheckMode, batch: readonly PortForwardTarget[]) => {
    const generation = ++refreshGenerationRef.current;
    refreshCountRef.current += 1;
    setRefreshing(true);
    try {
      await Promise.all(batch.map((target) => checkTarget(target, mode)));
      if (refreshGenerationRef.current === generation) setLastRefreshedAt(Date.now());
    } finally {
      refreshCountRef.current -= 1;
      setRefreshing(refreshCountRef.current > 0);
    }
  }, [checkTarget]);

  const availableTargets = useCallback(() => [...runtimeTargetsRef.current.values()]
    .filter((target) => !pendingRestore.current?.has(target.host_id!))
    .map(selectedTarget), [selectedTarget]);

  const refreshAll = useCallback(() => checkBatch("observe", availableTargets()), [availableTargets, checkBatch]);
  const restoreAll = useCallback(() => checkBatch("restore", availableTargets()), [availableTargets, checkBatch]);
  const refreshHost = useCallback((target: PortForwardTarget) => {
    const id = target.host_id!;
    if (!runtimeTargetsRef.current.has(id) || pendingRestore.current?.has(id)) return Promise.resolve();
    return checkBatch("observe", [selectedTarget(target)]);
  }, [checkBatch, selectedTarget]);
  const selectTarget = useCallback((target: PortForwardTarget) => checkBatch("observe", [target]), [checkBatch]);
  const refreshTarget = useCallback((target: PortForwardTarget) => checkBatch("reconnect", [target]), [checkBatch]);

  const setEnabled = useCallback(
    async (
      target: PortForwardTarget,
      forward: WorkspacePortForward,
      enabled: boolean,
      { feedback = "notification" }: PortForwardFeedbackOptions = {},
    ) => {
      const id = forward.forward_id;
      const hostId = target.host_id!;
      const notifyFailure = (detail: DisplayText) => {
        if (feedback === "notification") notifications?.notify(`port:operation:${id}`, {
          severity: "error",
          title: message(enabled ? "ports.start_failed" : "ports.stop_failed"),
          source: message("ports.title"),
          message: detail,
        });
      };
      target = selectedTarget(target);
      if (enabled && pausedHostsRef.current.has(hostId)) {
        notifyFailure(message("ports.connect_first_summary", { name: forward.name }));
        throw new LocalizedError("ports.connect_first");
      }
      if (pendingRef.current.has(id) || forward.host_id !== hostId) throw new LocalizedError("ports.forward_changed");
      pendingRef.current = new Map(pendingRef.current).set(id, enabled ? "start" : "stop");
      setPending(pendingRef.current);
      try {
        const runtime = !currentForwards().some((item) => item.forward_id === id);
        const currentDefinition = () => {
          const saved = currentForwards().find((item) => item.forward_id === id);
          if (saved) return !runtime && saved.host_id === hostId && sameForward(saved, forward);
          if (!runtime) return false;
          const observed = snapshotsRef.current.get(hostId);
          const entry = observed?.statuses.get(id);
          return observed && sameRoute(observed.target, target) && observed.runtimeIds.has(id) &&
            entry && sameForward(entry.forward, forward);
        };
        let confirmed = false;
        await runHostOperation(target, async (isCurrent) => {
          if (!currentDefinition()) throw new LocalizedError("ports.forward_changed");
          const status = await configurePortForward(target, forward, enabled);
          if (!isCurrent() || !currentDefinition()) {
            if (enabled) await configurePortForward(target, forward, false);
            return;
          }
          if (!sameForward(status.forward, forward)) throw new LocalizedError("ports.forward_changed");
          // ctld acknowledges removal with an empty waiting status. An error or
          // live listener cannot authorize deletion of the saved definition.
          if (!enabled && (status.state !== "waiting_for_authentication" || status.message !== null)) {
            if (status.state === "error" && status.message) throw new Error(status.message);
            throw new LocalizedError("ports.stop_failed_summary", { name: forward.name });
          }
          if (status.state === "error") {
            notifyFailure(status.message
              ? message("ports.diagnostic", { name: forward.name, error: status.message })
              : message("ports.start_failed_summary", { name: forward.name }));
          }
          const last = snapshotsRef.current.get(hostId);
          const previous = last && sameRoute(last.target, target) ? last : undefined;
          const statuses = new Map(previous?.statuses);
          const runtimeIds = new Set(previous?.runtimeIds);
          if (enabled) statuses.set(id, status);
          else {
            statuses.delete(id);
            runtimeIds.delete(id);
          }
          // Removal replies include any activity since the previous listing.
          usage.observe(hostId, [status]);
          publish(hostId, { checked: false, ...previous, target, statuses, runtimeIds });
          if (!runtime && currentForwards().some((item) => item.forward_id === id && item.enabled !== enabled)) {
            // Waiting and failed starts are retained by ctld. Preserve the user's
            // requested state separately from that listener's observed state.
            updateForwards((current) => current.map((item) =>
              item.host_id === hostId && sameForward(item, forward) ? { ...item, enabled } : item));
          }
          confirmed = true;
        });
        if (!confirmed) throw new LocalizedError("ports.forward_changed");
      } catch (failure) {
        notifyFailure(message("ports.diagnostic", { name: forward.name, error: localizedErrorText(failure) }));
        throw failure;
      } finally {
        const next = new Map(pendingRef.current);
        next.delete(id);
        pendingRef.current = next;
        setPending(next);
      }
    },
    [currentForwards, notifications, publish, runHostOperation, selectedTarget, updateForwards, usage],
  );

  useEffect(() => {
    if (!ready || pendingRestore.current?.size === 0) return;
    const saved = new Set(forwards.map((forward) => forward.host_id));
    pendingRestore.current ??= new Map([...runtimeTargetsRef.current].filter(([id]) => saved.has(id)));
    const batch: PortForwardTarget[] = [];
    for (const [id, original] of pendingRestore.current) {
      const target = runtimeTargetsRef.current.get(id);
      if (target && saved.has(id) && !pausedHostsRef.current.has(id)) {
        const route = startupRoute(original, target, startupRoutes);
        if (route === "pending") continue;
        if (route === "same") batch.push(selectedTarget(target));
      }
      pendingRestore.current.delete(id);
    }
    if (batch.length) void checkBatch("restore", batch);
  }, [ready, checkBatch, selectedTarget, targets, forwards, startupRoutes]);

  const runtime_forwards: WorkspacePortForward[] = [];
  const statuses = new Map<string, PortForwardObservation>();
  const hostErrors = new Map<string, DisplayText>();
  const checkedHosts = new Set<string>();
  const saved = new Map(forwards.map((forward) => [forward.forward_id, forward]));
  for (const [hostId, snapshot] of snapshots) {
    const current = runtimeTargets.get(hostId);
    if (!current || !sameRoute(selectedTarget(current), snapshot.target)) continue;
    if (snapshot.checked) checkedHosts.add(hostId);
    if (snapshot.error) hostErrors.set(hostId, snapshot.error);
    for (const [id, status] of snapshot.statuses) {
      const rule = saved.get(id);
      if (snapshot.runtimeIds.has(id)) {
        if (rule) continue;
        runtime_forwards.push({
          ...status.forward, host_id: hostId, name: `CLI · ${status.forward.local_port}`, enabled: true,
        });
      } else if (!rule || rule.host_id !== hostId || !sameForward(rule, status.forward)) continue;
      statuses.set(id, status);
    }
  }
  for (const forward of [...forwards, ...runtime_forwards]) {
    if (!pausedHostsRef.current.has(forward.host_id)) continue;
    if (!forward.enabled) statuses.delete(forward.forward_id);
    else statuses.set(forward.forward_id, { forward, state: "waiting_for_authentication", message: PAUSED_FORWARD });
  }

  return {
    runtime_forwards,
    statuses,
    busy: new Set(pending.keys()),
    pending,
    checkedHosts,
    pausedHosts: new Set(pausedHostsRef.current),
    hostErrors,
    refreshing,
    lastRefreshedAt,
    lastUsedAt: (forward) => usage.lastUsedAt(forward) ?? statuses.get(forward.forward_id)?.last_used_at_ms,
    selectedTarget,
    refreshAll,
    refreshHost,
    selectTarget,
    refreshTarget,
    restoreAll,
    pauseHost,
    resumeHost,
    setEnabled,
  };
}
