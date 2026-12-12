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

function renderShortcuts(platform: ShortcutPlatform = "macos") {
  const save = vi.fn();
  const close = vi.fn();
  const commands = NUMBERED_TAB_COMMAND_IDS.map((id, index) => ({
    id, category: "View", title: `Switch to Tab ${index + 1}`,
    enabled: false, settingsOnly: true, visibleInPalette: false, run: vi.fn(),
  }));
  render(<KeybindingsFlow commands={commands} document={document} path="/config/keybindings.json"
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
