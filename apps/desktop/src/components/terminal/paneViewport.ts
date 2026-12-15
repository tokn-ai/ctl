import type { PaneRect } from "../../features/terminal/viewLayout";

// xterm rounds each screen to whole CSS pixels. Round its far edges on the
// shared grid too, so a fractional cell can't push the last pixel off canvas.
export function panePixelRect(pane: PaneRect, cell: { width: number; height: number }) {
  const width = Math.round(pane.width * cell.width);
  const height = Math.round(pane.height * cell.height);
  return {
    left: Math.round((pane.left + pane.width) * cell.width) - width,
    top: Math.round((pane.top + pane.height) * cell.height) - height,
    width, height,
  };
}

/** Watch the active pane, not the whole grid. Output need not be measured
 * on every write just to decide whether the local viewport can pan. */
export function observePaneClipping(viewport: HTMLElement, pane: HTMLElement, change: (clipped: boolean) => void) {
  if (typeof IntersectionObserver === "undefined") return;
  // Fractional cell widths can leave a rounding gap at the grid edge.
  const visible = 0.999;
  const observer = new IntersectionObserver((entries) => {
    const entry = entries[entries.length - 1];
    if (!entry) return;
    change(entry.intersectionRatio < visible && viewport.clientWidth > 0 && viewport.clientHeight > 0);
  }, { root: viewport, threshold: visible });
  observer.observe(pane);
  return () => observer.disconnect();
}

// Center an offscreen cell, stopping at the pane edge so a neighboring
// split doesn't take up space that could show the active command.
function revealOffset(start: number, size: number, available: number, edge?: number, extent?: number) {
  if (start >= 0 && start + size <= available) return 0;
  const center = start - Math.max(0, (available - size) / 2);
  if (edge === undefined || !extent || extent <= available) return center;
  return Math.max(edge, Math.min(center, edge + extent - available));
}

export function revealPaneRect(viewport: HTMLElement, target: DOMRect, pane?: DOMRect) {
  const frame = viewport.getBoundingClientRect();
  const dx = revealOffset(target.left - frame.left, target.width, viewport.clientWidth,
    pane && pane.left - frame.left, pane?.width);
  const dy = revealOffset(target.top - frame.top, target.height, viewport.clientHeight,
    pane && pane.top - frame.top, pane?.height);
  if (dx) viewport.scrollLeft += dx;
  if (dy) viewport.scrollTop += dy;
}

/** Reveal the entire split on axes where it fits. On a larger shared grid
 * prioritize the cursor cell, leaving an already visible cell in place. */
export function revealPaneOutput(viewport: HTMLElement, pane: HTMLElement, cursor: DOMRect | undefined) {
  const box = pane.getBoundingClientRect();
  if (!box.width || !box.height) {
    if (cursor) revealPaneRect(viewport, cursor);
    return;
  }
  const x = cursor && box.width > viewport.clientWidth ? cursor : box;
  const y = cursor && box.height > viewport.clientHeight ? cursor : box;
  revealPaneRect(viewport, new DOMRect(x.left, y.top, x.width, y.height), box);
}

// A click should keep the clicked cell visible, even on a shared grid larger
// than the local window. Only move an axis if the whole split fits on it.
function clickPan(start: number, size: number, available: number) {
  if (size > available) return 0;
  return Math.round(start < 0 ? start : Math.max(0, start + size - available));
}

function plainClick(event: MouseEvent) {
  return event.button === 0 && event.detail === 1 &&
    !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey;
}

/** xterm takes focus on mousedown, before we know whether this is a click,
 * a drag or the first press of a word selection. Only watch a pane switch. */
export function observePaneClicks(viewport: HTMLElement, can_reveal: () => boolean) {
  let cancel: (() => void) | undefined;
  const press = (down: MouseEvent) => {
    if (!plainClick(down) || !(down.target instanceof Element)) return;
    const container = down.target.closest(".terminal-container");
    const pane = container?.closest<HTMLElement>('.view-pane[data-active="false"]');
    if (!container || !pane || (viewport.scrollWidth <= viewport.clientWidth && viewport.scrollHeight <= viewport.clientHeight)) return;

    const controller = new AbortController();
    const options = { signal: controller.signal, capture: true };
    let timer: number | undefined;
    const stop = () => {
      controller.abort();
      window.clearTimeout(timer);
      cancel = undefined;
    };
    cancel = stop;
    const reveal = () => {
      stop();
      if (pane.dataset.active !== "true" || !container.contains(document.activeElement) ||
        pane.querySelector(".terminal-find-bar") || !can_reveal()) return;
      const frame = viewport.getBoundingClientRect();
      const box = pane.getBoundingClientRect();
      const dx = clickPan(box.left - frame.left, box.width, viewport.clientWidth);
      const dy = clickPan(box.top - frame.top, box.height, viewport.clientHeight);
      if (dx) viewport.scrollLeft += dx;
      if (dy) viewport.scrollTop += dy;
    };
    const move = (event: MouseEvent) => {
      if (Math.hypot(event.clientX - down.clientX, event.clientY - down.clientY) >= 4) stop();
    };
    window.addEventListener("mousemove", move, options);
    window.addEventListener("mousedown", stop, options);
    window.addEventListener("blur", stop, { signal: controller.signal });
    viewport.addEventListener("wheel", stop, { ...options, passive: true });
    viewport.addEventListener("scroll", stop, options);
    window.addEventListener("click", (event) => {
      window.removeEventListener("mousemove", move, true);
      if (!plainClick(event) || !(event.target instanceof Node) || !container.contains(event.target)) return stop();
      // A second press cancels the pan before the word under the mouse moves.
      timer = window.setTimeout(reveal, 400);
      // Resolve before the first keystroke, including shell history and paste.
      window.addEventListener("keydown", reveal, options);
    }, { ...options, once: true });
  };
  viewport.addEventListener("mousedown", press, true);
  return () => {
    cancel?.();
    viewport.removeEventListener("mousedown", press, true);
  };
}

// Measure in local viewport coordinates so opening the sidebar can move the
// entire viewport without being mistaken for a pan inside it.
function panOnShrink(before: number, after: number, start: number, end: number, cursor_start: number, cursor_end: number) {
  if (after >= before) return 0;
  if (end - start > after) {
    start = cursor_start;
    end = cursor_end;
  }
  // Ignore subpixel rounding at a grid edge and leave a manual pan alone.
  if (Math.round(start) < 0 || Math.round(end) > before) return 0;
  return Math.max(0, Math.round(end) - after);
}

export function observePaneResize(viewport: HTMLElement, pane: HTMLElement, cursorRect: () => DOMRect | undefined) {
  if (typeof ResizeObserver === "undefined") return;
  let width = viewport.clientWidth;
  let height = viewport.clientHeight;
  const observer = new ResizeObserver(() => {
    const previous_width = width;
    const previous_height = height;
    width = viewport.clientWidth;
    height = viewport.clientHeight;
    if (!width || !height || !previous_width || !previous_height ||
        (width >= previous_width && height >= previous_height)) return;

    const cursor = cursorRect();
    if (!cursor) return;
    const frame = viewport.getBoundingClientRect();
    const box = pane.getBoundingClientRect();
    const dx = panOnShrink(previous_width, width, box.left - frame.left, box.right - frame.left,
      cursor.left - frame.left, cursor.right - frame.left);
    const dy = panOnShrink(previous_height, height, box.top - frame.top, box.bottom - frame.top,
      cursor.top - frame.top, cursor.bottom - frame.top);
    if (dx) viewport.scrollLeft += dx;
    if (dy) viewport.scrollTop += dy;
  });
  observer.observe(viewport);
  return () => observer.disconnect();
}
