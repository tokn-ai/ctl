import { useEffect, useRef } from "react";
import { dividerKeyStep } from "./dividerKeys";
import { matchesKeybinding } from "./keybindings";
import type { AppCommand, Keybinding, ShortcutPlatform } from "./types";

export function isWebviewKeybinding(
  command: AppCommand,
  platform: ShortcutPlatform,
): command is AppCommand & { keybinding: Keybinding } {
  return Boolean(
    command.keybinding &&
      !(platform === "macos" && command.macosNativeKeybinding),
  );
}

function isPaneResizeKey(event: KeyboardEvent): boolean {
  const target = event.target;
  if (!(target instanceof HTMLElement) || target !== document.activeElement ||
      !target.matches('[role="separator"][data-divider-path][aria-disabled="false"]')) return false;
  return dividerKeyStep(event, target.getAttribute("aria-orientation") === "vertical") !== 0;
}

export function useCommandShortcuts(
  commands: readonly AppCommand[],
  platform: ShortcutPlatform,
  onExecute: (command: AppCommand) => void,
): void {
  const commandsRef = useRef(commands);
  const executeRef = useRef(onExecute);
  commandsRef.current = commands;
  executeRef.current = onExecute;

  useEffect(() => {
    // A terminal prefix can consume a keystroke and dismiss its hints before
    // the first repeat. A global shortcut must not take over mid-press.
    // Track the command allowed to repeat, or null for a one-shot shortcut.
    const held = new Map<string, string | null>();
    const release = (event: KeyboardEvent) => held.delete(event.code || event.key);
    const reset = () => held.clear();
    const handleKeyDown = (event: KeyboardEvent) => {
      const code = event.code || event.key;
      if (!event.repeat) held.delete(code);
      if (event.defaultPrevented || event.isComposing || (event.repeat && !held.has(code))) {
        return;
      }
      // Focus can move to a shell and the command can disappear before
      // keyup. Consume the rest of that press even if modifiers change.
      if (event.repeat && held.get(code) === null) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      const local = event.target instanceof Element ? event.target.closest("[data-local-shortcuts]") : null;
      if (!local && isPaneResizeKey(event)) return;
      const command = commandsRef.current.find(
        (candidate) =>
          (!event.repeat || held.get(code) === candidate.id) &&
          (!local || (candidate.enabled && local.getAttribute("data-local-shortcuts") === candidate.id)) &&
          isWebviewKeybinding(candidate, platform) &&
          matchesKeybinding(
            {
              code,
              ctrlKey: event.ctrlKey,
              metaKey: event.metaKey,
              shiftKey: event.shiftKey,
              altKey: event.altKey,
            },
            candidate.keybinding,
            platform,
          ),
      );
      if (!command) {
        return;
      }

      event.preventDefault();
      event.stopPropagation();
      held.set(code, command.repeatable ? command.id : null);
      if (command.enabled) {
        executeRef.current(command);
      }
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("keyup", release, true);
    window.addEventListener("blur", reset);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("keyup", release, true);
      window.removeEventListener("blur", reset);
    };
  }, [platform]);
}
