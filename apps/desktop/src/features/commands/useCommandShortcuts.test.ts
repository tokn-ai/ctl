// @vitest-environment jsdom
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppCommand } from "./types";
import { isWebviewKeybinding, useCommandShortcuts } from "./useCommandShortcuts";

afterEach(cleanup);

function command(overrides: Partial<AppCommand> = {}): AppCommand {
  return {
    id: "test",
    category: "Test",
    title: "Test command",
    keybinding: { code: "KeyW", primary: true },
    enabled: true,
    run: vi.fn(),
    ...overrides,
  };
}

describe("webview command shortcuts", () => {
  it.each([
    ["vertical", "ArrowLeft", "ArrowUp"],
    ["vertical", "ArrowRight", "ArrowDown"],
    ["horizontal", "ArrowUp", "ArrowLeft"],
    ["horizontal", "ArrowDown", "ArrowRight"],
  ])("gives the focused %s pane divider priority for %s only along its axis", (orientation, along, across) => {
    const execute = vi.fn();
    const shortcut = (code: string, primary: boolean, alt: boolean, shift = false) =>
      command({ keybinding: { code, primary, alt, shift }, repeatable: true });
    const commands = [
      shortcut(along, false, true), shortcut(along, true, false), shortcut(across, false, true),
      shortcut(along, false, true, true), shortcut(along, true, true), command(),
    ];
    renderHook(() => useCommandShortcuts(commands, "other", execute));
    const divider = document.createElement("div");
    divider.setAttribute("role", "separator");
    divider.setAttribute("aria-orientation", orientation);
    divider.setAttribute("aria-disabled", "false");
    divider.dataset.dividerPath = "root.0";
    divider.tabIndex = 0;
    const received = vi.fn();
    divider.addEventListener("keydown", received);
    document.body.append(divider);
    const press = (key: string, modifiers: KeyboardEventInit) => {
      const event = new KeyboardEvent("keydown", { key, code: key, bubbles: true, cancelable: true, ...modifiers });
      divider.dispatchEvent(event);
      return event.defaultPrevented;
    };
    try {
      divider.focus();
      expect(press(along, { altKey: true })).toBe(false);
      expect(press(along, { altKey: true, repeat: true })).toBe(false);
      expect(press(along, { ctrlKey: true })).toBe(false);
      expect(received).toHaveBeenCalledTimes(3);
      expect(execute).not.toHaveBeenCalled();
      expect(press(across, { altKey: true })).toBe(true);
      expect(press(along, { altKey: true, shiftKey: true })).toBe(true);
      expect(press(along, { ctrlKey: true, altKey: true })).toBe(true);
      expect(press("KeyW", { ctrlKey: true })).toBe(true);
      divider.setAttribute("aria-disabled", "true");
      expect(press(along, { altKey: true })).toBe(true);
      expect(execute).toHaveBeenCalledTimes(5);
    } finally {
      divider.remove();
    }
  });

  it("keeps the sidebar divider's local scope even for arrows outside its resize axis", () => {
    const execute = vi.fn();
    const focus = command({ keybinding: { code: "ArrowDown", alt: true, primary: false } });
    renderHook(() => useCommandShortcuts([focus], "other", execute));
    const divider = document.createElement("div");
    divider.setAttribute("role", "separator");
    divider.setAttribute("aria-orientation", "vertical");
    divider.setAttribute("aria-controls", "workspace-sidebar");
    divider.dataset.localShortcuts = "";
    divider.tabIndex = 0;
    document.body.append(divider);
    try {
      divider.focus();
      const down = new KeyboardEvent("keydown", {
        key: "ArrowDown", code: "ArrowDown", altKey: true, bubbles: true, cancelable: true,
      });
      divider.dispatchEvent(down);
      expect(down.defaultPrevented).toBe(false);
      expect(execute).not.toHaveBeenCalled();
    } finally {
      divider.remove();
    }
  });

  it("repeats opted-in commands and consumes the held key at a disabled edge", () => {
    const execute = vi.fn();
    const focus = command({
      id: "pane.focus_right", repeatable: true,
      keybinding: { code: "ArrowRight", primary: false, alt: true },
    });
    const { rerender } = renderHook(({ enabled }) =>
      useCommandShortcuts([command(), { ...focus, enabled }], "other", execute),
    { initialProps: { enabled: true } });
    const input = document.createElement("textarea");
    const received = vi.fn();
    input.addEventListener("keydown", received);
    document.body.append(input);
    const press = (keys: KeyboardEventInit) => {
      const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...keys });
      input.dispatchEvent(event);
      return event.defaultPrevented;
    };
    try {
      const right = { code: "ArrowRight", altKey: true };
      expect(press(right)).toBe(true);
      expect(execute).toHaveBeenCalledExactlyOnceWith(focus);
      expect(press({ ...right, repeat: true })).toBe(true);
      rerender({ enabled: false });
      expect(press({ ...right, repeat: true })).toBe(true);
      expect(received).not.toHaveBeenCalled();
      expect(execute).toHaveBeenCalledTimes(2);
      input.dispatchEvent(new KeyboardEvent("keyup", { ...right, bubbles: true }));
      expect(press({ ...right, repeat: true })).toBe(false);
      expect(press({ code: "KeyW", ctrlKey: true })).toBe(true);
      expect(press({ code: "KeyW", ctrlKey: true, repeat: true })).toBe(true);
      expect(received).toHaveBeenCalledOnce();
      expect(execute).toHaveBeenCalledTimes(3);
    } finally {
      input.remove();
    }
  });

  it.each(["keyup", "blur", "fresh press"])("keeps a held Return to latest out of the shell until %s", (release) => {
    const latest = command({ id: "terminal.latest_output", keybinding: { code: "End", primary: true, shift: true } });
    const field = document.createElement("input");
    field.dataset.localShortcuts = latest.id;
    const shell = document.createElement("textarea");
    document.body.append(field, shell);
    const received = vi.fn();
    shell.addEventListener("keydown", received);
    const execute = vi.fn(() => shell.focus());
    const { rerender } = renderHook(({ enabled }) =>
      useCommandShortcuts([{ ...latest, enabled }], "other", execute),
    { initialProps: { enabled: true } });
    const press = (options: KeyboardEventInit) => document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "End", code: "End", bubbles: true, cancelable: true, ...options }),
    );
    try {
      field.focus();
      const shortcut = { ctrlKey: true, shiftKey: true };
      expect(press(shortcut)).toBe(false);
      expect(document.activeElement).toBe(shell);
      rerender({ enabled: false });
      expect(press({ ...shortcut, repeat: true })).toBe(false);
      expect(press({ repeat: true })).toBe(false);
      expect(received).not.toHaveBeenCalled();
      expect(execute).toHaveBeenCalledOnce();
      if (release === "keyup") shell.dispatchEvent(new KeyboardEvent("keyup", { code: "End", bubbles: true }));
      if (release === "blur") window.dispatchEvent(new Event("blur"));
      expect(press({ repeat: release !== "fresh press" })).toBe(true);
      expect(received).toHaveBeenCalledOnce();
    } finally {
      field.remove();
      shell.remove();
    }
  });

  it("leaves keys in local preview controls out of terminal command dispatch", () => {
    const execute = vi.fn();
    renderHook(() => useCommandShortcuts([command()], "other", execute));
    const preview = document.createElement("section");
    preview.dataset.localShortcuts = "";
    const content = document.createElement("div");
    preview.append(content);
    document.body.append(preview);
    const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, code: "KeyW", ctrlKey: true });
    content.dispatchEvent(event);
    expect(execute).not.toHaveBeenCalled();
    expect(event.defaultPrevented).toBe(false);
    preview.remove();
    window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, code: "KeyW", ctrlKey: true }));
    expect(execute).toHaveBeenCalledOnce();
  });

  it("leaves native macOS accelerators to the application menu", () => {
    const nativeCommand = command({ macosNativeKeybinding: true });

    expect(isWebviewKeybinding(nativeCommand, "macos")).toBe(false);
    expect(isWebviewKeybinding(nativeCommand, "other")).toBe(true);
    expect(isWebviewKeybinding(command(), "macos")).toBe(true);
  });

  it("allows only the named enabled command from a local control", () => {
    const execute = vi.fn();
    const ordinary = command();
    const latest = command({ id: "terminal.latest_output", keybinding: { code: "End", primary: true, shift: true } });
    const { rerender } = renderHook(({ enabled }) =>
      useCommandShortcuts([ordinary, { ...latest, enabled }], "other", execute),
    { initialProps: { enabled: true } });
    const input = document.createElement("input");
    input.dataset.localShortcuts = latest.id;
    document.body.append(input);
    try {
      const press = (code: string, shiftKey = false) => {
        const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, code, ctrlKey: true, shiftKey });
        input.dispatchEvent(event);
        return event.defaultPrevented;
      };
      expect(press("KeyW")).toBe(false);
      expect(press("End", true)).toBe(true);
      expect(execute).toHaveBeenCalledExactlyOnceWith(latest);
      rerender({ enabled: false });
      expect(press("End", true)).toBe(false);
      expect(execute).toHaveBeenCalledOnce();
    } finally {
      input.remove();
    }
  });
});
