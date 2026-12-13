import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";

interface Options {
  query: string;
  selected_key: string | null;
  active_row: RefObject<HTMLDivElement | null>;
}

/** Scroll just the list. A hidden viewport needs another attempt when shown. */
function revealRow(list: HTMLElement, row: HTMLElement | null) {
  if (!row) return true;
  const bounds = list.getBoundingClientRect();
  if (!bounds.height) return false;
  const { top, bottom, height } = row.getBoundingClientRect();
  const heading = row.closest(".session-group")?.firstElementChild;
  const inset = heading && heading !== row ? heading.getBoundingClientRect().height : 0;
  const start = bounds.top + (height + inset <= bounds.height ? inset : 0);
  if (top < start || height > bounds.height) {
    list.scrollTop += Math.floor(top - start);
  } else if (bottom > bounds.bottom) {
    list.scrollTop += Math.ceil(bottom - bounds.bottom);
  }
  return true;
}

/** Preserve the browsing position across layout changes. Selection changes
 * can still request a reveal while the sidebar is hidden. */
export function useSessionListScroll({ selected_key, active_row, query }: Options) {
  const list = useRef<HTMLDivElement>(null);
  const anchor = useRef<{ row: HTMLElement; top: number } | null>(null);
  const saved_scroll = useRef<{ top: number; key: string | null } | null>(null);
  const pending_reveal = useRef(false);
  const previous = useRef<{ row: HTMLElement | null; key: string | null; query: string } | null>(null);

  function rememberRow(row: HTMLElement) {
    anchor.current = { row, top: row.getBoundingClientRect().top };
  }

  function rememberVisibleRow() {
    const viewport = list.current!;
    const bounds = viewport.getBoundingClientRect();
    // Keep a visible selection in view. When browsing elsewhere, keep the
    // first visible row in place instead of jumping back to the selection.
    const visible = (row: HTMLElement) => {
      const { top, bottom, height } = row.getBoundingClientRect();
      if (!height || top < bounds.top || bottom > bounds.bottom) return false;
      const heading = row.closest(".session-group")?.firstElementChild;
      return !heading || heading === row || heading.getBoundingClientRect().bottom <= top;
    };
    const firstVisible = (selector: string) => Array.from(viewport.querySelectorAll<HTMLElement>(selector)).find(visible);
    const active = active_row.current;
    // A stretch of collapsed or empty hosts has no session rows to anchor.
    const row = active && visible(active) ? active
      : viewport.scrollTop > 0 && (firstVisible(".session-row") ?? firstVisible(".host-group-header"));
    if (row) rememberRow(row);
  }

  function rememberScroll(value: string) {
    if (value.trim() && !saved_scroll.current) {
      saved_scroll.current = { top: list.current?.scrollTop ?? 0, key: selected_key };
    }
  }

  // A row can appear after selection, or be replaced by a collapsed host.
  // Avoid measuring the list on ordinary clock, status and output updates.
  useLayoutEffect(() => {
    const viewport = list.current!;
    const row = active_row.current;
    const last = previous.current;
    const pinned = anchor.current;
    anchor.current = null;
    previous.current = { row, key: selected_key, query };
    if (last?.query !== query) pending_reveal.current = false;
    if (saved_scroll.current && !query.trim()) {
      const saved = saved_scroll.current;
      saved_scroll.current = null;
      if (saved.key === selected_key) viewport.scrollTop = saved.top;
      else pending_reveal.current = !revealRow(viewport, row);
    } else if (query.trim() && last?.query !== query) {
      viewport.scrollTop = 0;
    } else if (pinned && last?.key === selected_key && viewport.contains(pinned.row)) {
      // Disclosure can replace the active row without changing selection.
      // Keep the heading the user operated in place, even if it was sticky.
      viewport.scrollTop += pinned.row.getBoundingClientRect().top - pinned.top;
      pending_reveal.current = !revealRow(viewport, pinned.row);
    } else if (last?.key !== selected_key || last?.row !== row) {
      pending_reveal.current = !revealRow(viewport, row);
    }
  });

  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const viewport = list.current!;
    let visible = viewport.getBoundingClientRect().height > 0;
    const observer = new ResizeObserver(() => {
      const was_visible = visible;
      visible = viewport.getBoundingClientRect().height > 0;
      if (visible && (pending_reveal.current || (!was_visible && !saved_scroll.current))) {
        pending_reveal.current = !revealRow(viewport, active_row.current);
      }
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [active_row]);

  const revealControl = useCallback((control: HTMLElement) => {
    if (list.current) revealRow(list.current, control.closest(".session-row, .host-group-header"));
  }, []);

  return { list, rememberRow, rememberVisibleRow, rememberScroll, revealControl };
}
