/** Reveal the full tab, including its close button, without moving focus or the page. */
export function revealTab(tab: HTMLElement | null) {
  const list = tab?.parentElement;
  if (!tab || !list || list.dataset.dragging || !list.clientWidth || list.scrollWidth <= list.clientWidth) return;
  const bounds = list.getBoundingClientRect();
  const { left, right, width } = tab.getBoundingClientRect();
  if (left < bounds.left || width > bounds.width) {
    list.scrollLeft += Math.floor(left - bounds.left);
  } else if (right > bounds.right) {
    list.scrollLeft += Math.ceil(right - bounds.right);
  }
}

/** Scroll just the strip, keeping the rest of the workspace in place. */
export function focusTabTitle(button: HTMLButtonElement) {
  button.focus({ preventScroll: true });
  revealTab(button.closest(".terminal-tab"));
}

/** The workspace handles active-tab changes once the close commits. Move
 * keyboard focus off a disappearing control, but leave a focused pane alone. */
export function focusBeforeTabClose(trigger: HTMLElement) {
  const tab = trigger.closest(".terminal-tab");
  const list = tab?.closest('[role="tablist"]');
  const selected = list?.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]');
  if (selected && tab?.contains(document.activeElement) && !tab.contains(selected)) {
    focusTabTitle(selected);
  } else if (list?.childElementCount === 1) {
    list.closest(".terminal-tabs")?.querySelector<HTMLButtonElement>(".terminal-tab-launch")
      ?.focus({ preventScroll: true });
  }
}
