import type { KeyboardEvent } from "react";
import { useCommandEnvironment } from "../../features/commands/CommandContext";
import { CONFIGURABLE_COMMAND_IDS } from "../../features/commands/commandIds";
import { ariaKeybinding, detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";

export interface MenuShortcut {
  label: string;
  aria: string;
  local_key?: string;
}

/** Local menu shortcuts are single keys. Assigned app commands take precedence. */
export function useMenuShortcut(command_id: string, key?: string): MenuShortcut | undefined {
  const commands = useCommandEnvironment();
  const assigned = key && commands && CONFIGURABLE_COMMAND_IDS.some((id) => {
    if (id.startsWith("quick_input.")) return false;
    const binding = commands.keybinding(id);
    return binding?.code === key && !binding.primary && !binding.alt && !binding.shift;
  });
  const binding = commands?.keybinding(command_id);
  if (!binding) return !key || assigned ? undefined : { label: key, aria: key, local_key: key };
  const platform = detectShortcutPlatform();
  return {
    label: formatKeybinding(binding, platform),
    aria: ariaKeybinding(binding, platform),
    local_key: assigned ? undefined : key,
  };
}

export function matchesMenuShortcut(event: KeyboardEvent, shortcut?: MenuShortcut) {
  return shortcut?.local_key !== undefined && event.key === shortcut.local_key && event.target === document.activeElement &&
    !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat &&
    !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
}
