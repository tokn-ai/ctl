import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { rowViewport } from "./sessionListNavigation";

interface Options {
  query: string;
  selected_key: string | null;
  active_row: RefObject<HTMLDivElement | null>;
}

type Direction = "above" | "below";

function rowPosition(list: HTMLElement, row: HTMLElement | null) {
  if (!row) return null;
  const { bounds, box, start } = rowViewport(list, row);
  if (!bounds.height || !box.height) return null;
  if (box.bottom <= start) return "above";
  if (box.top >= bounds.bottom) return "below";
  return box.top >= start && box.bottom <= bounds.bottom ? "visible" : "partial";
}

function focusedRow(list: HTMLElement) {
  const target = document.activeElement;
  return target && list.contains(target) ? target.closest<HTMLElement>(".session-row, .host-group-header") : null;
}

/** Scroll just the list. A hidden viewport needs another attempt when shown. */
function revealRow(list: HTMLElement, row: HTMLElement | null) {
  if (!row) return true;
  const { bounds, box, start } = rowViewport(list, row);
  if (!bounds.height) return false;
  const { top, bottom, height } = box;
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
  const [offscreen, setOffscreen] = useState<Direction | null>(null);
  const direction = useRef<Direction | null>(null);
  const visible_rows = useRef<{ active: HTMLElement | null; focused: HTMLElement | null }>({ active: null, focused: null });
  const trackVisibility = useCallback(() => {
    const viewport = list.current;
    if (!viewport) return;
    const active = active_row.current;
    const focused = focusedRow(viewport);
    const position = rowPosition(viewport, active);
    const focus_position = focused === active ? position : rowPosition(viewport, focused);
    visible_rows.current = {
      active: position === "visible" ? active : null,
      focused: focus_position === "visible" ? focused : null,
    };
    const next = position === "above" || position === "below" ? position : null;
    if (direction.current !== next) {
      direction.current = next;
      setOffscreen(next);
    }
  }, [active_row]);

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
    } else return;
    trackVisibility();
  });

  useLayoutEffect(() => {
    const viewport = list.current!;
    viewport.addEventListener("scroll", trackVisibility, { passive: true });
    viewport.addEventListener("focusin", trackVisibility);
    let visible = viewport.getBoundingClientRect().height > 0;
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => {
      const was_visible = visible;
      visible = viewport.getBoundingClientRect().height > 0;
      if (visible && (pending_reveal.current || (!was_visible && !saved_scroll.current))) {
        pending_reveal.current = !revealRow(viewport, active_row.current);
      } else if (visible && was_visible) {
        // A narrower list can wrap host details onto another line. Keep the
        // previously visible keyboard target first, then the selection.
        const { focused, active } = visible_rows.current;
        if (focused && focusedRow(viewport) === focused) revealRow(viewport, focused);
        else if (active && active === active_row.current) revealRow(viewport, active);
      }
      trackVisibility();
    });
    observer?.observe(viewport);
    return () => {
      viewport.removeEventListener("scroll", trackVisibility);
      viewport.removeEventListener("focusin", trackVisibility);
      observer?.disconnect();
    };
  }, [active_row, trackVisibility]);

  const revealControl = useCallback((control: HTMLElement) => {
    if (!list.current) return;
    revealRow(list.current, control.closest(".session-row, .host-group-header"));
    trackVisibility();
  }, [trackVisibility]);

  return { list, offscreen, rememberRow, rememberVisibleRow, rememberScroll, revealControl, trackVisibility };
}
