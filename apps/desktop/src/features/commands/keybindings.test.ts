import { describe, expect, it } from "vitest";
import {
  ariaKeybinding,
  formatKeybinding,
  matchesKeybinding,
  shortcutHint,
} from "./keybindings";
import type { Keybinding } from "./types";

const PALETTE: Keybinding = {
  code: "KeyP",
  primary: true,
  shift: true,
};

function event(overrides: Partial<KeyboardEvent> = {}): KeyboardEvent {
  return {
    code: "KeyP",
    ctrlKey: false,
    metaKey: false,
    shiftKey: true,
    altKey: false,
    ...overrides,
  } as KeyboardEvent;
}

describe("command keybindings", () => {
  it("uses Command as the primary modifier on macOS", () => {
    expect(
      matchesKeybinding(event({ metaKey: true }), PALETTE, "macos"),
    ).toBe(true);
    expect(
      matchesKeybinding(event({ ctrlKey: true }), PALETTE, "macos"),
    ).toBe(false);
    expect(formatKeybinding(PALETTE, "macos")).toBe("⌘⇧P");
    expect(ariaKeybinding(PALETTE, "macos")).toBe("Meta+Shift+P");
  });

  it("uses Control as the primary modifier elsewhere", () => {
    expect(
      matchesKeybinding(event({ ctrlKey: true }), PALETTE, "other"),
    ).toBe(true);
    expect(
      matchesKeybinding(event({ metaKey: true }), PALETTE, "other"),
    ).toBe(false);
    expect(formatKeybinding(PALETTE, "other")).toBe("Ctrl+Shift+P");
    expect(ariaKeybinding(PALETTE, "other")).toBe("Control+Shift+P");
  });

  it("requires an exact modifier match", () => {
    expect(
      matchesKeybinding(
        event({ ctrlKey: true, altKey: true }),
        PALETTE,
        "other",
      ),
    ).toBe(false);
    expect(
      matchesKeybinding(
        event({ ctrlKey: true, shiftKey: false }),
        PALETTE,
        "other",
      ),
    ).toBe(false);
  });

  it.each([["Left", "←"], ["Right", "→"], ["Up", "↑"], ["Down", "↓"]])("abbreviates %s only for display", (direction, symbol) => {
    const binding = { code: `Arrow${direction}`, primary: true };
    expect(formatKeybinding(binding, "macos")).toBe(`⌘${symbol}`);
    expect(formatKeybinding({ ...binding, alt: true }, "other")).toBe(`Ctrl+Alt+${symbol}`);
    expect(ariaKeybinding(binding, "macos")).toBe(`Meta+Arrow${direction}`);
    expect(ariaKeybinding(binding, "other")).toBe(`Control+Arrow${direction}`);
    expect(shortcutHint(`Ctrl+B Alt+${direction}`)).toBe(`Ctrl+B Alt+${symbol}`);
    expect(shortcutHint(`Ctrl+B ${direction.toLowerCase()}`)).toBe(`Ctrl+B ${symbol}`);
  });

  it.each(["Alt+Arrows", "PageUp", "Ctrl+PageDown", "Ctrl+B %", "Ctrl+Shift+]"])("keeps %s intact", (text) => {
    expect(shortcutHint(text)).toBe(text);
  });

  it("formats punctuation keys", () => {
    expect(
      formatKeybinding(
        { code: "BracketRight", primary: true, shift: true },
        "other",
      ),
    ).toBe("Ctrl+Shift+]");
  });
});
