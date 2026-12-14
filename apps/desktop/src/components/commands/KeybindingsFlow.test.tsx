// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { NUMBERED_TAB_COMMAND_IDS } from "../../features/commands/commandIds";
import type { ShortcutPlatform } from "../../features/commands/types";
import { KeybindingsFlow } from "./KeybindingsFlow";
import type { KeybindingsDocument } from "../../lib/types";
afterEach(cleanup);
const document: KeybindingsDocument = { schema_version: 1, overrides: [{ command_id: "session.close", keybinding: null }] };
function setup(settings = document) {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<KeybindingsFlow commands={[]} document={settings} path="/config/keybindings.json" error={null} platform="other" onSave={save} onClose={vi.fn()} />);
  return save;
}
it("saves a literal configurable prefix without changing app shortcuts", async () => {
  const save = setup();
  fireEvent.click(screen.getByRole("option", { name: /Terminal prefix/ }));
  fireEvent.change(screen.getByLabelText("Shortcut"), { target: { value: "Ctrl+A" } });
  fireEvent.click(screen.getByRole("button", { name: "Save shortcut" }));
  await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith({ ...document, prefix: { key: "Ctrl+A", bindings: [] } }));
});
it("reports action conflicts without writing settings", async () => {
  const save = setup();
  fireEvent.click(screen.getByRole("option", { name: /Prefix · Zoom pane/ }));
  fireEvent.change(screen.getByLabelText("Shortcut"), { target: { value: "V" } });
  fireEvent.click(screen.getByRole("button", { name: "Save shortcut" }));
  expect((await screen.findByRole("alert")).textContent).toContain("already assigned");
  expect(save).not.toHaveBeenCalled();
});
it("applies the tmux-style preset without removing existing app shortcuts", async () => {
  const save = setup();
  fireEvent.click(screen.getByRole("option", { name: /Use tmux-style prefix preset/ }));
  await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith({ ...document, prefix: { key: "Ctrl+B", bindings: [{ command_id: "pane.split_right", key: "%" }, { command_id: "pane.split_below", key: '"' }] } }));
});

function shortcutSearch() {
  const dialog = screen.getByRole("dialog", { name: "Keyboard shortcuts" });
  return within(dialog).getByRole<HTMLInputElement>("combobox", { name: "Search shortcuts" });
}

function renderShortcuts(platform: ShortcutPlatform = "macos", settings = document) {
  const save = vi.fn();
  const close = vi.fn();
  const commands = NUMBERED_TAB_COMMAND_IDS.map((id, index) => ({
    id, category: "View", title: `Switch to Tab ${index + 1}`,
    enabled: false, settingsOnly: true, visibleInPalette: false, run: vi.fn(),
  }));
  render(<KeybindingsFlow commands={commands} document={settings} path="/config/keybindings.json"
    error={null} platform={platform} onSave={save} onClose={close} />);
  return { user: userEvent.setup(), search: shortcutSearch(), save, close };
}

it("restores shortcut search, selection and focus after returning from the editor", async () => {
  const { user, search, save, close } = renderShortcuts();
  expect(window.document.activeElement).toBe(search);
  await user.type(search, "Switch to Tab");
  expect(screen.getAllByRole("option")).toHaveLength(NUMBERED_TAB_COMMAND_IDS.length);
  await user.keyboard("{ArrowDown}{ArrowDown}{ArrowUp}");
  const second = screen.getByRole("option", { name: /Switch to Tab 2/, selected: true });
  expect(search.getAttribute("aria-activedescendant")).toBe(second.id);
  expect(window.document.activeElement).toBe(search);
  await user.keyboard("{Enter}");
  const editor = screen.getByRole("dialog", { name: "Keyboard shortcut — Switch to Tab 2" });
  expect(within(editor).getByRole("textbox", { name: "Shortcut" })).toHaveProperty("value", "Primary+2");
  await user.click(within(editor).getByRole("button", { name: "Previous step" }));

  const restored = shortcutSearch();
  expect(window.document.activeElement).toBe(restored);
  expect(restored.value).toBe("Switch to Tab");
  expect(screen.getAllByRole("option")).toHaveLength(NUMBERED_TAB_COMMAND_IDS.length);
  const selected = screen.getByRole("option", { name: /Switch to Tab 2/, selected: true });
  expect(restored.getAttribute("aria-activedescendant")).toBe(selected.id);
  expect(save).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
});

it.each([
  ["macos", "⌘2"],
  ["macos", "cmd 2"],
  ["other", "Ctrl+Shift+2"],
] as const)("finds a numbered tab shortcut on %s by its key combination %s", async (platform, query) => {
  const { user, search } = renderShortcuts(platform);
  await user.type(search, query);
  expect(screen.getAllByRole("option")).toHaveLength(1);
  expect(screen.getByRole("option", { selected: true }).textContent).toContain("Switch to Tab 2");
});

it("ignores Enter with no matching shortcuts and closes on Escape", async () => {
  const { user, search, save, close } = renderShortcuts();
  await user.type(search, "absent shortcut{Enter}");
  expect(screen.getByRole("status").textContent).toBe("No matching shortcuts");
  expect(screen.queryByRole("option")).toBeNull();
  expect(search.getAttribute("aria-activedescendant")).toBeNull();
  expect(window.document.activeElement).toBe(search);
  expect(save).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
  await user.keyboard("{Escape}");
  expect(close).toHaveBeenCalledOnce();
});

async function editSecondTabShortcut(settings = document) {
  const picker = renderShortcuts("macos", settings);
  await picker.user.click(screen.getByRole("option", { name: /Switch to Tab 2/ }));
  const field = screen.getByRole<HTMLInputElement>("textbox", { name: "Shortcut" });
  return { ...picker, field };
}

it("cancels recording with Escape without losing an edited draft or dismissing the dialog", async () => {
  const { user, field, save, close } = await editSecondTabShortcut();
  fireEvent.change(field, { target: { value: "Alt+F3" } });
  await user.click(screen.getByRole("button", { name: "Record shortcut" }));
  expect(window.document.activeElement).toBe(field);
  await user.keyboard("{Escape}");
  expect(screen.getByRole("textbox", { name: "Shortcut" })).toHaveProperty("value", "Alt+F3");
  expect(screen.getByRole("button", { name: "Record shortcut" })).toBeTruthy();
  expect(close).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

it("records Command+Shift+Y as a portable app shortcut and saves only on request", async () => {
  const { user, field, save } = await editSecondTabShortcut();
  await user.click(screen.getByRole("button", { name: "Record shortcut" }));
  expect(window.document.activeElement).toBe(field);
  fireEvent.keyDown(field, { code: "KeyY", key: "Y", metaKey: true, shiftKey: true });
  expect(field.value).toBe("Primary+Shift+Y");
  expect(save).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Save shortcut" }));
  expect(save).toHaveBeenCalledExactlyOnceWith({
    ...document,
    overrides: [...document.overrides, {
      command_id: NUMBERED_TAB_COMMAND_IDS[1],
      keybinding: { code: "KeyY", primary: true, shift: true, alt: false },
    }],
  });
});

it("blocks a conflicting manual shortcut before submission and lets the user disable it", async () => {
  const { user, field, save } = await editSecondTabShortcut();
  fireEvent.change(field, { target: { value: "Primary+T" } });
  expect(screen.getByRole("alert").textContent).toContain("already assigned");
  expect(screen.getByRole("button", { name: "Save shortcut" })).toHaveProperty("disabled", true);
  fireEvent.keyDown(field, { key: "Enter", code: "Enter" });
  expect(save).not.toHaveBeenCalled();

  await user.click(screen.getByRole("button", { name: "Disable" }));
  expect(field.value).toBe("");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(save).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Save shortcut" }));
  expect(save).toHaveBeenCalledExactlyOnceWith({
    ...document,
    overrides: [...document.overrides, { command_id: NUMBERED_TAB_COMMAND_IDS[1], keybinding: null }],
  });
});

it("previews the default tab shortcut and removes only its override on save", async () => {
  const { user, field, save } = await editSecondTabShortcut({
    ...document,
    overrides: [...document.overrides, {
      command_id: NUMBERED_TAB_COMMAND_IDS[1], keybinding: { code: "F2", alt: true, primary: false },
    }],
  });
  expect(field.value).toBe("Alt+F2");
  await user.click(screen.getByRole("button", { name: "Reset to default" }));
  expect(field.value).toBe("Primary+2");
  expect(save).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Save shortcut" }));
  expect(save).toHaveBeenCalledExactlyOnceWith(document);
});

it("records a literal Ctrl+A terminal prefix on non-macOS platforms", async () => {
  const { user, save } = renderShortcuts("other");
  await user.click(screen.getByRole("option", { name: /Terminal prefix/ }));
  await user.click(screen.getByRole("button", { name: "Record shortcut" }));
  const field = screen.getByRole<HTMLInputElement>("textbox", { name: "Shortcut" });
  fireEvent.keyDown(field, { code: "KeyA", key: "a", ctrlKey: true });
  expect(field.value).toBe("Ctrl+A");
  expect(save).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Save shortcut" }));
  expect(save).toHaveBeenCalledExactlyOnceWith({ ...document, prefix: { key: "Ctrl+A", bindings: [] } });
});

it("ignores modifier presses, composition and held keys, then cancels recording on focus loss", async () => {
  const { user, field, save, close } = await editSecondTabShortcut();
  await user.click(screen.getByRole("button", { name: "Record shortcut" }));
  fireEvent.keyDown(field, { key: "Meta", code: "MetaLeft", metaKey: true });
  fireEvent.keyDown(field, { key: "y", code: "KeyY", isComposing: true });
  fireEvent.keyDown(field, { key: "y", code: "KeyY", metaKey: true, repeat: true });
  expect(field.readOnly).toBe(true);
  expect(screen.getByRole("button", { name: "Save shortcut" })).toHaveProperty("disabled", true);
  fireEvent(window, new Event("blur"));
  expect(field.readOnly).toBe(false);
  expect(field.value).toBe("Primary+2");
  expect(save).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
});

it("does not replay a held key into the manual field after recording", async () => {
  const { user, field, save } = await editSecondTabShortcut();
  await user.click(screen.getByRole("button", { name: "Record shortcut" }));
  const chord = { key: "y", code: "KeyY", metaKey: true };
  fireEvent.keyDown(field, chord);
  expect(fireEvent.keyDown(field, { ...chord, repeat: true })).toBe(false);
  fireEvent.keyUp(field, chord);
  expect(fireEvent.keyDown(field, { ...chord, repeat: true })).toBe(true);
  expect(save).not.toHaveBeenCalled();
});
