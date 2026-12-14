import type { KeyboardEvent } from "react";
import { ariaKeybinding, formatKeybinding, matchesKeybinding, terminalEditBinding } from "../../features/commands/keybindings";
import type { Keybinding, ShortcutPlatform } from "../../features/commands/types";
import { suppressPaneKeyRepeats } from "./paneKeyRelease";

export type PaneEditShortcuts = ReturnType<typeof paneEditShortcuts>;

export function paneEditShortcuts(settings?: {
  platform: ShortcutPlatform;
  bindings: ReadonlyMap<string, Keybinding>;
}) {
  if (!settings) return;
  const { platform, bindings } = settings;
  function shortcut(code: "KeyA" | "KeyC") {
    const binding = terminalEditBinding(code, platform);
    // The app handles assigned commands before a menu receives the event.
    for (const other of bindings.values()) {
      if (other.code === code && other.primary && !other.alt && !!other.shift === !!binding.shift) return;
    }
    return { binding, label: formatKeybinding(binding, platform), aria: ariaKeybinding(binding, platform) };
  }
  const select_all = shortcut("KeyA");
  const copy = shortcut("KeyC");
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const action = event.code === "KeyA" ? select_all : event.code === "KeyC" ? copy : undefined;
    if (!action || event.defaultPrevented || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 ||
      event.target !== document.activeElement || !matchesKeybinding(event, action.binding, platform)) return;
    const menu = document.activeElement?.closest(".control-popover-content");
    if (!menu || !event.currentTarget.contains(menu)) return;
    // Use the enabled row's normal activation, including dismissal and
    // focus restoration, even when a different row has keyboard focus.
    const button = menu.querySelector<HTMLButtonElement>(`button:enabled[aria-keyshortcuts="${action.aria}"]`);
    if (!button) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    suppressPaneKeyRepeats(event);
    button.click();
  }
  return { select_all, copy, onKeyDown };
}
