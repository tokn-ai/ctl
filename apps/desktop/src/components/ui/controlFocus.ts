import { useCallback, useLayoutEffect, useRef, type KeyboardEvent } from "react";

export function focusMovedFrom(source: Element | null) {
  return document.activeElement !== source && document.activeElement !== document.body;
}

// Wait for the workspace to become interactive after a dialog closes.
// A newer dialog or a deliberate focus change takes precedence.
export function useDeferredFocus() {
  const frame = useRef<number | null>(null);
  const cancel = useCallback(() => {
    if (frame.current !== null) cancelAnimationFrame(frame.current);
    frame.current = null;
  }, []);
  useLayoutEffect(() => cancel, [cancel]);
  const schedule = useCallback((restore: () => void) => {
    cancel();
    const source = document.activeElement;
    frame.current = requestAnimationFrame(() => {
      frame.current = null;
      if (!focusMovedFrom(source)) restore();
    });
  }, [cancel]);
  return { schedule, cancel };
}

// Some WebKit configurations skip buttons during normal Tab traversal.
// Dialogs contain focus, while popovers leave both ends to the browser.
export function tabThroughControls(event: KeyboardEvent<HTMLElement>, boundary: "wrap" | "leave") {
  const root = event.currentTarget;
  const controls = [...root.querySelectorAll<HTMLElement>("input, button, textarea, select")]
    .filter((element) => element.tabIndex >= 0 && !element.matches(':disabled, [type="hidden"]') &&
      !element.closest("[hidden], [inert]"));
  const index = controls.indexOf(document.activeElement as HTMLElement);
  const next = controls[index + (event.shiftKey ? -1 : 1)];
  if (!next && boundary === "leave") return;
  event.preventDefault();
  const wrapped = controls[event.shiftKey ? controls.length - 1 : 0];
  (next ?? wrapped ?? root).focus();
}
