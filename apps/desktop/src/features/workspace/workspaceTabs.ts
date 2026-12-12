import type { SessionSummary, TaskTab } from "../../lib/types";
import { sessionHasEnded } from "../sessions/sessionObservation";
import { sessionKey } from "../targets/targets";
import { openTerminalTab, renderedTabOrder } from "../tabs/tabState";
import { workspaceTabKey, type WorkspaceView } from "./workspaceModel";

const MAX_CLOSED_WORKSPACE_TABS = 20;

export interface WorkspaceTabSummary {
  tab_key: string;
  kind: "local" | "ssh" | "task";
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

/** Select the nearest surviving tab on the right, then the left, even for a host-wide close. */
export function closeWorkspaceTabs(view: WorkspaceView, keys: readonly string[]): WorkspaceView {
  const removed = new Set(keys);
  const order = workspaceTabOrder(view);
  const tab_order = order.filter((key) => !removed.has(key));
  if (order.length === tab_order.length) return view;

  let active_tab_key = view.active_tab_key;
  if (active_tab_key !== null && removed.has(active_tab_key)) {
    const index = order.indexOf(active_tab_key);
    active_tab_key = order.slice(index + 1).find((key) => !removed.has(key)) ?? tab_order[tab_order.length - 1] ?? null;
  }
  return {
    ...view,
    tabs: view.tabs.filter((tab) => !removed.has(sessionKey(tab))),
    task_tabs: view.task_tabs.filter((tab) => !removed.has(workspaceTabKey(tab))),
    pinned_tab_keys: view.pinned_tab_keys.filter((key) => !removed.has(key)),
    tab_order,
    active_tab_key,
  };
}

export function captureClosedWorkspaceTab(
  view: WorkspaceView,
  tab_key: string,
  was_attached = false,
): ClosedWorkspaceTab | null {
  const order = workspaceTabOrder(view);
  const index = order.indexOf(tab_key);
  if (index < 0) return null;
  const position = {
    left_key: order[index - 1] ?? null, right_key: order[index + 1] ?? null, index,
    ...(view.pinned_tab_keys.includes(tab_key) && { pinned: true }),
  };
  const task = view.task_tabs.find((tab) => workspaceTabKey(tab) === tab_key);
  if (task) {
    const { host_id, task_id } = task;
    return { kind: "task", tab_key, position, tab: { kind: "task", host_id, task_id } };
  }
  return { kind: "session", tab_key, position, was_attached };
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
  return Math.min(position.index, order.length);
}

function insertWorkspaceTab(view: WorkspaceView, tab_key: string, position?: string | ClosedTabPosition) {
  const order = workspaceTabOrder(view);
  if (order.includes(tab_key)) return { tab_order: order, pinned_tab_keys: view.pinned_tab_keys, inserted: false };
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
  return { tab_order: renderedTabOrder(next, next, pinned_tab_keys), pinned_tab_keys, inserted: true };
}

/** Open and select a session without separating its terminal and workspace order. */
export function openWorkspaceSessionTab(
  view: WorkspaceView,
  session: SessionSummary,
  position?: string | ClosedTabPosition,
): WorkspaceView {
  const identity = sessionKey(session);
  const { tab_order, pinned_tab_keys, inserted } = insertWorkspaceTab(view, identity, position);
  let tabs = openTerminalTab(view.tabs, session, typeof position === "string" ? position : undefined);
  if (position && inserted) {
    // Keep the shell list aligned with the strip after intervening moves.
    const by_key = new Map(tabs.map((tab) => [sessionKey(tab), tab]));
    tabs = tab_order.flatMap((key) => {
      const tab = by_key.get(key);
      return tab ? [tab] : [];
    });
  }
  return { ...view, tabs, tab_order, pinned_tab_keys, active_tab_key: identity };
}

export function openWorkspaceTaskTab(view: WorkspaceView, tab: TaskTab, position?: ClosedTabPosition): WorkspaceView {
  const identity = workspaceTabKey(tab);
  const { tab_order, pinned_tab_keys, inserted } = insertWorkspaceTab(view, identity, position);
  if (tab_order === view.tab_order && view.active_tab_key === identity) return view;
  const task_tabs = inserted ? [...view.task_tabs, tab] : view.task_tabs;
  return { ...view, task_tabs, tab_order, pinned_tab_keys, active_tab_key: identity };
}
