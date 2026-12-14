import { useCallback, useLayoutEffect, useRef, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent } from "react";
import { suppressKeyRepeats } from "./keyRelease";

export function terminalHasFocus() {
  return !!document.activeElement?.closest(".terminal-container");
}

// Browsing the sidebar should keep typing and selection in the current pane.
export function preserveTerminalFocus(event: MouseEvent<HTMLElement>) {
  if (event.button === 0 && terminalHasFocus()) event.preventDefault();
}

export function returnOnEscape(event: ReactKeyboardEvent<HTMLElement>, resume?: () => void) {
  if (!resume || event.key !== "Escape" || event.defaultPrevented || event.repeat || event.nativeEvent.isComposing ||
      event.shiftKey || event.altKey || event.metaKey || event.ctrlKey ||
      !(event.target instanceof Element) || !event.currentTarget.contains(event.target)) return;
  event.preventDefault();
  event.stopPropagation();
  suppressKeyRepeats(event);
  resume();
}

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

export function availableControl(element: HTMLElement) {
  return !element.matches(':disabled, [type="hidden"]') && !element.closest("[hidden], [inert]");
}

export function focusActionByKey(items: HTMLButtonElement[], key: string) {
  if (!items.length) return;
  const current = items.indexOf(document.activeElement as HTMLButtonElement);
  const last = items.length - 1;
  const next = key === "Home" ? 0 : key === "End" ? last
    : key === "ArrowUp" ? (current <= 0 ? last : current - 1)
    : (current + 1) % items.length;
  items[next].focus();
}

// Some WebKit configurations skip buttons during normal Tab traversal.
// Dialogs contain focus. Popovers and the footer let Tab leave at both ends.
export function tabThroughControls(
  event: ReactKeyboardEvent<HTMLElement> | KeyboardEvent,
  boundary: "wrap" | "leave",
  root = event.currentTarget,
) {
  const active = document.activeElement;
  if (!active || !(root instanceof HTMLElement) || !root.contains(active)) return;
  const controls = [...root.querySelectorAll<HTMLElement>("input, button, textarea, select")]
    .filter((element) => element.tabIndex >= 0 && availableControl(element) &&
      element.checkVisibility?.({ visibilityProperty: true }) !== false);
  // Focus can be on a panel between controls, outside the normal tab order.
  if (event.shiftKey) controls.reverse();
  const direction = event.shiftKey ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
  const next = controls.find((element) => active.compareDocumentPosition(element) & direction);
  if (!next && boundary === "leave") return;
  event.preventDefault();
  (next ?? controls[0] ?? root).focus();
}
