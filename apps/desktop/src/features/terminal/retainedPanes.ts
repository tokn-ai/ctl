import type { SessionView, ViewLayout } from "../../lib/types";

function withoutPane(layout: ViewLayout, id: string): ViewLayout | null {
  if (layout.kind === "layers") {
    const tiled = layout.tiled && withoutPane(layout.tiled, id);
    const detached = layout.detached.filter((member) => member !== id);
    const floating = layout.floating.filter((pane) => pane.terminal_id !== id);
    return floating.length || detached.length ? { kind: "layers", tiled, floating, detached } : tiled;
  }
  if (layout.kind === "terminal") return layout.terminal_id === id ? null : layout;
  const branches = layout.children.map((child) => withoutPane(child, id));
  const children = branches.filter((child) => child !== null);
  if (children.length < 2) return children[0] ?? null;
  const weights = layout.weights?.filter((_, index) => branches[index] !== null);
  return { ...layout, children, weights };
}

/**
 * Return a local layout only while there are final screens left to read.
 * Keep their original grid sizes and renderer IDs. Only the daemon's view
 * should be reported to the workspace or used to mutate a layout.
 */
export function retainedPanes(display: SessionView | null, live: SessionView | null, dismissed?: string) {
  if (!display || (live && (display.session_id !== live.session_id || display.view_id !== live.view_id))) return null;
  const live_ids = new Set(live?.terminals.map((terminal) => terminal.terminal_id));
  const remaining = display.terminals.filter((item) => item.terminal_id !== dismissed);
  // An unplaced member has no final renderer or dismissal control.
  const ended_ids = new Set(display.panes.map((pane) => pane.terminal_id)
    .filter((id) => id !== dismissed && !live_ids.has(id)));
  if (!ended_ids.size) return null;
  const layout = dismissed ? withoutPane(display.layout, dismissed) : display.layout;
  if (!layout) return null;
  const panes = dismissed ? display.panes.filter((pane) => pane.terminal_id !== dismissed) : display.panes;
  const view: SessionView = {
    ...display, revision: live?.revision ?? display.revision,
    // A shared zoom must not hide the only way to dismiss an exited pane.
    zoomed_terminal_id: null, layout, terminals: remaining,
    panes: panes.length === 1 ? [{ ...panes[0], left: 0, top: 0 }] : panes,
  };
  return { view, ended_ids };
}
