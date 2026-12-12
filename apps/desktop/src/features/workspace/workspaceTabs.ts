import type { SessionSummary, TaskTab } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { openTerminalTab, renderedTabOrder } from "../tabs/tabState";
import { workspaceTabKey, type WorkspaceView } from "./workspaceModel";

const MAX_CLOSED_WORKSPACE_TABS = 20;

export interface ClosedTabPosition {
  left_key: string | null;
  right_key: string | null;
  index: number;
}

export type ClosedWorkspaceTab = {
  tab_key: string;
  position: ClosedTabPosition;
} & (
  | { kind: "session"; was_attached: boolean }
  | { kind: "task"; tab: TaskTab }
);

function workspaceTabOrder(view: WorkspaceView): string[] {
  return renderedTabOrder(view.tab_order, [...view.tabs.map(sessionKey), ...view.task_tabs.map(workspaceTabKey)]);
}

export function captureClosedWorkspaceTab(
  view: WorkspaceView,
  tab_key: string,
  was_attached = false,
): ClosedWorkspaceTab | null {
  const order = workspaceTabOrder(view);
  const index = order.indexOf(tab_key);
  if (index < 0) return null;
  const position = { left_key: order[index - 1] ?? null, right_key: order[index + 1] ?? null, index };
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

function insertWorkspaceTabKey(order: string[], tab_key: string, position?: string | ClosedTabPosition): string[] {
  if (order.includes(tab_key)) return order;
  let index = order.length;
  if (typeof position === "string") {
    const after = order.indexOf(position);
    if (after >= 0) index = after + 1;
  } else if (position) {
    index = restoredTabIndex(order, position);
  }
  return [...order.slice(0, index), tab_key, ...order.slice(index)];
}

/** Open and select a session without separating its terminal and workspace order. */
export function openWorkspaceSessionTab(
  view: WorkspaceView,
  session: SessionSummary,
  position?: string | ClosedTabPosition,
): WorkspaceView {
  const identity = sessionKey(session);
  const order = workspaceTabOrder(view);
  const tab_order = insertWorkspaceTabKey(order, identity, position);
  let tabs = openTerminalTab(view.tabs, session, typeof position === "string" ? position : undefined);
  if (position && typeof position !== "string" && tab_order !== order) {
    // Close selects a neighbor from the shell list. Match that list to the
    // visible strip when reopening a shell after intervening tab moves.
    const by_key = new Map(tabs.map((tab) => [sessionKey(tab), tab]));
    tabs = tab_order.flatMap((key) => {
      const tab = by_key.get(key);
      return tab ? [tab] : [];
    });
  }
  return { ...view, tabs, tab_order, active_tab_key: identity };
}

export function openWorkspaceTaskTab(view: WorkspaceView, tab: TaskTab, position?: ClosedTabPosition): WorkspaceView {
  const identity = workspaceTabKey(tab);
  const order = workspaceTabOrder(view);
  const tab_order = insertWorkspaceTabKey(order, identity, position);
  if (tab_order === view.tab_order && view.active_tab_key === identity) return view;
  const task_tabs = tab_order === order ? view.task_tabs : [...view.task_tabs, tab];
  return { ...view, task_tabs, tab_order, active_tab_key: identity };
}
