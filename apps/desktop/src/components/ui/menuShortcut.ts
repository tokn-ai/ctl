import type { KeyboardEvent } from "react";
import { useCommandEnvironment } from "../../features/commands/CommandContext";
import { CONFIGURABLE_COMMAND_IDS } from "../../features/commands/commandIds";

/** Local menu shortcuts are single keys. Assigned app commands take precedence. */
export function useMenuShortcut(key: string) {
  const commands = useCommandEnvironment();
  const assigned = commands && CONFIGURABLE_COMMAND_IDS.some((id) => {
    if (id.startsWith("quick_input.")) return false;
    const binding = commands.keybinding(id);
    return binding?.code === key && !binding.primary && !binding.alt && !binding.shift;
  });
  return assigned ? undefined : key;
}

export function matchesMenuShortcut(event: KeyboardEvent, shortcut?: string) {
  return shortcut !== undefined && event.key === shortcut && event.target === document.activeElement &&
    !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat &&
    !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
}
