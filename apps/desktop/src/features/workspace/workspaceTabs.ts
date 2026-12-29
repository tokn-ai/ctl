import type { SessionSummary, TaskTab } from "../../lib/types";
import { sessionHasEnded } from "../sessions/sessionObservation";
import { sessionKey } from "../targets/targets";
import { openTerminalTab, renderedTabOrder } from "../tabs/tabState";
import { workspaceTabKey, type WorkspaceView } from "./workspaceModel";

const MAX_CLOSED_WORKSPACE_TABS = 20;

export interface WorkspaceTabSummary {
  tab_key: string;
  kind: SessionSummary["target"]["kind"] | "task";
  name: string;
  host: string;
  pinned: boolean;
  directory?: string | null;
}

export interface ClosedTabPosition {
  left_key: string | null;
  right_key: string | null;
  index: number;
  pinned?: boolean;
  /** Shared strip order for tabs that may be reopened in any order. */
  group_order?: readonly string[];
}

export type ClosedWorkspaceTab = {
  tab_key: string;
  position: ClosedTabPosition;
} & (
  | { kind: "session"; was_attached: boolean }
  | { kind: "task"; tab: TaskTab }
);

export type ReopenableTab =
  | { kind: "session"; entry: Extract<ClosedWorkspaceTab, { kind: "session" }>; session: SessionSummary }
  | { kind: "task"; entry: Extract<ClosedWorkspaceTab, { kind: "task" }> };

export function workspaceTabOrder(view: WorkspaceView): string[] {
  return renderedTabOrder(view.tab_order, [...view.tabs.map(sessionKey), ...view.task_tabs.map(workspaceTabKey)], view.pinned_tab_keys);
}

/** Resolve history against the current workspace, in most recently closed order. */
export function reopenableTabs(
  view: Pick<WorkspaceView, "tabs" | "task_tabs" | "sessions" | "task_references">,
  history: readonly ClosedWorkspaceTab[],
): ReopenableTab[] {
  if (!history.length) return [];
  const open = new Set([...view.tabs.map(sessionKey), ...view.task_tabs.map(workspaceTabKey)]);
  const sessions = new Map(view.sessions.map((session) => [sessionKey(session), session]));
  const tasks = new Set(view.task_references.map((ref) => workspaceTabKey({ kind: "task", ...ref })));
  const choices: ReopenableTab[] = [];
  for (const entry of history) {
    if (open.has(entry.tab_key)) continue;
    if (entry.kind === "session") {
      const session = sessions.get(entry.tab_key);
      if (session && !sessionHasEnded(session)) {
        choices.push({ kind: "session", entry, session });
      }
    } else if (tasks.has(entry.tab_key)) {
      choices.push({ kind: "task", entry });
    }
  }
  return choices;
}

/** A specific choice may have gone stale. Only untargeted undo can skip to another tab. */
export function nextClosedTab(
  view: WorkspaceView, history: readonly ClosedWorkspaceTab[], tab_key?: string,
): ReopenableTab | null {
  const choices = reopenableTabs(view, history);
  return choices.find(({ entry }) => tab_key === undefined || entry.tab_key === tab_key) ?? null;
}

export function setWorkspaceTabPinned(view: WorkspaceView, key: string, pinned: boolean): WorkspaceView {
  const order = workspaceTabOrder(view);
  if (!order.includes(key) || view.pinned_tab_keys.includes(key) === pinned) return view;
  const pinned_tab_keys = pinned ? [...view.pinned_tab_keys, key] : view.pinned_tab_keys.filter((item) => item !== key);
  return { ...view, pinned_tab_keys, tab_order: renderedTabOrder(order, order, pinned_tab_keys) };
}

/** Keep a surviving selection, then prefer the menu tab or the nearest neighbor. */
export function closeWorkspaceTabs(
  view: WorkspaceView, keys: readonly string[], anchor_key?: string,
  history: readonly ClosedWorkspaceTab[] = [],
): WorkspaceView {
  const removed = new Set(keys);
  const order = workspaceTabOrder(view);
  const tab_order = order.filter((key) => !removed.has(key));
  if (order.length === tab_order.length) return view;

  let active_tab_key = view.active_tab_key;
  if (active_tab_key !== null && removed.has(active_tab_key)) {
    const index = order.indexOf(active_tab_key);
    active_tab_key = anchor_key && tab_order.includes(anchor_key)
      ? anchor_key
      : order.slice(index + 1).find((key) => !removed.has(key)) ?? tab_order[tab_order.length - 1] ?? null;
  }
  return {
    ...view,
    tabs: view.tabs.filter((tab) => !removed.has(sessionKey(tab))),
    task_tabs: view.task_tabs.filter((tab) => !removed.has(workspaceTabKey(tab))),
    pinned_tab_keys: view.pinned_tab_keys.filter((key) => !removed.has(key)),
    attached_tabs: view.attached_tabs.filter((tab) => !removed.has(workspaceTabKey(tab))),
    closed_tabs: historyAfterClose(view, order, history),
    tab_order,
    active_tab_key,
  };
}

export function captureClosedWorkspaceTab(
  view: WorkspaceView,
  tab_key: string,
  was_attached = false,
): ClosedWorkspaceTab | null {
  return captureClosedWorkspaceTabs(view, new Map([[tab_key, was_attached]]))[0] ?? null;
}

function tabNeighbors(order: readonly string[], index: number) {
  return { left_key: order[index - 1] ?? null, right_key: order[index + 1] ?? null, index };
}

/** Capture neighbors once, in strip order, regardless of the order of archive writes. */
export function captureClosedWorkspaceTabs(
  view: WorkspaceView, closed: ReadonlyMap<string, boolean>,
): ClosedWorkspaceTab[] {
  const order = workspaceTabOrder(view);
  const pinned = new Set(view.pinned_tab_keys);
  const tasks = new Map(view.task_tabs.map((tab) => [workspaceTabKey(tab), tab]));
  const entries: ClosedWorkspaceTab[] = [];
  order.forEach((tab_key, index) => {
    const was_attached = closed.get(tab_key);
    if (was_attached === undefined) return;
    const position = {
      ...tabNeighbors(order, index),
      ...(pinned.has(tab_key) && { pinned: true }),
    };
    const task = tasks.get(tab_key);
    if (task) {
      const { host_id, task_id } = task;
      entries.push({ kind: "task", tab_key, position, tab: { kind: "task", host_id, task_id } });
    } else {
      entries.push({ kind: "session", tab_key, position, was_attached });
    }
  });
  if (entries.length > 1) {
    const group_order = order.slice();
    for (const { position } of entries) position.group_order = group_order;
  }
  return entries;
}

export function rememberClosedWorkspaceTab(
  history: readonly ClosedWorkspaceTab[],
  entry: ClosedWorkspaceTab,
): ClosedWorkspaceTab[] {
  return [entry, ...history.filter((tab) => tab.tab_key !== entry.tab_key)].slice(0, MAX_CLOSED_WORKSPACE_TABS);
}

function restoredTabIndex(order: readonly string[], position: ClosedTabPosition): number {
  const left = position.left_key === null ? -1 : order.indexOf(position.left_key);
  if (left >= 0) return left + 1;
  const right = position.right_key === null ? -1 : order.indexOf(position.right_key);
  if (right >= 0) return right;
  // Both neighbors may still be closed. Find the closest surviving tab in
  // the original strip, preferring the left neighbor for equal distances.
  const { group_order, index } = position;
  if (group_order) {
    const current = new Map(order.map((key, i) => [key, i]));
    for (let distance = 2; index - distance >= 0 || index + distance < group_order.length; distance++) {
      const before = index >= distance ? current.get(group_order[index - distance]) : undefined;
      if (before !== undefined) return before + 1;
      const after = index + distance < group_order.length ? current.get(group_order[index + distance]) : undefined;
      if (after !== undefined) return after;
    }
  }
  return Math.min(position.index, order.length);
}

function historyAfterClose(
  view: WorkspaceView, order: readonly string[], entries: readonly ClosedWorkspaceTab[],
): readonly ClosedWorkspaceTab[] {
  if (!entries.length) return view.closed_tabs;
  const history = entries.reduce<readonly ClosedWorkspaceTab[]>(rememberClosedWorkspaceTab, view.closed_tabs);
  if (!view.closed_tabs.length) return history;

  // The new entries are still visible here. Put earlier closes back in undo
  // order on a copy, keeping any moves or pin changes made since they closed.
  const previous = reopenableTabs(view, history);
  if (!previous.length) return history;
  const group_order = order.slice();
  const pinned = new Set(view.pinned_tab_keys);
  let pinned_count = order.filter((key) => pinned.has(key)).length;
  for (const { entry } of previous) {
    const index = restoredTabIndex(group_order, entry.position);
    const slot = entry.position.pinned ? Math.min(index, pinned_count) : Math.max(index, pinned_count);
    group_order.splice(slot, 0, entry.tab_key);
    if (entry.position.pinned) pinned_count++;
  }
  // Both old and new entries need the same neighbors. For example, closing
  // B then C in A B C D must remember B as C's left neighbor even if B reopens first.
  const indices = new Map(group_order.map((key, index) => [key, index]));
  return history.map((entry) => {
    const index = indices.get(entry.tab_key);
    if (index === undefined) return entry;
    return { ...entry, position: { ...entry.position, ...tabNeighbors(group_order, index), group_order } };
  });
}

function insertWorkspaceTab(view: WorkspaceView, tab_key: string, position?: string | ClosedTabPosition) {
  const order = workspaceTabOrder(view);
  if (order.includes(tab_key)) {
    return { tab_order: order, pinned_tab_keys: view.pinned_tab_keys, closed_tabs: view.closed_tabs, inserted: false };
  }
  // Picking a row and undoing a close share placement, but only the caller
  // decides whether to attach. An explicit launch position takes priority.
  const previous = view.closed_tabs.find((entry) => entry.tab_key === tab_key);
  const closed_tabs = previous ? view.closed_tabs.filter((entry) => entry !== previous) : view.closed_tabs;
  if (previous && position === undefined) position = nextClosedTab(view, [previous])?.entry.position;
  let index = order.length;
  if (typeof position === "string") {
    const after = order.indexOf(position);
    if (after >= 0) index = after + 1;
  } else if (position) {
    index = restoredTabIndex(order, position);
  }
  const pinned_tab_keys = typeof position === "object" && position.pinned
    ? [...view.pinned_tab_keys, tab_key]
    : view.pinned_tab_keys;
  const next = [...order.slice(0, index), tab_key, ...order.slice(index)];
  return { tab_order: renderedTabOrder(next, next, pinned_tab_keys), pinned_tab_keys, closed_tabs, inserted: true };
}

/** Insert the tab and commit its selection together so autosave sees one change. */
export function openWorkspaceSessionTab(
  view: WorkspaceView,
  session: SessionSummary,
  position?: string | ClosedTabPosition,
  selection: "activate" | "preserve" = "activate",
): WorkspaceView {
  const identity = sessionKey(session);
  const { tab_order, pinned_tab_keys, closed_tabs, inserted } = insertWorkspaceTab(view, identity, position);
  let tabs = openTerminalTab(view.tabs, session);
  if (inserted) {
    // Keep the shell list aligned with the strip after intervening moves.
    const by_key = new Map(tabs.map((tab) => [sessionKey(tab), tab]));
    tabs = tab_order.flatMap((key) => {
      const tab = by_key.get(key);
      return tab ? [tab] : [];
    });
  }
  const active_tab_key = selection === "preserve" ? view.active_tab_key ?? identity : identity;
  return { ...view, tabs, tab_order, pinned_tab_keys, closed_tabs, active_tab_key };
}

export function openWorkspaceTaskTab(view: WorkspaceView, tab: TaskTab, position?: ClosedTabPosition): WorkspaceView {
  const identity = workspaceTabKey(tab);
  const { tab_order, pinned_tab_keys, closed_tabs, inserted } = insertWorkspaceTab(view, identity, position);
  if (tab_order === view.tab_order && view.active_tab_key === identity) return view;
  const task_tabs = inserted ? [...view.task_tabs, tab] : view.task_tabs;
  return { ...view, task_tabs, tab_order, pinned_tab_keys, closed_tabs, active_tab_key: identity };
}
