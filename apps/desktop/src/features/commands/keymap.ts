import { LocalizedError } from "../i18n/messages";
import { resolvePrefix } from "./prefixKeymap";
import type { KeybindingsDocument } from "../../lib/types";
import {
  COMMAND_IDS,
  CONFIGURABLE_COMMAND_IDS,
  NUMBERED_TAB_COMMAND_IDS,
  QUICK_INPUT_IDS,
} from "./commandIds";
import type { Keybinding, ShortcutPlatform } from "./types";
import { formatKeybinding, keybindingText } from "./keybindings";

export const EMPTY_KEYBINDINGS: KeybindingsDocument = {
  schema_version: 1,
  overrides: [],
};

export function defaultKeybindings(
  platform: ShortcutPlatform,
): ReadonlyMap<string, Keybinding> {
  const nativeShift = platform === "other";
  const bindings = new Map<string, Keybinding>([
    [COMMAND_IDS.showPalette, { code: "KeyP", primary: true, shift: true }],
    [COMMAND_IDS.toggleSidebar, { code: "KeyS", primary: true, shift: true }],
    [COMMAND_IDS.newShell, { code: "KeyN", primary: true, shift: true }],
    [COMMAND_IDS.newTab, { code: "KeyT", primary: true, shift: nativeShift }],
    [
      COMMAND_IDS.disconnect,
      { code: "KeyW", primary: true, shift: nativeShift },
    ],
    [COMMAND_IDS.close, { code: "KeyE", primary: true, shift: nativeShift }],
    [COMMAND_IDS.switchTab, { code: "KeyO", primary: true, shift: true }],
    [COMMAND_IDS.lastUsedTab, { code: "KeyB", primary: true, shift: true }],
    [COMMAND_IDS.findTerminal, { code: "KeyF", primary: true, shift: nativeShift }],
    [COMMAND_IDS.increaseTextSize, { code: "Equal", primary: true }],
    [COMMAND_IDS.decreaseTextSize, { code: "Minus", primary: true }],
    [COMMAND_IDS.resetTextSize, { code: "Digit0", primary: true }],
    [COMMAND_IDS.latestOutput, { code: nativeShift ? "End" : "ArrowDown", primary: true, shift: nativeShift }],
    [COMMAND_IDS.nextTab, { code: "BracketRight", primary: true, shift: true }],
    [
      COMMAND_IDS.previousTab,
      { code: "BracketLeft", primary: true, shift: true },
    ],
    [QUICK_INPUT_IDS.cancel, { code: "Escape", primary: false }],
  ]);
  if (platform === "macos") {
    bindings.set(COMMAND_IDS.reopenClosedTab, { code: "KeyT", primary: true, shift: true });
  }
  NUMBERED_TAB_COMMAND_IDS.forEach((id, index) => {
    bindings.set(id, { code: `Digit${index + 1}`, primary: true, shift: nativeShift });
  });
  return bindings;
}

const SPECIAL_KEYS: Readonly<Record<string, string>> = {
  escape: "Escape",
  esc: "Escape",
  enter: "Enter",
  space: "Space",
  backspace: "Backspace",
  delete: "Delete",
  home: "Home",
  end: "End",
  pageup: "PageUp",
  pagedown: "PageDown",
  up: "ArrowUp",
  down: "ArrowDown",
  left: "ArrowLeft",
  right: "ArrowRight",
  "[": "BracketLeft",
  "]": "BracketRight",
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
  "\\": "Backslash",
  "-": "Minus",
  "=": "Equal",
};
const VALID_CODE =
  /^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-2])|Escape|Enter|Space|Backspace|Delete|Home|End|PageUp|PageDown|Arrow(Up|Down|Left|Right)|Bracket(Left|Right)|Comma|Period|Slash|Backslash|Minus|Equal)$/;

export function parseKeybinding(text: string): Keybinding | null {
  if (!text.trim()) return null;
  const parts = text
    .trim()
    .split("+")
    .map((part) => part.trim());
  const key = parts.pop()!;
  const modifiers = parts.map((part) => part.toLowerCase());
  const primary = modifiers.filter((part) =>
    ["primary", "cmdorctrl", "cmd", "ctrl", "command", "control"].includes(
      part,
    ),
  );
  if (
    primary.length > 1 ||
    new Set(modifiers).size !== modifiers.length ||
    modifiers.some(
      (part) =>
        ![
          "primary",
          "cmdorctrl",
          "cmd",
          "ctrl",
          "command",
          "control",
          "shift",
          "alt",
          "option",
        ].includes(part),
    ) ||
    (modifiers.includes("alt") && modifiers.includes("option"))
  ) {
    throw new LocalizedError("shortcuts.invalid_example");
  }
  const code = /^[a-z]$/i.test(key)
    ? `Key${key.toUpperCase()}`
    : /^\d$/.test(key)
      ? `Digit${key}`
      : VALID_CODE.test(key)
        ? key
        : (SPECIAL_KEYS[key.toLowerCase()] ?? key.toUpperCase());
  if (!VALID_CODE.test(code))
    throw new LocalizedError("shortcuts.unsupported_key", { key });
  return {
    code,
    primary: primary.length === 1,
    shift: modifiers.includes("shift"),
    alt: modifiers.includes("alt") || modifiers.includes("option"),
  };
}

export function editableKeybinding(binding: Keybinding | undefined): string {
  if (!binding) return "";
  return keybindingText(binding, "other").replace(/^Ctrl/, "Primary");
}

export function resolveKeymap(
  document: KeybindingsDocument,
  platform: ShortcutPlatform,
): ReadonlyMap<string, Keybinding> {
  if (
    document.schema_version !== 1 ||
    !Array.isArray(document.overrides) ||
    document.overrides.length > CONFIGURABLE_COMMAND_IDS.length
  )
    throw new LocalizedError("shortcuts.unsupported_settings");
  const bindings = new Map(defaultKeybindings(platform));
  const seen = new Set<string>();
  const assigned = new Set<string>();
  for (const override of document.overrides) {
    if (
      !CONFIGURABLE_COMMAND_IDS.includes(override.command_id) ||
      seen.has(override.command_id)
    )
      throw new LocalizedError("shortcuts.unknown_command", { command: override.command_id });
    seen.add(override.command_id);
    const key = override.keybinding;
    if (
      key !== null &&
      (!VALID_CODE.test(key.code) ||
        typeof key.primary !== "boolean" ||
        (key.shift !== undefined && typeof key.shift !== "boolean") ||
        (key.alt !== undefined && typeof key.alt !== "boolean"))
    )
      throw new LocalizedError("shortcuts.invalid_for_command", { command: override.command_id });
    if (key) {
      bindings.set(override.command_id, key);
      assigned.add(keybindingText(key, "other"));
    } else bindings.delete(override.command_id);
  }
  // These defaults are suggestions when a user has already assigned their keys.
  for (const id of [
    COMMAND_IDS.toggleSidebar,
    COMMAND_IDS.switchTab,
    COMMAND_IDS.lastUsedTab,
    COMMAND_IDS.findTerminal,
    COMMAND_IDS.latestOutput,
    COMMAND_IDS.increaseTextSize,
    COMMAND_IDS.decreaseTextSize,
    COMMAND_IDS.resetTextSize,
    COMMAND_IDS.reopenClosedTab,
    ...NUMBERED_TAB_COMMAND_IDS,
  ]) {
    const binding = bindings.get(id);
    if (binding && !seen.has(id) && assigned.has(keybindingText(binding, "other"))) {
      bindings.delete(id);
    }
  }
  const occupied = new Map<string, string>();
  for (const [id, binding] of bindings) {
    const scoped = id.startsWith("quick_input.");
    if (
      !scoped &&
      !binding.primary &&
      !binding.alt &&
      !/^F\d+$/.test(binding.code)
    )
      throw new LocalizedError("shortcuts.requires_modifier", { command: id });
    // Native edit/window equivalents remain owned by the platform.
    if (
      platform === "macos" &&
      binding.primary &&
      ((!binding.alt &&
        !binding.shift &&
        [
          "KeyQ",
          "KeyH",
          "KeyM",
          "KeyC",
          "KeyV",
          "KeyX",
          "KeyA",
          "KeyZ",
        ].includes(binding.code)) ||
        (!binding.alt && binding.shift && binding.code === "KeyZ") ||
        (binding.alt && !binding.shift && binding.code === "KeyH"))
    )
      throw new LocalizedError("shortcuts.reserved_binding", { key: formatKeybinding(binding, platform) });
    // Keep native menu equivalents unambiguous, including dialog redirects.
    const signature = keybindingText(binding, "other");
    const other = occupied.get(signature);
    if (other)
      throw new LocalizedError("shortcuts.occupied_binding", { key: formatKeybinding(binding, platform), command: other });
    occupied.set(signature, id);
  }
  resolvePrefix(document, bindings, platform);
  return bindings;
}
