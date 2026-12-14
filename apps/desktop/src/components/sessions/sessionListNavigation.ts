import { availableControl, pageControl } from "../ui/controlFocus";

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

export function pageRow(list: HTMLElement, rows: HTMLElement[], current: HTMLElement, key: "PageUp" | "PageDown") {
  return pageControl(list, rows, current, key, rowViewport(list, current));
}
