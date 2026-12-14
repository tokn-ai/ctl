import { useSyncExternalStore } from "react";

// A menu may be portaled outside its row. Keep the trigger as the command
// origin so closing a dialog can return focus after the menu disappears.
const menu_triggers = new WeakMap<Element, HTMLElement>();

export function registerMenuTrigger(menu: HTMLElement, trigger: HTMLElement) {
  menu_triggers.set(menu, trigger);
  return () => { menu_triggers.delete(menu); };
}

function commandOrigin() {
  const focused = document.activeElement;
  const menu = focused?.closest('[role="menu"]');
  return (menu && menu_triggers.get(menu)) || focused;
}

// An empty key explicitly blocks rename (tasks, closing tabs). Only an
// absent target permits the command to use the active session.
export function focusedRenameKey() {
  return commandOrigin()?.closest<HTMLElement>("[data-rename-key]")?.dataset.renameKey;
}

export function restoreMenuTrigger() {
  const origin = commandOrigin();
  if (origin instanceof HTMLElement && origin !== document.activeElement) origin.focus({ preventScroll: true });
}

function subscribeFocus(listener: () => void) {
  document.addEventListener("focusin", listener);
  document.addEventListener("focusout", listener);
  return () => {
    document.removeEventListener("focusin", listener);
    document.removeEventListener("focusout", listener);
  };
}

export function useFocusedRenameKey() {
  return useSyncExternalStore(subscribeFocus, focusedRenameKey);
}
