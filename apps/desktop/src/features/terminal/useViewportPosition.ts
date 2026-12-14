import { useLayoutEffect, useRef } from "react";

interface GridPosition {
  view_id?: string;
  left: number;
  top: number;
}

/** The outer grid is shared. Its pan is independent of each terminal's scrollback. */
export function useViewportPosition(
  viewport: HTMLElement | null, key: string, view_id: string | undefined, open_keys?: ReadonlySet<string>,
) {
  const positions = useRef(new Map<string, GridPosition>());
  const restored = useRef(false);
  useLayoutEffect(() => {
    if (!open_keys) return;
    for (const owner of positions.current.keys()) {
      if (!open_keys.has(owner)) positions.current.delete(owner);
    }
  }, [open_keys]);

  useLayoutEffect(() => {
    restored.current = false;
    if (!viewport || !key) return;
    const saved = positions.current.get(key);
    const same_grid = saved && saved.view_id === view_id;
    viewport.scrollLeft = same_grid ? saved.left : 0;
    viewport.scrollTop = same_grid ? saved.top : 0;
    restored.current = !!same_grid;
    if (!same_grid) positions.current.delete(key);

    // The next tab can shrink the grid before cleanup runs. Remember each
    // scroll while this tab owns it, without rerendering the compositor.
    const remember = () => {
      positions.current.set(key, { view_id, left: viewport.scrollLeft, top: viewport.scrollTop });
    };
    viewport.addEventListener("scroll", remember, { passive: true });
    return () => viewport.removeEventListener("scroll", remember);
  }, [viewport, key, view_id]);
  return restored;
}
