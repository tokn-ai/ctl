import { expect, it } from "vitest";
import { COMMAND_IDS, NUMBERED_TAB_COMMAND_IDS } from "./commandIds";
import { EMPTY_KEYBINDINGS, resolveKeymap } from "./keymap";
import { previewShortcut } from "./shortcutDraft";

const choices = [
  { id: COMMAND_IDS.newShell, title: "New Shell", bound: true, detail: "⌘⇧N" },
  { id: COMMAND_IDS.newTab, title: "New Tab", bound: true, detail: "⌘T" },
  { id: NUMBERED_TAB_COMMAND_IDS[0], title: "First tab", bound: true, detail: "⌘1" },
];

it.each([
  [COMMAND_IDS.newShell, "Primary+T", "New Tab"],
  [COMMAND_IDS.newTab, "Primary+Shift+N", "New Shell"],
])("names the other action regardless of the order of %s in the keymap", (id, key, command) => {
  const draft = previewShortcut(EMPTY_KEYBINDINGS, id, key, "macos", choices);
  expect(draft.error).toMatchObject({ id: "shortcuts.occupied_binding", values: { command } });
  expect(draft.document).toBeUndefined();
});

it("warns before displacing a numbered tab default and restores it when the override is removed", () => {
  const draft = previewShortcut(EMPTY_KEYBINDINGS, COMMAND_IDS.newShell, "Primary+1", "macos", choices);
  expect(draft.warning).toMatchObject({ values: { command: "First tab", key: "⌘1" } });
  expect(resolveKeymap(draft.document!, "macos").has(NUMBERED_TAB_COMMAND_IDS[0])).toBe(false);
  const reset = previewShortcut(draft.document!, COMMAND_IDS.newShell, null, "macos", choices);
  expect(reset.document).toEqual(EMPTY_KEYBINDINGS);
  expect(reset.label).toBe("⌘⇧N");
  expect(reset.warning).toBeUndefined();
});

it.each([
  ["Primary+Q", "shortcuts.reserved_binding"],
  ["A", "shortcuts.requires_modifier"],
])("rejects unsafe app shortcut %s before Save", (value, id) => {
  const draft = previewShortcut(EMPTY_KEYBINDINGS, COMMAND_IDS.newShell, value, "macos", choices);
  expect(draft.error).toMatchObject({ id });
  expect(draft.document).toBeUndefined();
});

it("keeps arrow names in the editor while previewing symbols for direct and prefix keys", () => {
  const direct = previewShortcut(EMPTY_KEYBINDINGS, COMMAND_IDS.latestOutput, null, "macos", []);
  expect(direct).toMatchObject({ value: "Primary+ArrowDown", label: "⌘↓" });
  const prefix = previewShortcut(EMPTY_KEYBINDINGS, "prefix.pane.resize_left", null, "macos", []);
  expect(prefix).toMatchObject({ value: "Ctrl+Left", label: "Ctrl+←" });
});

it("distinguishes a disabled prefix action from its reset, keeping unrelated bindings", () => {
  const prefix = { key: "Ctrl+A", bindings: [{ command_id: "pane.split_right", key: "%" }] };
  const document = { ...EMPTY_KEYBINDINGS, prefix };
  const disabled = previewShortcut(document, "prefix.pane.zoom", "", "other", []);
  expect(disabled.document?.prefix?.bindings).toContainEqual({ command_id: "pane.zoom", key: null });
  const reset = previewShortcut(disabled.document!, "prefix.pane.zoom", null, "other", []);
  expect(reset.document).toEqual(document);
  expect(reset.value).toBe("Z");
  expect(reset.label).toBe("Z");
});
