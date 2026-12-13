import { availableControl } from "../ui/controlFocus";

/** A closing tab can keep focus. Include it only as the origin for relative movement. */
export function navigableRows(list: HTMLElement, selector: string, origin?: HTMLElement) {
  return [...list.querySelectorAll<HTMLElement>(selector)]
    .filter((entry) => entry.tabIndex >= 0 && (entry === origin || entry.getAttribute("aria-disabled") !== "true") &&
      availableControl(entry));
}

/** A sticky heading takes up part of the page when browsing its children. */
export function rowViewport(list: HTMLElement, row: HTMLElement) {
  const bounds = list.getBoundingClientRect();
  const box = row.getBoundingClientRect();
  const heading = row.closest(".session-group")?.firstElementChild;
  const inset = heading && !heading.contains(row) ? heading.getBoundingClientRect().height : 0;
  const start = bounds.top + (box.height + inset <= bounds.height ? inset : 0);
  return { bounds, box, start };
}

/** Page by the rendered distance. Groups and rows can have different heights,
 * and the nearest available row can be more than a page away. */
export function pageRow(list: HTMLElement, rows: HTMLElement[], current: HTMLElement, key: "PageUp" | "PageDown") {
  const index = rows.indexOf(current);
  if (index < 0) return;
  const { bounds, box, start } = rowViewport(list, current);
  const step = key === "PageDown" ? 1 : -1;
  let target = current;
  let top = box.top;
  for (let i = index + step; rows[i]; i += step) {
    const candidate = rows[i].getBoundingClientRect().top;
    if (target !== current && Math.abs(candidate - box.top) > bounds.bottom - start) break;
    target = rows[i];
    top = candidate;
  }
  // Keep the focused row at its previous position, clamped to the viewport
  // in case the user has also scrolled with the mouse.
  const position = Math.max(start, Math.min(box.top, bounds.bottom - box.height));
  list.scrollTop = Math.max(0, list.scrollTop + top - position);
  return target;
}
