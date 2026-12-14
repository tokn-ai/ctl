import { useCallback, useEffect, useRef } from "react";
import type { AttachedTab, AttachmentViewState, ConnectionTarget, SessionSummary } from "../../lib/types";
import { sessionHasEnded } from "../sessions/sessionObservation";
import { sameTarget, sessionKey } from "../targets/targets";
import { sameSshEndpoint } from "./remoteRecovery";
import { sessionReference, workspaceTabKey } from "./workspaceModel";

interface ConnectionView {
  tabs: readonly SessionSummary[];
  attached_tabs: readonly AttachedTab[];
  active_tab_key: string | null;
}

interface WorkspaceConnections extends ConnectionView {
  getView?(): ConnectionView;
  ready: boolean;
  closing: boolean;
  startupStatus(target: ConnectionTarget): "pending" | "ready" | "offline";
  restoreTab(session: SessionSummary, resize_with_window: boolean, active: boolean): void;
  activateTab(session: SessionSummary): Promise<void>;
  refreshHost(target: ConnectionTarget): Promise<void>;
  canConnect?(target: ConnectionTarget): boolean;
}

/** Keep the last successful attachment through hydration and transient reconnects. */
export function rememberAttachedTabs(
  view: Pick<ConnectionView, "tabs" | "attached_tabs">,
  states: ReadonlyMap<string, AttachmentViewState>,
  isPaused: (target: ConnectionTarget) => boolean,
): readonly AttachedTab[] {
  if (!view.attached_tabs.length && !states.size) return view.attached_tabs;
  const saved = new Map(view.attached_tabs.map((tab) => [workspaceTabKey(tab), tab]));
  let changed = false;
  for (const tab of view.tabs) {
    const key = sessionKey(tab);
    const state = states.get(key);
    if (isPaused(tab.target) || sessionHasEnded(tab) || state?.phase === "ended") {
      if (saved.delete(key)) changed = true;
    } else if (state?.phase === "attached" && saved.get(key)?.resize_with_window !== state.resize_with_window) {
      saved.set(key, { ...sessionReference(tab), resize_with_window: state.resize_with_window });
      changed = true;
    }
  }
  return changed ? [...saved.values()] : view.attached_tabs;
}

function sameRoute(before: ConnectionTarget, after: ConnectionTarget) {
  if (before.kind !== "ssh" || after.kind !== "ssh") return before.kind === after.kind;
  return before.method_id === after.method_id &&
    before.remote_info?.remote_id === after.remote_info?.remote_id && sameSshEndpoint(before, after);
}

/** Connection policy lives above storage: loading a document is still pure I/O. */
export function useWorkspaceConnections(options: WorkspaceConnections) {
  const current = useRef(options);
  current.current = options;
  const pending = useRef<Map<string, ConnectionTarget> | null>(null);
  const mounted = useRef(false);
  const hostConnection = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      hostConnection.current += 1;
    };
  }, []);

  useEffect(() => {
    if (!options.ready || options.closing || pending.current?.size === 0) return;
    const view = options.getView?.() ?? options;
    const tabs = new Map(view.tabs.map((tab) => [sessionKey(tab), tab]));
    const saved = new Map(view.attached_tabs.map((tab) => [workspaceTabKey(tab), tab]));
    // Freeze the startup list. Only an outstanding passive host check may defer
    // an attempt. A later reconnect, tab open or route change never adds one.
    pending.current ??= new Map([...tabs].filter(([key]) => saved.has(key))
      .map(([key, tab]) => [key, tab.target]));
    for (const [key, target] of pending.current) {
      const tab = tabs.get(key);
      const record = saved.get(key);
      if (tab && record && !sessionHasEnded(tab) && sameRoute(target, tab.target) &&
          options.canConnect?.(tab.target) !== false) {
        const status = options.startupStatus(tab.target);
        if (status === "pending") continue;
        if (status === "ready") options.restoreTab(tab, record.resize_with_window, key === view.active_tab_key);
      }
      pending.current.delete(key);
    }
  }, [options]);

  return useCallback(async (target: ConnectionTarget, resume_session_key?: string) => {
    const before = { ...current.current, ...current.current.getView?.() };
    if (!before.ready || before.closing || before.canConnect?.(target) === false) return;
    const attempt = ++hostConnection.current;
    const hostTabs = before.tabs.filter((tab) =>
      sameTarget(tab.target, target),
    );
    const active = hostTabs.find((tab) => sessionKey(tab) === before.active_tab_key);
    // A tab-specific request must never fall back to a different tab, even if
    // the original was closed during host verification.
    const selected = resume_session_key === undefined ? active ?? hostTabs[0]
      : before.active_tab_key === resume_session_key ? active : undefined;

    // Finish inspection first so attaching cannot invalidate its observations.
    await before.refreshHost(target);

    const after = { ...current.current, ...current.current.getView?.() };
    if (
      !selected ||
      !mounted.current ||
      hostConnection.current !== attempt ||
      !after.ready ||
      after.closing ||
      after.canConnect?.(target) === false ||
      after.active_tab_key !== before.active_tab_key
    )
      return;
    const tab = after.tabs.find(
      (candidate) => sessionKey(candidate) === sessionKey(selected),
    );
    // A late probe/inspection must not resurrect a closed tab or removed host.
    if (tab) await after.activateTab(tab);
  }, []);
}
