import { useSyncExternalStore } from "react";
import { focusBeforeTabClose } from "../tabs/tabFocus";
import { COMMAND_IDS } from "./commandIds";
import type { CommandArguments } from "./types";

// A menu may be portaled outside its row. Keep the trigger as the command
// origin so closing a dialog can return focus after the menu disappears.
const menus = new WeakMap<Element, { trigger: HTMLElement; dismiss(): void }>();

export function registerMenuTrigger(menu: HTMLElement, trigger: HTMLElement, dismiss: () => void) {
  menus.set(menu, { trigger, dismiss });
  return () => { menus.delete(menu); };
}

function focusedMenu() {
  const menu = document.activeElement?.closest('[role="menu"]');
  return menu ? menus.get(menu) : undefined;
}

function commandOrigin() {
  return focusedMenu()?.trigger ?? document.activeElement;
}

function focusedRenameKey() {
  return commandOrigin()?.closest<HTMLElement>("[data-rename-key]")?.dataset.renameKey;
}

function focusedCloseTabKey() {
  return commandOrigin()?.closest<HTMLElement>("[data-close-tab-key]")?.dataset.closeTabKey;
}

// undefined uses the active command context. An empty row key explicitly
// blocks the command, for example when a saved session has no open tab.
export function focusedCommandArgs(id: string, keys = {
  rename: focusedRenameKey(), close: focusedCloseTabKey(),
}): CommandArguments | null | undefined {
  if (id === COMMAND_IDS.renameSession && keys.rename !== undefined)
    return keys.rename ? { session_key: keys.rename } : null;
  if (id === COMMAND_IDS.disconnect && keys.close !== undefined)
    return keys.close ? { tab_key: keys.close } : null;
}

export function restoreCommandFocus(id: string) {
  const menu = focusedMenu();
  const origin = menu?.trigger ?? document.activeElement;
  menu?.dismiss();
  if (id !== COMMAND_IDS.disconnect || !(origin instanceof HTMLElement)) return;
  // The row survives a close, but its menu button becomes disabled.
  const row = origin.closest(".session-row")?.querySelector<HTMLElement>(".session-select");
  if (row) row.focus({ preventScroll: true });
  else focusBeforeTabClose(origin);
}

function subscribeFocus(listener: () => void) {
  document.addEventListener("focusin", listener);
  document.addEventListener("focusout", listener);
  return () => {
    document.removeEventListener("focusin", listener);
    document.removeEventListener("focusout", listener);
  };
}

export function useFocusedCommandKeys() {
  return {
    rename: useSyncExternalStore(subscribeFocus, focusedRenameKey),
    close: useSyncExternalStore(subscribeFocus, focusedCloseTabKey),
  };
}
