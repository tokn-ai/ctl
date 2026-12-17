import { useState, type KeyboardEvent } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { useSidebarOrder } from "../../features/sessions/sidebarOrder";
import type { SidebarGroup } from "../../features/sessions/sidebarSessions";
import { sessionKey, targetKey, targetKeyFromSessionKey } from "../../features/targets/targets";
import type { MenuAction } from "../ui/ActionMenu";
import { useReorderDrag, type ReorderDrag, type ReorderPlacement } from "../ui/useReorderDrag";

type Groups = readonly (SidebarGroup & { host_name: string })[];
type Move = ReturnType<typeof useSidebarOrder>["move"];

export interface SidebarMoves {
  up?: () => void;
  down?: () => void;
}

export interface SidebarOrderRow {
  moves?: SidebarMoves;
  attributes: {
    "data-order-key"?: string;
    "data-dragging"?: boolean;
    "data-drop-placement"?: ReorderPlacement["side"];
  };
}

export const move_shortcuts = "Shift+F10 Shift+ArrowUp Shift+ArrowDown";

export function moveWithKeys(event: KeyboardEvent, moves?: SidebarMoves) {
  if (!moves || !event.shiftKey || event.altKey || event.metaKey || event.ctrlKey || event.defaultPrevented ||
    event.nativeEvent.isComposing || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.key === "ArrowUp") moves.up?.();
  else moves.down?.();
}

export function moveActions(t: ReturnType<typeof useLocale>["t"], moves?: SidebarMoves): MenuAction[] {
  if (!moves) return [];
  return [
    { icon: "chevron_up", title: t("sidebar.move_up"), shortcut_label: "Shift+↑", separator: true,
      disabled: !moves.up, run: () => moves.up?.() },
    { icon: "chevron_down", title: t("sidebar.move_down"), shortcut_label: "Shift+↓",
      disabled: !moves.down, run: () => moves.down?.() },
  ];
}

function source(target: Element) {
  const trigger = target.closest<HTMLElement>(".host-group-toggle, .host-group-label, .session-select");
  const row = trigger?.closest<HTMLElement>(".session-row, .host-group");
  const key = row?.dataset.orderKey;
  return key && trigger ? { trigger, key } : null;
}

function placement({ trigger, y }: ReorderDrag): ReorderPlacement | null {
  const row = trigger.closest<HTMLElement>(".session-row, .host-group");
  if (!row?.parentElement) return null;
  // Compare whole sections for host moves. A session must stay below its
  // own sticky header and inside its host, even while scrolling at an edge.
  const parent = row.parentElement;
  if (row.matches(".session-row")) {
    const heading = parent.parentElement?.querySelector(".host-group-header");
    if (heading && y < heading.getBoundingClientRect().bottom) return null;
  }
  let last: HTMLElement | undefined;
  for (const child of parent.children) {
    if (!(child instanceof HTMLElement) || !child.dataset.orderKey) continue;
    const bounds = child.getBoundingClientRect();
    if (!last && y < bounds.top) return null;
    last = child;
    if (y > bounds.bottom) continue;
    if (child === row) return null;
    const before = y < (bounds.top + bounds.bottom) / 2;
    if ((before ? child.previousElementSibling : child.nextElementSibling) === row) return null;
    return { anchor_key: child.dataset.orderKey, side: before ? "before" : "after" };
  }
  // The blank area below the last host is also a valid end position.
  return row.matches(".host-group") && last && last !== row
    ? { anchor_key: last.dataset.orderKey!, side: "after" } : null;
}

export function useSidebarReorder(groups: Groups, move: Move, filtering: boolean) {
  const { t } = useLocale();
  const [moved, setMoved] = useState<{ focus_key?: string; announcement: string }>();

  function commit(key: string, destination: ReorderPlacement | -1 | 1) {
    if (filtering) return;
    const host_key = targetKeyFromSessionKey(key);
    const siblings = host_key === null
      ? groups.map(({ target, host_name }) => ({ key: targetKey(target), id: targetKey(target), name: host_name }))
      : groups.find(({ target }) => targetKey(target) === host_key)?.sessions
        .map((row) => ({ key: sessionKey(row), id: row.session_id, name: row.name }));
    if (!siblings) return;
    const from = siblings.findIndex((item) => item.key === key);
    const step = typeof destination === "number";
    const to = step ? from + destination : siblings.findIndex((item) => item.key === destination.anchor_key);
    if (from < 0 || !siblings[to] || from === to) return;
    const side = step ? destination < 0 ? "before" : "after" : destination.side;
    const index = to + Number(side === "after") - Number(from < to);
    if (index === from) return;
    move(host_key, siblings.map((item) => item.id), siblings[from].id, siblings[to].id, side);
    setMoved({
      focus_key: step ? key : undefined,
      announcement: t("sidebar.moved_position", { name: siblings[from].name, position: index + 1, total: siblings.length }),
    });
  }

  const { handlers, preview } = useReorderDrag({
    axis: "vertical", source, placement, on_drop: filtering ? undefined : commit,
  });

  function row(key: string, index: number, count: number): SidebarOrderRow {
    const moves = filtering || count < 2 ? undefined : {
      up: index > 0 ? () => commit(key, -1) : undefined,
      down: index + 1 < count ? () => commit(key, 1) : undefined,
    };
    return {
      moves,
      attributes: {
        "data-order-key": moves ? key : undefined,
        "data-dragging": preview?.key === key || undefined,
        "data-drop-placement": preview?.placement?.anchor_key === key ? preview.placement.side : undefined,
      },
    };
  }

  return { row, handlers, moved, dragging: !!preview };
}
