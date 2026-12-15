import { createContext, useCallback, useContext, useSyncExternalStore } from "react";
import type { CodexAttention } from "./codexActivity";

export type TabActivity =
  | { kind: "attention"; reason: CodexAttention }
  | { kind: "htop"; samples: readonly number[] }
  | { kind: "cargo"; percent: number | null }
  | { kind: "codex" };

const priority = { attention: 3, cargo: 2, codex: 1, htop: 0 };

export interface PaneUpdate {
  pane: symbol;
  activity?: TabActivity | null;
  unread?: boolean;
}

/** Progress is independent of unread output. Only the two icons for the
 * affected tab need to render when another CPU sample arrives. */
export class TabActivityStore {
  private readonly panes = new Map<string, Map<symbol, TabActivity>>();
  private readonly listeners = new Map<string, Set<() => void>>();

  subscribe(key: string, listener: () => void) {
    const group = this.listeners.get(key) ?? new Set();
    this.listeners.set(key, group);
    group.add(listener);
    return () => {
      group.delete(listener);
      if (!group.size) this.listeners.delete(key);
    };
  }

  current(key: string) {
    const panes = this.panes.get(key);
    let current: TabActivity | undefined;
    if (panes) for (const activity of panes.values()) {
      if (!current || priority[activity.kind] > priority[current.kind]) current = activity;
    }
    return current;
  }

  update(key: string, pane: symbol, activity: TabActivity | null) {
    const previous = this.current(key);
    const panes = this.panes.get(key) ?? new Map();
    if (activity) panes.set(pane, activity);
    else panes.delete(pane);
    if (panes.size) this.panes.set(key, panes);
    else this.panes.delete(key);
    if (this.current(key) !== previous) this.listeners.get(key)?.forEach((listener) => listener());
  }

  retain(open: ReadonlySet<string>) {
    for (const key of this.panes.keys()) {
      if (!open.has(key)) {
        this.panes.delete(key);
        this.listeners.get(key)?.forEach((listener) => listener());
      }
    }
  }
}

export const TabActivityContext = createContext<TabActivityStore | null>(null);

export function useTabActivity(tab_key: string | undefined): TabActivity | undefined {
  const store = useContext(TabActivityContext);
  const subscribe = useCallback((listener: () => void) =>
    store && tab_key ? store.subscribe(tab_key, listener) : () => {}, [store, tab_key]);
  return useSyncExternalStore(subscribe, () => tab_key ? store?.current(tab_key) : undefined, () => undefined);
}
