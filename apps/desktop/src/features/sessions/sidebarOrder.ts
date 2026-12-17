import { useCallback, useEffect, useRef, useState } from "react";
import { readPreference, savePreference } from "../../lib/displayPreferences";
import type { SessionSummary } from "../../lib/types";
import { sessionKey, targetKey } from "../targets/targets";
import { isStableHostKey } from "./collapsedHosts";
import type { SidebarGroup } from "./sidebarSessions";

const preference = "ctmux.desktop.sidebar_order";
// The "hosts" list contains target keys. Each target key names a list of session IDs.
type SidebarOrder = Readonly<Record<string, readonly string[] | undefined>>;

function persistentOrder(value: unknown): SidebarOrder {
  const order: Record<string, string[]> = {};
  if (!value || typeof value !== "object" || Array.isArray(value)) return order;
  for (const [list, keys] of Object.entries(value)) {
    if (!Array.isArray(keys) || (list !== "hosts" && !isStableHostKey(list))) continue;
    const valid = keys.filter((key): key is string =>
      list === "hosts" ? isStableHostKey(key) : typeof key === "string" && key.length > 0);
    if (valid.length) order[list] = [...new Set(valid)];
  }
  return order;
}

function readOrder(): SidebarOrder {
  try {
    return persistentOrder(JSON.parse(readPreference(preference) ?? "{}"));
  } catch {
    return {};
  }
}

// New siblings follow the remembered ones in their original relative order.
function ordered<T>(rows: T[], keys: readonly string[] | undefined, key: (row: T) => string) {
  if (!keys?.length || rows.length < 2) return rows;
  const remaining = new Map(rows.map((row) => [key(row), row]));
  const result: T[] = [];
  for (const id of keys) {
    const row = remaining.get(id);
    if (row !== undefined) {
      result.push(row);
      remaining.delete(id);
    }
  }
  return result.concat([...remaining.values()]);
}

export function orderedSidebarGroups(groups: SidebarGroup[], order: SidebarOrder): SidebarGroup[] {
  return ordered(groups, order.hosts, (group) => targetKey(group.target)).map((group) => {
    const sessions = ordered(group.sessions, order[targetKey(group.target)], (session) => session.session_id);
    return sessions === group.sessions ? group : { ...group, sessions };
  });
}

export function useSidebarOrder() {
  const [order, setOrder] = useState(readOrder);
  const saved = useRef(order);
  useEffect(() => {
    if (saved.current === order) return;
    saved.current = order;
    savePreference(preference, JSON.stringify(persistentOrder(order)));
  }, [order]);

  const move = useCallback((
    host_key: string | null, keys: readonly string[], from: string, to: string, placement: "before" | "after",
  ) => {
    if (from === to || !keys.includes(from) || !keys.includes(to)) return;
    const list = host_key ?? "hosts";
    setOrder((current) => {
      const previous = current[list] ?? [];
      const siblings = ordered([...keys], previous, (key) => key);
      const moved = siblings.filter((key) => key !== from);
      moved.splice(moved.indexOf(to) + (placement === "after" ? 1 : 0), 0, from);
      if (moved.every((key, i) => key === siblings[i])) return current;

      // Keep slots for temporarily unavailable hosts or sessions as discovery catches up.
      const visible = new Set(keys);
      let index = 0;
      const next = previous.map((key) => visible.has(key) ? moved[index++] : key);
      return { ...current, [list]: next.concat(moved.slice(index)) };
    });
  }, []);

  const insertAfter = useCallback((
    sessions: readonly SessionSummary[], created: SessionSummary, source_key: string,
  ) => {
    const host = targetKey(created.target);
    const siblings = sessions.filter((session) => targetKey(session.target) === host);
    const source = siblings.find((session) => sessionKey(session) === source_key);
    if (!source || source.session_id === created.session_id) return;

    setOrder((current) => {
      // Keep unavailable rows in their saved order, then include unplaced siblings in workspace order.
      const ids = new Set(current[host]);
      for (const sibling of siblings) ids.add(sibling.session_id);
      ids.delete(created.session_id);
      const next = [...ids];
      next.splice(next.indexOf(source.session_id) + 1, 0, created.session_id);
      return { ...current, [host]: next };
    });
  }, []);

  return { order, move, insertAfter };
}
