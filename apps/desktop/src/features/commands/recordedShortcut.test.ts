import { describe, expect, it } from "vitest";
import { LocalizedError } from "../i18n/messages";
import { COMMAND_IDS } from "./commandIds";
import { matchesKeybinding } from "./keybindings";
import { parseKeybinding } from "./keymap";
import { prefixActionKey, prefixEventKey, prefixStroke } from "./prefixKeymap";
import { recordedShortcut } from "./recordedShortcut";

const stroke = {
  code: "KeyB",
  key: "b",
  ctrlKey: false,
  altKey: false,
  metaKey: false,
  shiftKey: false,
};

describe("recorded shortcuts", () => {
  it.each([
    ["macos", { code: "ArrowDown", key: "ArrowDown", metaKey: true }, "Primary+ArrowDown"],
    ["macos", { metaKey: true, altKey: true, shiftKey: true }, "Primary+Alt+Shift+B"],
    ["other", { code: "Digit1", key: "!", ctrlKey: true, shiftKey: true }, "Primary+Shift+1"],
    ["macos", { code: "KeyQ", key: "a", metaKey: true }, "Primary+Q"],
    ["other", { code: "BracketRight", key: "]", altKey: true }, "Alt+]"],
    ["macos", { code: "F12", key: "F12" }, "F12"],
    ["other", {}, "B"],
  ] as const)("round-trips %s app shortcuts through physical keys, %o", (platform, keys, expected) => {
    const event = { ...stroke, ...keys };
    const label = recordedShortcut(COMMAND_IDS.focus, event, platform);
    expect(label).toBe(expected);
    expect(matchesKeybinding(event, parseKeybinding(label)!, platform)).toBe(true);
  });

  it.each([
    ["macos", { ctrlKey: true }],
    ["macos", { ctrlKey: true, metaKey: true }],
    ["other", { metaKey: true, altKey: true }],
    ["other", { code: "Numpad1", key: "1" }],
    ["other", { code: "Left", key: "ArrowLeft" }],
    ["other", { code: "" }],
  ] as const)("rejects unrepresentable %s app input %o", (platform, keys) => {
    expect(() => recordedShortcut(COMMAND_IDS.focus, { ...stroke, ...keys }, platform))
      .toThrow(LocalizedError);
  });

  it.each(["macos", "other"] as const)("records the literal prefix on %s", (platform) => {
    const control = { ...stroke, ctrlKey: true };
    const alt = { ...stroke, altKey: true, key: "∫" };
    expect(recordedShortcut("prefix.key", control, platform)).toBe("Ctrl+B");
    expect(recordedShortcut("prefix.key", alt, platform)).toBe("Alt+B");
    expect(prefixStroke(recordedShortcut("prefix.key", alt, platform))).toMatchObject({
      code: "KeyB", altKey: true, ctrlKey: false,
    });
  });

  it.each([
    {},
    { metaKey: true, altKey: true },
    { shiftKey: true, ctrlKey: true },
    { ctrlKey: true, altKey: true },
    { ctrlKey: true, code: "Digit1", key: "1" },
  ])("rejects invalid prefix strokes %o", (keys) => {
    expect(() => recordedShortcut("prefix.key", { ...stroke, ...keys }, "macos"))
      .toThrow(/Ctrl\+letter/);
  });

  it.each([
    [{ key: "h" }, "H"],
    [{ key: "!", code: "Digit1", shiftKey: true }, "!"],
    [{ key: ":", code: "Semicolon", shiftKey: true }, ":"],
    [{ key: "ArrowLeft" }, "Left"],
    [{ key: "ArrowRight", ctrlKey: true }, "Ctrl+Right"],
    [{ key: "ArrowUp", altKey: true }, "Alt+Up"],
  ] as const)("matches prefix action characters and arrows %o", (keys, expected) => {
    const event = { ...stroke, ...keys };
    const label = recordedShortcut("prefix.pane.zoom", event, "macos");
    expect(label).toBe(expected);
    expect(prefixActionKey(label)).toBe(prefixEventKey(event));
  });

  it.each([
    { ctrlKey: true },
    { key: "ArrowUp", metaKey: true },
    { key: "ArrowUp", shiftKey: true },
    { key: "ArrowUp", ctrlKey: true, altKey: true },
    { key: "Left" },
    { key: "/" },
  ])("rejects unsupported prefix actions %o", (keys) => {
    expect(() => recordedShortcut("prefix.pane.zoom", { ...stroke, ...keys }, "other"))
      .toThrow(/arrow name/);
  });
});
