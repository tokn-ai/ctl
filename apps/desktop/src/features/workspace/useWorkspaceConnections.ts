import { useCallback, useEffect, useRef } from "react";
import type { ConnectionTarget, SessionSummary } from "../../lib/types";
import { sameTarget, sessionKey } from "../targets/targets";

interface WorkspaceConnections {
  getView?(): { tabs: readonly SessionSummary[]; active_tab_key: string | null };
  ready: boolean;
  closing: boolean;
  tabs: readonly SessionSummary[];
  active_tab_key: string | null;
  activateTab(session: SessionSummary): Promise<void>;
  refreshHost(target: ConnectionTarget): Promise<void>;
  canConnect?(target: ConnectionTarget): boolean;
}

/** Connection policy lives above storage: loading a document is still pure I/O. */
export function useWorkspaceConnections(options: WorkspaceConnections) {
  const current = useRef(options);
  current.current = options;
  const restored = useRef(false);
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
    if (!options.ready || options.closing || restored.current) return;
    restored.current = true;
    const selected = options.tabs.find(
      (tab) => sessionKey(tab) === options.active_tab_key,
    );
    // One startup intent, not an effect that retries errors or reopens closed tabs.
    // The attachment controller defers it until the renderer is ready.
    if (selected?.target.kind === "local") void options.activateTab(selected);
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
