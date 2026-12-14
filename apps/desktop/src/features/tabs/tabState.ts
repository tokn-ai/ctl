import type { SessionSummary, TerminalSize } from "../../lib/types";
import { sessionKey } from "../targets/targets";

export interface TabPlacement {
  anchor_key: string;
  side: "before" | "after";
}

export type TabCloseScope = "others" | "right";

/** Scope a group close to the tab that opened the menu, in visible strip order. */
export function tabCloseTargets(
  order: readonly string[],
  anchor_key: string,
  pinned_keys: readonly string[],
  scope: TabCloseScope,
): string[] {
  const anchor = order.indexOf(anchor_key);
  if (anchor < 0) return [];
  const pinned = new Set(pinned_keys);
  return order.filter((key, index) =>
    key !== anchor_key && !pinned.has(key) && (scope === "others" || index > anchor));
}

/** Match the strip's order for open shell and task keys, including unindexed tabs. */
export function renderedTabOrder(
  order: string[],
  open_keys: readonly string[],
  pinned_keys: readonly string[] = [],
): string[] {
  const unplaced = new Set(open_keys);
  let visible = [...order.filter((key) => unplaced.delete(key)), ...unplaced];
  if (pinned_keys.length > 0) {
    const pinned = new Set(pinned_keys);
    visible = [...visible.filter((key) => pinned.has(key)), ...visible.filter((key) => !pinned.has(key))];
  }
  return visible.length === order.length && visible.every((key, index) => key === order[index])
    ? order
    : visible;
}

export function adjacentTabKey(
  order: readonly string[],
  current: string | null,
  direction: -1 | 1,
  eligible?: ReadonlySet<string>,
): string | null {
  if (!order.length || eligible?.size === 0) return null;
  let index = current === null ? -1 : order.indexOf(current);
  if (index < 0 && direction < 0) index = 0;
  // Walk the visible order once. Output arrival order need not match tab order.
  for (let i = 0; i < order.length; i++) {
    index = (index + direction + order.length) % order.length;
    const key = order[index];
    if (!eligible || eligible.has(key)) return key;
  }
  return null;
}

export function tabMovePlacement(
  order: readonly string[],
  tab_key: string,
  direction: -1 | 1,
  pinned_keys: readonly string[] = [],
): TabPlacement | null {
  const index = order.indexOf(tab_key);
  const anchor_key = order[index + direction];
  if (index < 0 || anchor_key === undefined) return null;
  if (pinned_keys.includes(tab_key) !== pinned_keys.includes(anchor_key)) return null;
  return { anchor_key, side: direction === -1 ? "before" : "after" };
}

export function reorderTab(
  order: string[],
  tab_key: string,
  placement: TabPlacement,
  pinned_keys: readonly string[] = [],
): string[] {
  const source = order.indexOf(tab_key);
  const anchor = order.indexOf(placement.anchor_key);
  if (source < 0 || anchor < 0 || source === anchor) return order;
  if (pinned_keys.includes(tab_key) !== pinned_keys.includes(placement.anchor_key)) return order;

  // Removing the source shifts anchors that originally appeared after it.
  const destination = anchor + (placement.side === "after" ? 1 : 0) - (source < anchor ? 1 : 0);
  if (destination === source) return order;

  const result = [...order];
  result.splice(source, 1);
  result.splice(destination, 0, tab_key);
  return result;
}

export function openTerminalTab(
  tabs: readonly SessionSummary[],
  session: SessionSummary,
  after_tab_key?: string,
): SessionSummary[] {
  const existingIndex = tabs.findIndex(
    (tab) => sessionKey(tab) === sessionKey(session),
  );
  if (existingIndex === -1) {
    const afterIndex = tabs.findIndex((tab) => sessionKey(tab) === after_tab_key);
    const insertionIndex = afterIndex < 0 ? tabs.length : afterIndex + 1;
    return [...tabs.slice(0, insertionIndex), session, ...tabs.slice(insertionIndex)];
  }
  if (tabs[existingIndex] === session) {
    return [...tabs];
  }

  const updated = [...tabs];
  updated[existingIndex] = session;
  return updated;
}

export function syncTabTerminalSize(
  tabs: readonly SessionSummary[],
  identity: string,
  terminalSize: TerminalSize,
): SessionSummary[] {
  return tabs.map((tab) =>
    sessionKey(tab) === identity
      ? { ...tab, terminal_size: terminalSize }
      : tab,
  );
}

export function reconcileTerminalTabs(
  tabs: readonly SessionSummary[],
  listedSessions: readonly SessionSummary[],
  preservedSessionKey: string | null,
): SessionSummary[] {
  const listedById = new Map(
    listedSessions.map((session) => [sessionKey(session), session]),
  );
  return tabs.flatMap((tab) => {
    const identity = sessionKey(tab);
    const listed = listedById.get(identity);
    if (listed) {
      return [listed];
    }
    return identity === preservedSessionKey ? [tab] : [];
  });
}
