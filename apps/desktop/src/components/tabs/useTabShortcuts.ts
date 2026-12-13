import { useEffect, useState, useSyncExternalStore } from "react";
import { useCommandEnvironment } from "../../features/commands/CommandContext";
import { NUMBERED_TAB_COMMAND_IDS } from "../../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding, matchesKeybinding } from "../../features/commands/keybindings";

export interface TabShortcut {
  label: string;
  aria: string;
  hint?: string;
}

const noSubscription = () => () => {};
const noShortcuts = () => false;
type Modifiers = Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "shiftKey">;

/** Observe modifier keys only. CommandBindings owns dispatch and terminal input. */
export function useTabShortcuts(order: readonly string[], closing?: ReadonlySet<string>) {
  const environment = useCommandEnvironment();
  const dispatcher = environment?.dispatcher;
  // A closing tab still occupies its slot. Other positions keep their bindings.
  const available = useSyncExternalStore(dispatcher?.subscribe ?? noSubscription,
    () => NUMBERED_TAB_COMMAND_IDS.some((id) => dispatcher?.canExecute(id)), noShortcuts);
  const [held, setHeld] = useState<Modifiers | null>(null);

  useEffect(() => {
    if (!available) return;
    let current: Modifiers | null = null;
    function publish(next: Modifiers | null) {
      if (next === current) return;
      current = next;
      setHeld(next);
    }
    function update(event: KeyboardEvent) {
      if (event.repeat || event.isComposing || !["Control", "Meta", "Shift", "Alt"].includes(event.key)) return;
      const { ctrlKey, metaKey, altKey, shiftKey } = event;
      publish(ctrlKey || metaKey || altKey ? { ctrlKey, metaKey, altKey, shiftKey } : null);
    }
    function clearOnFocusLoss() {
      // Firefox can deliver visibilitychange in the middle of a render.
      // Only clear the keys held at that instant, after the stack unwinds.
      const previous = current;
      if (!previous) return;
      queueMicrotask(() => {
        if (current === previous) publish(null);
      });
    }
    window.addEventListener("keydown", update, true);
    window.addEventListener("keyup", update, true);
    window.addEventListener("blur", clearOnFocusLoss);
    document.addEventListener("visibilitychange", clearOnFocusLoss);
    return () => {
      publish(null);
      window.removeEventListener("keydown", update, true);
      window.removeEventListener("keyup", update, true);
      window.removeEventListener("blur", clearOnFocusLoss);
      document.removeEventListener("visibilitychange", clearOnFocusLoss);
    };
  }, [available]);

  const shortcuts = new Map<string, TabShortcut>();
  if (!available || !environment) return shortcuts;
  const platform = detectShortcutPlatform();
  NUMBERED_TAB_COMMAND_IDS.forEach((id, index) => {
    const key = order[index];
    const binding = environment.keybinding(id);
    if (!key || !binding || closing?.has(key)) return;
    const cap = formatKeybinding({ code: binding.code, primary: false }, platform);
    const aria = [
      binding.primary && (platform === "macos" ? "Meta" : "Control"),
      binding.alt && "Alt", binding.shift && "Shift", cap,
    ].filter(Boolean).join("+");
    const show = cap.length === 1 && held && matchesKeybinding({ ...held, code: binding.code }, binding, platform);
    shortcuts.set(key, { label: formatKeybinding(binding, platform), aria, hint: show ? cap : undefined });
  });
  return shortcuts;
}
