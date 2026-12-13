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
    const repeat = (keys: KeyboardEventInit) => {
      const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, repeat: true, ...keys });
      input.dispatchEvent(event);
      return event.defaultPrevented;
    };
    try {
      const right = { code: "ArrowRight", altKey: true };
      expect(repeat(right)).toBe(true);
      expect(execute).toHaveBeenCalledExactlyOnceWith(focus);
      rerender({ enabled: false });
      expect(repeat(right)).toBe(true);
      expect(received).not.toHaveBeenCalled();
      expect(repeat({ code: "KeyW", ctrlKey: true })).toBe(false);
      expect(received).toHaveBeenCalledOnce();
      expect(execute).toHaveBeenCalledOnce();
    } finally {
      input.remove();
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
