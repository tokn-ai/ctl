import type {
  Keybinding,
  ShortcutPlatform,
} from "./types";

interface KeyboardEventLike {
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

const KEY_LABELS: Readonly<Record<string, string>> = {
  BracketLeft: "[",
  BracketRight: "]",
  Comma: ",",
  Equal: "=",
  Minus: "-",
  Period: ".",
  Slash: "/",
  Space: "Space",
};

const arrow_symbols = new Map([["left", "←"], ["up", "↑"], ["right", "→"], ["down", "↓"]]);

export function arrowKeySymbol(key: string): string | undefined {
  return arrow_symbols.get(key.toLowerCase().replace(/^arrow/, ""));
}

/** Only abbreviate the final key. Prefix sequences can include literal Ctrl or Alt. */
export function shortcutHint(text: string): string {
  return text.replace(/[^+⌘⌥⇧\s]+$/u, (key) => arrowKeySymbol(key) ?? key);
}

export function detectShortcutPlatform(): ShortcutPlatform {
  return /Mac|iPhone|iPad/.test(navigator.platform) ? "macos" : "other";
}

/** Keep unshifted Ctrl+A and Ctrl+C available to programs in a terminal. */
export function terminalEditBinding(code: "KeyA" | "KeyC", platform: ShortcutPlatform): Keybinding {
  return { code, primary: true, shift: platform !== "macos" };
}

export function matchesKeybinding(
  event: KeyboardEventLike,
  keybinding: Keybinding,
  platform: ShortcutPlatform,
): boolean {
  const primaryPressed = platform === "macos" ? event.metaKey : event.ctrlKey;
  const unexpectedPlatformModifier =
    platform === "macos" ? event.ctrlKey : event.metaKey;

  return (
    event.code === keybinding.code &&
    primaryPressed === keybinding.primary &&
    !unexpectedPlatformModifier &&
    event.shiftKey === Boolean(keybinding.shift) &&
    event.altKey === Boolean(keybinding.alt)
  );
}

export function formatKeybinding(
  keybinding: Keybinding,
  platform: ShortcutPlatform,
): string {
  return shortcutHint(keybindingText(keybinding, platform));
}

/** Keep names for the settings editor, shortcut identities and spoken descriptions. */
export function keybindingText(
  keybinding: Keybinding,
  platform: ShortcutPlatform,
): string {
  const key = keyLabel(keybinding.code);
  if (platform === "macos") {
    return [
      keybinding.primary ? "⌘" : "",
      keybinding.alt ? "⌥" : "",
      keybinding.shift ? "⇧" : "",
      key,
    ].join("");
  }

  return [
    keybinding.primary ? "Ctrl" : null,
    keybinding.alt ? "Alt" : null,
    keybinding.shift ? "Shift" : null,
    key,
  ]
    .filter((part): part is string => part !== null)
    .join("+");
}

export function ariaKeybinding(binding: Keybinding, platform: ShortcutPlatform): string {
  return [
    binding.primary && (platform === "macos" ? "Meta" : "Control"),
    binding.alt && "Alt", binding.shift && "Shift", keyLabel(binding.code),
  ].filter(Boolean).join("+");
}

function keyLabel(code: string): string {
  const known = KEY_LABELS[code];
  if (known) {
    return known;
  }
  if (code.startsWith("Key") && code.length === 4) {
    return code.slice(3);
  }
  if (code.startsWith("Digit") && code.length === 6) {
    return code.slice(5);
  }
  return code;
}
