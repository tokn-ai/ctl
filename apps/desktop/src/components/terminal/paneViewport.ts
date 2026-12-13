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

export function revealPaneRect(viewport: HTMLElement, target: DOMRect) {
  const frame = viewport.getBoundingClientRect();
  const width = viewport.clientWidth;
  const height = viewport.clientHeight;
  const x = target.left - frame.left;
  const y = target.top - frame.top;
  if (x < 0 || x + target.width > width)
    viewport.scrollLeft += x - Math.max(0, (width - target.width) / 2);
  if (y < 0 || y + target.height > height)
    viewport.scrollTop += y - Math.max(0, (height - target.height) / 2);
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
  revealPaneRect(viewport, new DOMRect(x.left, y.top, x.width, y.height));
}
