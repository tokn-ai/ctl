import { describe, expect, it } from "vitest";
import { COMMAND_IDS, NUMBERED_TAB_COMMAND_IDS, QUICK_INPUT_IDS } from "./commandIds";
import { resolvePrefix } from "./prefixKeymap";
import {
  defaultKeybindings,
  editableKeybinding,
  EMPTY_KEYBINDINGS,
  parseKeybinding,
  resolveKeymap,
} from "./keymap";
import type { KeybindingsDocument, TerminalPrefixSettings } from "../../lib/types";

function document(command_id: string, text: string): KeybindingsDocument {
  return {
    schema_version: 1,
    overrides: [{ command_id, keybinding: parseKeybinding(text) }],
  };
}

describe("configurable command keymap", () => {
  it.each(["macos", "other"] as const)("keeps view shortcuts editable on %s", (platform) => {
    for (const [id, key] of [
      [COMMAND_IDS.toggleSidebar, "Primary+Shift+S"],
      [COMMAND_IDS.increaseTextSize, "Primary+="],
      [COMMAND_IDS.decreaseTextSize, "Primary+-"],
      [COMMAND_IDS.resetTextSize, "Primary+0"],
    ]) {
      expect(editableKeybinding(resolveKeymap(EMPTY_KEYBINDINGS, platform).get(id))).toBe(key);
      const bindings = resolveKeymap(document(COMMAND_IDS.focus, key), platform);
      expect(bindings.has(id)).toBe(false);
      expect(bindings.get(COMMAND_IDS.focus)).toEqual(parseKeybinding(key));
    }
  });

  it("preserves platform defaults and supports overrides, unbinding, and reset", () => {
    expect(defaultKeybindings("macos").get(COMMAND_IDS.close)?.shift).toBe(
      false,
    );
    expect(defaultKeybindings("other").get(COMMAND_IDS.close)?.shift).toBe(
      true,
    );
    expect(
      resolveKeymap(
        document(COMMAND_IDS.close, "Primary+Shift+Y"),
        "macos",
      ).get(COMMAND_IDS.close),
    ).toEqual(parseKeybinding("Primary+Shift+Y"));
    expect(
      resolveKeymap(document(COMMAND_IDS.close, ""), "macos").has(
        COMMAND_IDS.close,
      ),
    ).toBe(false);
    expect(
      resolveKeymap(EMPTY_KEYBINDINGS, "macos").get(COMMAND_IDS.close)?.code,
    ).toBe("KeyE");
  });

  it.each([
    "Primary+Shift+E",
    "Alt+F12",
    "Escape",
    "Primary+1",
    "Alt+ArrowUp",
    "Alt+Minus",
    "Primary+\\",
    "Primary+=",
    "Alt+PageDown",
  ])("round-trips %s through the settings editor", (text) => {
    const binding = parseKeybinding(text)!;
    expect(parseKeybinding(editableKeybinding(binding))).toEqual(binding);
  });

  it.each([
    "Primary+Ctrl+E",
    "Alt+Option+E",
    "Shift+Shift+E",
    "Super+E",
    "Primary+",
    "F13",
    "Tab",
  ])("rejects unsupported or ambiguous input %s", (text) => {
    expect(() => parseKeybinding(text)).toThrow();
  });

  it("rejects conflicts, unknown commands, duplicate overrides, and unsafe terminal keys", () => {
    expect(() =>
      resolveKeymap(document(COMMAND_IDS.close, "Primary+Shift+N"), "other"),
    ).toThrow(/already assigned/);
    expect(() =>
      resolveKeymap(
        document(QUICK_INPUT_IDS.cancel, "Primary+Shift+N"),
        "other",
      ),
    ).toThrow(/already assigned/);
    expect(() => resolveKeymap(document("unknown", "Alt+F2"), "other")).toThrow(
      /Unknown/,
    );
    const duplicate = document(COMMAND_IDS.close, "Alt+F2");
    duplicate.overrides.push(...duplicate.overrides);
    expect(() => resolveKeymap(duplicate, "other")).toThrow(/duplicate/);
    expect(() =>
      resolveKeymap(document(COMMAND_IDS.close, "E"), "other"),
    ).toThrow(/terminal typing/);
    expect(() =>
      resolveKeymap(document(COMMAND_IDS.close, "Primary+Q"), "macos"),
    ).toThrow(/reserved/);
  });

  it("can assign previously unbound app and dialog commands without changing defaults", () => {
    const settings = document(COMMAND_IDS.refreshSessions, "Alt+F2");
    const original = JSON.stringify(settings);
    expect(
      resolveKeymap(settings, "other").has(COMMAND_IDS.refreshSessions),
    ).toBe(true);
    expect(
      resolveKeymap(
        document(QUICK_INPUT_IDS.accept, "Primary+Enter"),
        "other",
      ).has(QUICK_INPUT_IDS.accept),
    ).toBe(true);
    expect(JSON.stringify(settings)).toBe(original);
    expect(defaultKeybindings("other").has(COMMAND_IDS.refreshSessions)).toBe(
      false,
    );
  });

  it.each(["macos", "other"] as const)("lets users assign unbound view shortcuts on %s", (platform) => {
    for (const id of [
      COMMAND_IDS.nextUnseenTab, COMMAND_IDS.toggleFocusMode, COMMAND_IDS.sessionDetails, COMMAND_IDS.showActiveSession,
    ]) {
      expect(defaultKeybindings(platform).has(id)).toBe(false);
      const settings = document(id, "Alt+F2");
      expect(resolveKeymap(settings, platform).get(id)).toEqual(parseKeybinding("Alt+F2"));
    }
  });

  it.each(["macos", "other"] as const)("keeps direct pane navigation opt-in and independent of the prefix on %s", (platform) => {
    const directions = [
      [COMMAND_IDS.focusPaneLeft, "Left"],
      [COMMAND_IDS.focusPaneRight, "Right"],
      [COMMAND_IDS.focusPaneUp, "Up"],
      [COMMAND_IDS.focusPaneDown, "Down"],
    ] as const;
    const settings: KeybindingsDocument = {
      schema_version: 1,
      overrides: directions.map(([command_id, key]) => ({ command_id, keybinding: parseKeybinding(`Alt+${key}`) })),
      prefix: { key: "Ctrl+A", bindings: [{ command_id: COMMAND_IDS.focusPaneLeft, key: "H" }] },
    };
    const defaults = defaultKeybindings(platform);
    const direct = resolveKeymap(settings, platform);
    const prefix = resolvePrefix(settings, direct, platform);
    for (const [id, key] of directions) {
      expect(defaults.has(id)).toBe(false);
      expect(direct.get(id)).toEqual(parseKeybinding(`Alt+${key}`));
      expect(prefix.bindings.get(id)).toBe(id === COMMAND_IDS.focusPaneLeft ? "H" : key);
    }
  });

  it.each(["macos", "other"] as const)("keeps the last-used tab shortcuts independent and editable on %s", (platform) => {
    const direct = resolveKeymap(EMPTY_KEYBINDINGS, platform);
    expect(editableKeybinding(direct.get(COMMAND_IDS.lastUsedTab))).toBe("Primary+Shift+B");
    expect(resolvePrefix(EMPTY_KEYBINDINGS, direct, platform).bindings.get(COMMAND_IDS.lastUsedTab)).toBe("B");
    const settings = document(COMMAND_IDS.focus, "Primary+Shift+B");
    settings.prefix = { key: "Ctrl+A", bindings: [{ command_id: "pane.split_right", key: "b" }] };
    const assigned = resolveKeymap(settings, platform);
    expect(assigned.has(COMMAND_IDS.lastUsedTab)).toBe(false);
    const prefix = resolvePrefix(settings, assigned, platform);
    expect(prefix.bindings.has(COMMAND_IDS.lastUsedTab)).toBe(false);
    expect(prefix.bindings.get("pane.split_right")).toBe("b");
    expect(prefix.bindings.get("pane.previous")).toBe("L");
  });

  it("yields the terminate pane shortcut to custom X bindings in the same prefix mode", () => {
    const custom: TerminalPrefixSettings["bindings"] = [];
    const bindings = () => resolvePrefix({
      schema_version: 1, overrides: [], prefix: { key: "Ctrl+B", bindings: custom },
    }, new Map(), "other").bindings;
    expect(bindings().get("pane.terminate")).toBe("X");
    custom.push({ command_id: "pane.move_down", key: "x" });
    expect(bindings().get("pane.terminate")).toBe("X");
    custom.push({ command_id: "pane.zoom", key: "x" });
    expect(bindings().has("pane.terminate")).toBe(false);
    expect(bindings().get("pane.zoom")).toBe("x");
    custom.push({ command_id: "pane.terminate", key: "X" });
    expect(bindings).toThrow(/already assigned/);
  });

  it("gives an existing assignment precedence over the tab switcher's default", () => {
    const settings = document(COMMAND_IDS.focus, "Primary+Shift+O");
    const bindings = resolveKeymap(settings, "macos");
    expect(bindings.get(COMMAND_IDS.focus)).toEqual(parseKeybinding("Primary+Shift+O"));
    expect(bindings.has(COMMAND_IDS.switchTab)).toBe(false);
    settings.overrides.push(...document(COMMAND_IDS.switchTab, "Primary+Shift+O").overrides);
    expect(() => resolveKeymap(settings, "macos")).toThrow(/already assigned/);
  });

  it.each(["macos", "other"] as const)("assigns the nine tab positions to the number row on %s", (platform) => {
    const bindings = resolveKeymap(EMPTY_KEYBINDINGS, platform);
    NUMBERED_TAB_COMMAND_IDS.forEach((id, index) => {
      expect(bindings.get(id)).toEqual({ code: `Digit${index + 1}`, primary: true, shift: platform === "other" });
    });
  });

  it.each(["macos", "other"] as const)("keeps custom shortcuts and prefix actions when loading tab defaults on %s", (platform) => {
    const modifier = platform === "macos" ? "Primary" : "Primary+Shift";
    const settings = document(COMMAND_IDS.focus, `${modifier}+2`);
    settings.prefix = { key: "Ctrl+A", bindings: [{ command_id: "pane.zoom", key: "3" }] };
    settings.overrides.push(...document("tab.select_1", `${modifier}+4`).overrides);
    settings.overrides.push(...document("tab.select_9", "").overrides);
    const bindings = resolveKeymap(settings, platform);
    expect(bindings.get(COMMAND_IDS.focus)).toEqual(parseKeybinding(`${modifier}+2`));
    expect(bindings.get("tab.select_1")).toEqual(parseKeybinding(`${modifier}+4`));
    expect(bindings.has("tab.select_2")).toBe(false);
    expect(bindings.get("tab.select_3")?.code).toBe("Digit3");
    expect(bindings.has("tab.select_4")).toBe(false);
    expect(bindings.has("tab.select_9")).toBe(false);
    const prefix = resolvePrefix(settings, bindings, platform);
    expect(prefix.label).toBe("Ctrl+A");
    expect(prefix.bindings.get("pane.zoom")).toBe("3");

    settings.overrides.push(...document("tab.select_2", `${modifier}+2`).overrides);
    expect(() => resolveKeymap(settings, platform)).toThrow(/already assigned/);
  });

  it("uses the platform Find shortcut and preserves an existing assignment", () => {
    expect(defaultKeybindings("macos").get(COMMAND_IDS.findTerminal)).toMatchObject({ code: "KeyF", primary: true, shift: false });
    expect(defaultKeybindings("other").get(COMMAND_IDS.findTerminal)).toMatchObject({ code: "KeyF", primary: true, shift: true });
    const bindings = resolveKeymap(document(COMMAND_IDS.focus, "Primary+F"), "macos");
    expect(bindings.get(COMMAND_IDS.focus)).toEqual(parseKeybinding("Primary+F"));
    expect(bindings.has(COMMAND_IDS.findTerminal)).toBe(false);
  });

  it("defaults Reopen Closed Tab to Cmd+Shift+T while keeping both New Tab shortcuts", () => {
    const macos = resolveKeymap(EMPTY_KEYBINDINGS, "macos");
    expect(macos.get(COMMAND_IDS.reopenClosedTab)).toMatchObject({ code: "KeyT", primary: true, shift: true });
    expect(macos.get(COMMAND_IDS.newTab)).toMatchObject({ code: "KeyT", primary: true, shift: false });
    const other = resolveKeymap(EMPTY_KEYBINDINGS, "other");
    expect(other.has(COMMAND_IDS.reopenClosedTab)).toBe(false);
    expect(other.get(COMMAND_IDS.newTab)).toMatchObject({ code: "KeyT", primary: true, shift: true });
    expect(resolveKeymap(document(COMMAND_IDS.reopenClosedTab, "Alt+F2"), "other").get(COMMAND_IDS.reopenClosedTab))
      .toEqual(parseKeybinding("Alt+F2"));
  });

  it("keeps an existing Cmd+Shift+T assignment ahead of the new default", () => {
    const settings = document(COMMAND_IDS.focus, "Primary+Shift+T");
    const bindings = resolveKeymap(settings, "macos");
    expect(bindings.get(COMMAND_IDS.focus)).toEqual(parseKeybinding("Primary+Shift+T"));
    expect(bindings.has(COMMAND_IDS.reopenClosedTab)).toBe(false);
  });
});
