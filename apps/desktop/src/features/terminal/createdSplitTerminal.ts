import type { SessionView, ViewLayout } from "../../lib/types";

/** A split returns the shared view, which may already include another client's changes. */
export function createdSplitTerminal(
  before: SessionView,
  after: SessionView,
  terminal_id: string,
  axis: "horizontal" | "vertical",
): string | undefined {
  if (after.session_id !== before.session_id || after.view_id !== before.view_id ||
      after.zoomed_terminal_id !== null || BigInt(after.revision) !== BigInt(before.revision) + 1n) return;

  const added = new Set(after.panes.map((pane) => pane.terminal_id));
  if (added.size !== before.panes.length + 1 || added.size !== after.panes.length ||
      !before.panes.some((pane) => pane.terminal_id === terminal_id)) return;
  for (const pane of before.panes) {
    if (!added.delete(pane.terminal_id)) return;
  }
  const [created] = added;
  if (!after.terminals.some((terminal) => terminal.terminal_id === created)) return;

  // The daemon replaces the original leaf with [original, new] at the requested axis.
  function matches(layout: ViewLayout): boolean {
    if (layout.kind === "layers") return !!layout.tiled && matches(layout.tiled);
    if (layout.kind === "terminal") return false;
    const [first, second] = layout.children;
    if (layout.axis === axis && layout.children.length === 2 &&
        first.kind === "terminal" && first.terminal_id === terminal_id &&
        second.kind === "terminal" && second.terminal_id === created) return true;
    return layout.children.some(matches);
  }

  return matches(after.layout) ? created : undefined;
}
