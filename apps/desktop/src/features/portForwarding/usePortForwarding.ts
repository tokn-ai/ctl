import { useCallback, useEffect, useRef, useState } from "react";
import { configurePortForward, listPortForwards } from "../../lib/tauri";
import { localizedErrorText } from "../../lib/errors";
import { LocalizedError, message, type DisplayText } from "../i18n/messages";
import { sameSshEndpoint } from "../workspace/remoteRecovery";
import { startupRoute, type StartupRoutes } from "../workspace/startupRoutes";
import { useNotificationEnvironment } from "../notifications/NotificationContext";
import type {
  ConnectionTarget,
  PortForwardStatus,
  SshConnectionTarget,
  WorkspacePortForward,
} from "../../lib/types";

type UpdateForwards = (
  update: (current: WorkspacePortForward[]) => WorkspacePortForward[],
) => void;

interface HostOperation {
  generation: number;
  target: SshConnectionTarget;
  pending: Promise<void>;
}

export interface PortForwardFeedbackOptions {
  feedback?: "inline" | "notification";
}

export type PortForwardObservation = Omit<PortForwardStatus, "message"> & { message: DisplayText | null };

const PAUSED_FORWARD = message("ports.paused");

export interface PortForwardingController {
  runtime_forwards: readonly WorkspacePortForward[];
  statuses: ReadonlyMap<string, PortForwardObservation>;
  busy: ReadonlySet<string>;
  hostErrors: ReadonlyMap<string, DisplayText>;
  refreshing: boolean;
  lastRefreshedAt: number | null;
  refreshAll(): Promise<void>;
  refreshTarget(target: SshConnectionTarget, options?: { restore?: boolean }): Promise<void>;
  pauseHost(host_id: string): Promise<void>;
  resumeHost(host_id: string): void;
  setEnabled(
    target: SshConnectionTarget,
    forward: WorkspacePortForward,
    enabled: boolean,
    options?: PortForwardFeedbackOptions,
  ): Promise<void>;
}

export function usePortForwarding(
  ready: boolean,
  targets: readonly ConnectionTarget[],
  forwards: readonly WorkspacePortForward[],
  updateForwards: UpdateForwards,
  startupRoutes?: StartupRoutes,
): PortForwardingController {
  const notifications = useNotificationEnvironment()?.store;
  const [runtime_forwards, setRuntimeForwards] = useState<ReadonlyMap<string, {
    target: SshConnectionTarget;
    statuses: readonly PortForwardStatus[];
  }>>(new Map());
  const [statuses, setStatuses] = useState<ReadonlyMap<string, PortForwardObservation>>(
    new Map(),
  );
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [hostErrors, setHostErrors] = useState<ReadonlyMap<string, DisplayText>>(
    new Map(),
  );
  const [refreshing, setRefreshing] = useState(false);
  const [lastRefreshedAt, setLastRefreshedAt] = useState<number | null>(null);
  const targetsRef = useRef(targets);
  const forwardsRef = useRef(forwards);
  const pendingRestore = useRef<Map<string, SshConnectionTarget> | null>(null);
  const operationsRef = useRef(new Map<string, HostOperation>());
  const pausedHostsRef = useRef(new Set<string>());
  const busyCountsRef = useRef(new Map<string, number>());
  const refreshCountRef = useRef(0);
  const refreshGenerationRef = useRef(0);
  const runtimeTargetsRef = useRef(new Map<string, SshConnectionTarget>());
  const runtimeTargets = new Map(targets.flatMap((target) => target.kind === "ssh"
    ? [[target.host_id!, target] as const]
    : []));
  for (const [hostId, previous] of runtimeTargetsRef.current) {
    const next = runtimeTargets.get(hostId);
    const operation = operationsRef.current.get(hostId);
    if (operation && (!next || !sameSshEndpoint(previous, next) || previous.unavailable !== next.unavailable) &&
      (!next || !sameSshEndpoint(operation.target, next) || operation.target.unavailable !== next.unavailable)) {
      operation.generation += 1;
      if (next) operation.target = next;
    }
  }
  runtimeTargetsRef.current = runtimeTargets;
  targetsRef.current = targets;
  forwardsRef.current = forwards;

  // Dialogs and background refreshes may hold an older render's target. Only
  // refreshTarget (used after an explicit connection) selects a new method.
  const selectedTarget = useCallback((target: SshConnectionTarget) => {
    const current = runtimeTargetsRef.current.get(target.host_id!);
    if (!current) throw new LocalizedError("ports.host_missing");
    return operationsRef.current.get(target.host_id!)?.target ?? current;
  }, []);

  // An older request must finish before a new method can take ownership of the
  // same forward. Invalidation also stops an old batch between awaited calls.
  const runHostOperation = useCallback((
    target: SshConnectionTarget,
    run: (isCurrent: () => boolean) => Promise<void>,
  ) => {
    const hostId = target.host_id!;
    if (!runtimeTargetsRef.current.has(hostId)) return Promise.resolve();
    const operation = operationsRef.current.get(hostId) ?? {
      generation: 0, target, pending: Promise.resolve(),
    };
    operationsRef.current.set(hostId, operation);
    if (!sameSshEndpoint(operation.target, target)) operation.generation += 1;
    operation.target = target;
    const generation = operation.generation;
    const isCurrent = () => operation.generation === generation;
    const pending = operation.pending.then(async () => {
      if (isCurrent()) await run(isCurrent);
    });
    operation.pending = pending.catch(() => undefined);
    return pending;
  }, []);

  const pauseHost = useCallback((host_id: string) => {
    pendingRestore.current?.delete(host_id);
    const operation = operationsRef.current.get(host_id);
    if (!pausedHostsRef.current.has(host_id)) {
      pausedHostsRef.current.add(host_id);
      if (operation) operation.generation += 1;
      setHostErrors((current) => withoutKey(current, host_id));
      setStatuses((current) => pausedStatuses(current, forwardsRef.current, pausedHostsRef.current));
    }
    // In-flight enables clean themselves up after invalidation. Disconnecting
    // the master must wait until that cleanup and the old queue have finished.
    return operation?.pending ?? Promise.resolve();
  }, []);

  const resumeHost = useCallback((host_id: string) => {
    pausedHostsRef.current.delete(host_id);
  }, []);

  const refreshTarget = useCallback((target: SshConnectionTarget, { restore = false }: { restore?: boolean } = {}) => {
    if (pausedHostsRef.current.has(target.host_id!)) return Promise.resolve();
    return runHostOperation(target, async (isCurrent) => {
      const hostId = target.host_id!;
      const host = target.host_name ?? target.destination;
      const reportRestoreFailure = (feedback: DisplayText) => {
        if (restore && forwardsRef.current.some((forward) => forward.host_id === hostId && forward.enabled)) {
          notifications?.notify(`port:restore:${hostId}`, {
            severity: "error", title: message("ports.restore_failed"), source: message("ports.title"), message: feedback,
          });
        }
      };
      setHostErrors((current) => isCurrent() ? withoutKey(current, hostId) : current);
      try {
        if (target.unavailable) throw new Error(target.unavailable);
        const restore_failures: { name: string; error: string | null }[] = [];
        for (const forward of forwardsRef.current) {
          if (!isCurrent()) return;
          if (forward.host_id === hostId && forward.enabled) {
            const status = await configurePortForward(target, forward, true);
            if (!isCurrent()) {
              await configurePortForward(target, forward, false);
              return;
            }
            if (status.state === "error") restore_failures.push({ name: forward.name, error: status.message });
          }
        }
        if (!isCurrent()) return;
        const next = await listPortForwards(target);
        if (!isCurrent()) return;
        if (restore_failures.length > 0) {
          const names = restore_failures.map(({ name }) => name).join(", ");
          const details = restore_failures.flatMap(({ name, error }) => error ? [`${name} — ${error}`] : []).join(" ");
          reportRestoreFailure(details
            ? message("ports.restore_failed_list", { host, names, details })
            : message("ports.restore_failed_no_detail", { host, names }));
        }
        const hostForwardIds = new Set(
          forwardsRef.current
            .filter((forward) => forward.host_id === hostId)
            .map((forward) => forward.forward_id),
        );
        setRuntimeForwards((current) => isCurrent() ? new Map(current).set(hostId, {
          target,
          statuses: next.filter((status) => !hostForwardIds.has(status.forward.forward_id)),
        }) : current);
        setStatuses((current) => {
          if (!isCurrent()) return current;
          const merged = new Map(current);
          for (const forwardId of hostForwardIds) merged.delete(forwardId);
          for (const status of next) {
            if (hostForwardIds.has(status.forward.forward_id)) {
              merged.set(status.forward.forward_id, status);
            }
          }
          return merged;
        });
      } catch (failure) {
        if (!isCurrent()) return;
        setRuntimeForwards((current) => withoutKey(current, hostId));
        setHostErrors((current) => isCurrent() ? new Map(current).set(hostId, localizedErrorText(failure)) : current);
        reportRestoreFailure(message("ports.diagnostic", { name: host, error: localizedErrorText(failure) }));
        const hostForwardIds = new Set(
          forwardsRef.current
            .filter((forward) => forward.host_id === hostId)
            .map((forward) => forward.forward_id),
        );
        setStatuses(
          (current) => isCurrent()
            ? new Map(
              [...current].filter(
                ([forwardId]) => !hostForwardIds.has(forwardId),
              ),
            ) : current,
        );
      }
    });
  }, [notifications, runHostOperation]);

  const refreshAll = useCallback(async (restore?: readonly SshConnectionTarget[]) => {
    const generation = ++refreshGenerationRef.current;
    refreshCountRef.current += 1;
    setRefreshing(true);
    const sshTargets = restore ?? targetsRef.current.filter(
      (target): target is SshConnectionTarget =>
        target.kind === "ssh" && !pendingRestore.current?.has(target.host_id!),
    );
    try {
      await Promise.all(sshTargets.map((target) => refreshTarget(selectedTarget(target), { restore: !!restore })));
      if (refreshGenerationRef.current === generation) setLastRefreshedAt(Date.now());
    } finally {
      refreshCountRef.current -= 1;
      setRefreshing(refreshCountRef.current > 0);
    }
  }, [refreshTarget, selectedTarget]);

  const setEnabled = useCallback(
    async (
      target: SshConnectionTarget,
      forward: WorkspacePortForward,
      enabled: boolean,
      { feedback = "notification" }: PortForwardFeedbackOptions = {},
    ) => {
      target = selectedTarget(target);
      const hostId = target.host_id!;
      const notifyFailure = (detail: DisplayText) => {
        if (feedback === "notification") notifications?.notify(`port:operation:${forward.forward_id}`, {
          severity: "error",
          title: message(enabled ? "ports.start_failed" : "ports.stop_failed"),
          source: message("ports.title"),
          message: detail,
        });
      };
      if (enabled && pausedHostsRef.current.has(hostId)) {
        const failure = new LocalizedError("ports.connect_first");
        notifyFailure(message("ports.connect_first_summary", { name: forward.name }));
        throw failure;
      }
      busyCountsRef.current.set(forward.forward_id, (busyCountsRef.current.get(forward.forward_id) ?? 0) + 1);
      setBusy((current) => new Set(current).add(forward.forward_id));
      try {
        await runHostOperation(target, async (isCurrent) => {
          setHostErrors((current) => isCurrent() ? withoutKey(current, hostId) : current);
          try {
            const status = await configurePortForward(target, forward, enabled);
            if (!isCurrent()) {
              if (enabled) await configurePortForward(target, forward, false);
              return;
            }
            if (status.state === "error") {
              notifyFailure(status.message
                ? message("ports.diagnostic", { name: forward.name, error: status.message })
                : message(enabled ? "ports.start_failed_summary" : "ports.stop_failed_summary", { name: forward.name }));
            }
            setStatuses((current) => {
              if (!isCurrent()) return current;
              const next = new Map(current);
              if (enabled) next.set(forward.forward_id, status);
              else next.delete(forward.forward_id);
              return next;
            });
            if (!forwardsRef.current.some((item) => item.forward_id === forward.forward_id)) {
              setRuntimeForwards((current) => {
                if (!isCurrent()) return current;
                const observed = current.get(hostId);
                if (!observed) return current;
                return new Map(current).set(hostId, {
                  ...observed,
                  statuses: enabled
                    ? observed.statuses.map((item) => item.forward.forward_id === forward.forward_id ? status : item)
                    : observed.statuses.filter((item) => item.forward.forward_id !== forward.forward_id),
                });
              });
              return;
            }
            updateForwards((current) =>
              isCurrent() ? current.map((item) =>
                item.forward_id === forward.forward_id
                  ? { ...item, enabled }
                  : item,
              ) : current,
            );
          } catch (failure) {
            if (!isCurrent()) return;
            notifyFailure(message("ports.diagnostic", { name: forward.name, error: localizedErrorText(failure) }));
            throw failure;
          }
        });
      } finally {
        const remaining = (busyCountsRef.current.get(forward.forward_id) ?? 1) - 1;
        if (remaining) busyCountsRef.current.set(forward.forward_id, remaining);
        else busyCountsRef.current.delete(forward.forward_id);
        setBusy((current) => {
          if (busyCountsRef.current.has(forward.forward_id)) return current;
          const next = new Set(current);
          next.delete(forward.forward_id);
          return next;
        });
      }
    },
    [notifications, runHostOperation, selectedTarget, updateForwards],
  );

  useEffect(() => {
    if (!ready || pendingRestore.current?.size === 0) return;
    const saved = new Set(forwards.map((forward) => forward.host_id));
    pendingRestore.current ??= new Map([...runtimeTargetsRef.current].filter(([id]) => saved.has(id)));
    const batch: SshConnectionTarget[] = [];
    for (const [id, original] of pendingRestore.current) {
      const target = runtimeTargetsRef.current.get(id);
      if (target && saved.has(id) && !pausedHostsRef.current.has(id)) {
        const route = startupRoute(original, target, startupRoutes);
        if (route === "pending") continue;
        if (route === "same") batch.push(target);
      }
      pendingRestore.current.delete(id);
    }
    if (batch.length) void refreshAll(batch);
  }, [ready, refreshAll, targets, forwards, startupRoutes]);

  useEffect(() => {
    const valid = new Set(forwards.map((forward) => forward.forward_id));
    setStatuses((current) => {
      const retained = [...current.keys()].every((forwardId) => valid.has(forwardId))
        ? current
        : new Map([...current].filter(([forwardId]) => valid.has(forwardId)));
      return pausedStatuses(retained, forwards, pausedHostsRef.current);
    });
  }, [forwards]);

  useEffect(() => {
    const valid = new Set(
      targets
        .filter(
          (target): target is SshConnectionTarget => target.kind === "ssh",
        )
        .map((target) => target.host_id!),
    );
    setHostErrors((current) => {
      if ([...current.keys()].every((hostId) => valid.has(hostId))) {
        return current;
      }
      return new Map([...current].filter(([hostId]) => valid.has(hostId)));
    });
  }, [targets]);

  const observed_forwards: WorkspacePortForward[] = [];
  const observed_statuses = new Map(statuses);
  const saved_ids = new Set(forwards.map((forward) => forward.forward_id));
  for (const [host_id, observed] of runtime_forwards) {
    const current_target = runtimeTargetsRef.current.get(host_id);
    const selected_target = operationsRef.current.get(host_id)?.target ?? current_target;
    if (!current_target || !selected_target || !sameSshEndpoint(selected_target, observed.target)) continue;
    for (const status of observed.statuses) {
      if (saved_ids.has(status.forward.forward_id)) continue;
      observed_forwards.push({
        ...status.forward, host_id, name: `CLI · ${status.forward.local_port}`, enabled: true,
      });
      observed_statuses.set(status.forward.forward_id, status);
    }
  }

  return {
    runtime_forwards: observed_forwards,
    statuses: pausedStatuses(observed_statuses, [...forwards, ...observed_forwards], pausedHostsRef.current),
    busy,
    hostErrors,
    refreshing,
    lastRefreshedAt,
    refreshAll,
    refreshTarget,
    pauseHost,
    resumeHost,
    setEnabled,
  };
}

function pausedStatuses(
  current: ReadonlyMap<string, PortForwardObservation>,
  forwards: readonly WorkspacePortForward[],
  pausedHosts: ReadonlySet<string>,
): ReadonlyMap<string, PortForwardObservation> {
  let next: Map<string, PortForwardObservation> | undefined;
  for (const forward of forwards) {
    if (!pausedHosts.has(forward.host_id)) continue;
    const status = (next ?? current).get(forward.forward_id);
    if (!forward.enabled) {
      if (status) {
        next ??= new Map(current);
        next.delete(forward.forward_id);
      }
    } else if (status?.state !== "waiting_for_authentication" || status.message !== PAUSED_FORWARD ||
      status.forward.bind_address !== forward.bind_address ||
      status.forward.local_port !== forward.local_port ||
      status.forward.remote_host !== forward.remote_host ||
      (status.forward.protocol ?? "tcp") !== (forward.protocol ?? "tcp") ||
      status.forward.remote_port !== forward.remote_port) {
      next ??= new Map(current);
      next.set(forward.forward_id, {
        forward,
        state: "waiting_for_authentication",
        message: PAUSED_FORWARD,
      });
    }
  }
  return next ?? current;
}

function withoutKey<K, V>(map: ReadonlyMap<K, V>, key: K): Map<K, V> {
  const next = new Map(map);
  next.delete(key);
  return next;
}
