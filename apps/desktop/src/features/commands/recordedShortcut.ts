import { LocalizedError } from "../i18n/messages";
import { formatKeybinding } from "./keybindings";
import { editableKeybinding, parseKeybinding } from "./keymap";
import { prefixActionKey, prefixEventKey, prefixStroke } from "./prefixKeymap";
import type { ShortcutPlatform } from "./types";

type ShortcutEvent = Pick<
  KeyboardEvent,
  "code" | "key" | "metaKey" | "altKey" | "ctrlKey" | "shiftKey"
>;

export function recordedShortcut(
  id: string,
  event: ShortcutEvent,
  platform: ShortcutPlatform,
): string {
  // Prefix actions follow the typed character, including shifted punctuation.
  if (id.startsWith("prefix.") && id !== "prefix.key") {
    const token = prefixEventKey(event);
    if (!token) throw new LocalizedError("shortcuts.invalid_prefix_action");
    const label = token.length === 1 ? token.toUpperCase() : token.replace(/(^|\+)Arrow/, "$1");
    if (prefixActionKey(label) !== token)
      throw new LocalizedError("shortcuts.invalid_prefix_action");
    return label;
  }

  const { code, altKey: alt, shiftKey: shift } = event;
  if (id === "prefix.key") {
    // The terminal prefix uses literal Ctrl on every platform.
    const label = formatKeybinding({ code, primary: event.ctrlKey, alt, shift }, "other");
    if (event.metaKey || prefixStroke(label).code !== code)
      throw new LocalizedError("shortcuts.invalid_prefix");
    return label;
  }

  const mac = platform === "macos";
  if (mac ? event.ctrlKey : event.metaKey)
    throw new LocalizedError("shortcuts.unsupported_key", { key: mac ? "Ctrl" : "Meta" });
  const primary = mac ? event.metaKey : event.ctrlKey;
  const label = editableKeybinding({ code, primary, alt, shift });
  // Editor aliases such as "Left" are invalid physical event codes.
  if (!code || parseKeybinding(label)?.code !== code)
    throw new LocalizedError("shortcuts.unsupported_key", { key: code || event.key });
  return label;
}
