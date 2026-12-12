import type { ViewLayout } from "../../lib/types";

export interface PaneRect {
  terminal_id: string;
  left: number;
  top: number;
  width: number;
  height: number;
  visible: boolean;
}

export interface ViewDivider {
  path: string;
  split_path: number[];
  boundary: number;
  vertical: boolean;
  left: number;
  top: number;
  length: number;
  before: number;
  after: number;
}

export function dividerPosition(divider: ViewDivider) {
  return Math.floor(divider.vertical ? divider.left : divider.top);
}

/** Move half the difference between the two subtrees, leaving other siblings alone. */
export function balancedDividerPosition(divider: ViewDivider): number | null {
  const difference = divider.after - divider.before;
  // An odd grid can have its spare cell on either side.
  if (Math.abs(difference) <= 1) return null;
  return dividerPosition(divider) + Math.ceil(difference / 2);
}

// Derive separators from server rectangles, including nested splits. The path
// identifies the exact split; geometry remains authoritative on the daemon.
export function viewDividers(layout: ViewLayout, panes: readonly PaneRect[]) {
  const dividers: ViewDivider[] = [];
  function visit(node: ViewLayout, split_path: number[]): Omit<PaneRect, "terminal_id" | "visible"> | undefined {
    if (node.kind === "terminal") return panes.find((pane) => pane.terminal_id === node.terminal_id && pane.visible);
    const children = node.children.map((child, index) => visit(child, [...split_path, index]));
    const visible = children.filter((rect) => rect !== undefined);
    if (!visible.length) return;
    const left = Math.min(...visible.map((rect) => rect.left));
    const top = Math.min(...visible.map((rect) => rect.top));
    const width = Math.max(...visible.map((rect) => rect.left + rect.width)) - left;
    const height = Math.max(...visible.map((rect) => rect.top + rect.height)) - top;
    if (node.kind === "split") {
      const vertical = node.axis === "horizontal";
      children.slice(1).forEach((next, index) => {
        const previous = children[index];
        if (!previous || !next) return;
        dividers.push({
          path: `root.${[...split_path, index].join(".")}`, split_path, boundary: index, vertical,
          left: vertical ? (previous.left + previous.width + next.left) / 2 : left,
          top: vertical ? top : (previous.top + previous.height + next.top) / 2,
          length: vertical ? height : width,
          before: vertical ? previous.width : previous.height,
          after: vertical ? next.width : next.height,
        });
      });
    }
    return { left, top, width, height };
  }
  visit(layout, []);
  return dividers;
}

export function adjacentPane(panes: readonly PaneRect[], terminal_id: string, direction: string): string | undefined {
  const origin = panes.find((pane) => pane.terminal_id === terminal_id);
  if (!origin) return;
  const horizontal = direction === "left" || direction === "right";
  const forward = direction === "right" || direction === "down" ? 1 : -1;
  const x = origin.left + origin.width / 2;
  const y = origin.top + origin.height / 2;
  return panes.filter((pane) => pane.visible && pane.terminal_id !== terminal_id)
    .map((pane) => {
      const dx = pane.left + pane.width / 2 - x;
      const dy = pane.top + pane.height / 2 - y;
      return { id: pane.terminal_id, distance: (horizontal ? dx : dy) * forward, cross: Math.abs(horizontal ? dy : dx) };
    }).filter((candidate) => candidate.distance > 0.01)
    .sort((a, b) => a.cross - b.cross || a.distance - b.distance)[0]?.id;
}

export function swapPanes(layout: ViewLayout, first: string, second: string): ViewLayout {
  if (layout.kind === "terminal") return { ...layout, terminal_id: layout.terminal_id === first ? second : layout.terminal_id === second ? first : layout.terminal_id };
  return { ...layout, children: layout.children.map((child) => swapPanes(child, first, second)) };
}

/** Structure only: resizing weights must not invalidate an active drag. */
export function layoutTopology(layout: ViewLayout): string {
  const shape = (node: ViewLayout): unknown => node.kind === "terminal" ? node.terminal_id : [node.axis, ...node.children.map(shape)];
  return JSON.stringify(shape(layout));
}
