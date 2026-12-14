// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ActionMenu } from "./ActionMenu";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("action menu", () => {
  beforeEach(() => {
    vi.stubGlobal("innerWidth", 800);
    vi.stubGlobal("innerHeight", 600);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(230);
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(180);
  });

  it.each([
    { x: 120, y: 90, left: 124, top: 94 },
    { x: 790, y: 90, left: 556, top: 94 },
    { x: 120, y: 590, left: 124, top: 406 },
    { x: 790, y: 590, left: 556, top: 406 },
    { x: 0, y: 0, left: 4, top: 4 },
  ])("positions a context menu beside client point ($x, $y)", ({ x, y, left, top }) => {
    const trigger = render(<textarea />).getByRole("textbox");
    trigger.getBoundingClientRect = () => new DOMRect(400, 300, 8, 16);
    const close = vi.fn();
    render(<ActionMenu label="Pane" trigger={trigger} point={{ x, y }} on_close={close}
      actions={[{ title: "Copy", run: vi.fn() }]} />);
    const menu = screen.getByRole("menu");
    expect(menu.style.left).toContain(`clamp(8px, ${left}px,`);
    expect(menu.style.top).toContain(`clamp(8px, ${top}px,`);
    fireEvent.keyDown(screen.getByRole("menuitem"), { key: "Escape" });
    expect(close).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(trigger);
  });

  it("pages by the rendered height to an available action and keeps Enter on the visible row", async () => {
    const user = userEvent.setup();
    const run = vi.fn();
    const close = vi.fn();
    const trigger = render(<button />).getByRole("button");
    render(<ActionMenu label="Session" trigger={trigger} on_close={close} actions={[
      { title: "Rename", run: vi.fn() },
      { title: "New shell here", detail: "Last known folder", run: vi.fn() },
      { title: "Copy path", run },
      { title: "Reconnect", disabled: true, run: vi.fn() },
      { title: "Close tab", run: vi.fn() },
      { title: "Terminate", danger: true, run: vi.fn() },
    ]} />);
    const menu = screen.getByRole("menu");
    const rows = screen.getAllByRole("menuitem");
    menu.getBoundingClientRect = () => new DOMRect(10, 20, 180, 120);
    rows.forEach((row, i) => {
      const top = [0, 30, 85, 115, 145, 197][i];
      row.getBoundingClientRect = () => new DOMRect(10, 20 + top - menu.scrollTop, 180, i === 1 ? 55 : 30);
    });
    expect(document.activeElement).toBe(rows[0]);
    await user.keyboard("{PageDown}");
    expect(document.activeElement).toBe(rows[2]);
    expect(menu.scrollTop).toBe(85);
    await user.keyboard("{PageDown}{PageDown}");
    expect(document.activeElement).toBe(rows[5]);
    await user.keyboard("{PageUp}");
    expect(document.activeElement).toBe(rows[2]);
    await user.keyboard("{PageUp}{PageUp}");
    expect(document.activeElement).toBe(rows[0]);
    expect(menu.scrollTop).toBe(0);
    expect(close).not.toHaveBeenCalled();
    await user.keyboard("{PageDown}{Enter}");
    expect(run).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(trigger);
  });

  it("pages from a pointer-opened menu without letting modified keys change the target", () => {
    const trigger = render(<button />).getByRole("button");
    render(<ActionMenu label="Pane" trigger={trigger} initial_focus="menu" on_close={vi.fn()} actions={[
      { title: "Copy", disabled: true, run: vi.fn() },
      { title: "Paste", run: vi.fn() },
      { title: "Select all", run: vi.fn() },
      { title: "Split", run: vi.fn() },
    ]} />);
    const menu = screen.getByRole("menu");
    menu.getBoundingClientRect = () => new DOMRect(10, 20, 200, 100);
    const rows = screen.getAllByRole("menuitem");
    rows.forEach((row, i) => {
      row.getBoundingClientRect = () => new DOMRect(10, 20 + i * 30 - menu.scrollTop, 200, 30);
    });
    expect(document.activeElement).toBe(menu);
    for (const modifier of ["altKey", "ctrlKey", "metaKey", "shiftKey", "isComposing"]) {
      expect(fireEvent.keyDown(menu, { key: "PageDown", [modifier]: true })).toBe(true);
    }
    expect(document.activeElement).toBe(menu);
    expect(fireEvent.keyDown(menu, { key: "PageDown" })).toBe(false);
    expect(document.activeElement).toBe(rows[2]);
    expect(menu.scrollTop).toBe(0);
    expect(fireEvent.keyDown(rows[2], { key: "PageDown" })).toBe(false);
    expect(document.activeElement).toBe(rows[3]);
    menu.focus();
    expect(fireEvent.keyDown(menu, { key: "PageUp" })).toBe(false);
    expect(document.activeElement).toBe(rows[1]);
  });

  it("refits a growing menu above the pointer without moving keyboard focus", () => {
    let resize!: () => void;
    const disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resize = callback; }
      observe() {}
      disconnect = disconnect;
    });
    const trigger = render(<textarea />).getByRole("textbox");
    const { unmount } = render(<ActionMenu label="Pane" trigger={trigger} point={{ x: 100, y: 380 }}
      actions={[{ title: "Copy", run: vi.fn() }, { title: "Select all", run: vi.fn() }]} on_close={vi.fn()} />);
    const menu = screen.getByRole("menu");
    expect(menu.style.top).toContain("384px");
    const second = screen.getByRole("menuitem", { name: "Select all" });
    second.focus();
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(250);
    resize();
    expect(menu.style.top).toContain("126px");
    expect(document.activeElement).toBe(second);
    unmount();
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it("still aligns a button menu with the end of its owning row", () => {
    const trigger = render(<div><button>Actions</button></div>).getByRole("button");
    const row = trigger.parentElement!;
    row.getBoundingClientRect = () => new DOMRect(300, 540, 250, 40);
    render(<ActionMenu label="Row" trigger={trigger} anchor={row} align="end" on_close={vi.fn()}
      actions={[{ title: "Rename", run: vi.fn() }]} />);
    const menu = screen.getByRole("menu");
    expect(menu.style.left).toContain("320px");
    expect(menu.style.top).toContain("356px");
  });

  it.each([
    ["Enter", "Enter"], ["Enter", "NumpadEnter"], ["Escape", "Escape"],
  ])("keeps held %s (%s) out of the invoking control after dismissal", (key, code) => {
    const input = render(<textarea />).getByRole("textbox");
    const action = vi.fn();
    const { unmount } = render(<ActionMenu label="Pane" trigger={input} on_close={() => {}}
      actions={[{ title: "Copy", run: action }]} />);
    const row = screen.getByRole("menuitem");
    const stroke = { key, code };
    expect(fireEvent.keyDown(row, stroke)).toBe(key !== "Escape");
    if (key !== "Escape") fireEvent.click(row);
    unmount();
    expect(document.activeElement).toBe(input);
    expect(fireEvent.keyDown(input, { ...stroke, repeat: true })).toBe(false);
    expect(fireEvent.keyDown(input, { key: "a", code: "KeyA", repeat: true })).toBe(true);
    fireEvent.keyUp(input, stroke);
    expect(fireEvent.keyDown(input, stroke)).toBe(true);
    expect(action).toHaveBeenCalledTimes(key === "Escape" ? 0 : 1);
  });

  it("allows the browser to activate Space on release while blocking repeats", () => {
    const action = vi.fn();
    const trigger = render(<button />).getByRole("button");
    render(<ActionMenu label="Pane" trigger={trigger} on_close={() => {}}
      actions={[{ title: "Copy", run: action }]} />);
    const row = screen.getByRole("menuitem");
    const stroke = { key: " ", code: "Space" };
    expect(fireEvent.keyDown(row, stroke)).toBe(true);
    expect(fireEvent.keyDown(row, { ...stroke, repeat: true })).toBe(false);
    expect(action).not.toHaveBeenCalled();
    expect(fireEvent.keyUp(row, stroke)).toBe(true);
    fireEvent.click(row);
    expect(action).toHaveBeenCalledOnce();
  });

  it("keeps display hints separate from active menu shortcuts across live updates", () => {
    const trigger = render(<textarea />).getByRole("textbox");
    const split = vi.fn();
    const copy = vi.fn();
    const rename = vi.fn();
    const close = vi.fn();
    const menu = () => <ActionMenu label="Pane" trigger={trigger} point={{ x: 100, y: 200 }} on_close={close}
      actions={[
        { title: "Split", shortcut_label: "Ctrl+B %", run: split },
        { title: "Copy", shortcut_label: "⌘C", run: copy },
        { title: "Rename", shortcut: { label: "R", aria: "R", local_key: "r" }, run: rename },
      ]} />;
    const { rerender } = render(menu());
    const [first, second, third] = screen.getAllByRole("menuitem");
    expect(first.querySelector("kbd")?.textContent).toBe("Ctrl+B %");
    expect(first.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(second.querySelector("kbd")?.textContent).toBe("⌘C");
    expect(second.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(third.querySelector("kbd")?.textContent).toBe("R");
    expect(third.getAttribute("aria-keyshortcuts")).toBe("R");
    expect(fireEvent.keyDown(first, { key: "%" })).toBe(true);
    fireEvent.keyDown(first, { key: "ArrowDown" });
    rerender(menu());
    expect(document.activeElement).toBe(second);
    expect(fireEvent.keyDown(second, { key: "c", metaKey: true })).toBe(true);
    expect(close).not.toHaveBeenCalled();
    expect(split).not.toHaveBeenCalled();
    expect(copy).not.toHaveBeenCalled();
    expect(fireEvent.keyDown(second, { key: "r" })).toBe(false);
    expect(rename).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(trigger);
  });
});
