// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ShellStateSummary } from "../../lib/types";
import { PanePicker } from "./PanePicker";

afterEach(cleanup);

const shell: ShellStateSummary = {
  shell_type: "zsh", cwd: "/work/project/web", cwd_display: "~/project/web",
  running_command: "  pnpm dev  ", prompt_phase: "running", tui_hint: "inline",
  revision: "1", observed_sequence: "1",
};

describe("pane picker details", () => {
  it.each(["list", "spatial"])("distinguishes same-name panes by activity and folder in %s mode", (mode) => {
    const viewport = document.createElement("div");
    viewport.getBoundingClientRect = () => new DOMRect(0, 0, 280, 140);
    const canvas = document.createElement("div");
    canvas.className = "view-panes";
    canvas.getBoundingClientRect = () => new DOMRect(0, 0, 280, 96);
    viewport.append(canvas);
    const panes = [
      { terminal_id: "first", left: 0, top: 0, width: 17, height: 6, visible: true },
      { terminal_id: "second", left: 18, top: 0, width: 17, height: 6, visible: true },
    ];
    const names = new Map([["first", "Build"], ["second", "Build"]]);
    const shells = new Map<string, ShellStateSummary>([
      ["second", { ...shell, prompt_phase: "at_prompt", cwd: "/work/api", cwd_display: null }],
      ["first", shell],
    ]);
    const select = vi.fn();
    render(<PanePicker panes={panes} names={names} shells={shells} focused="second"
      viewport={mode === "spatial" ? viewport : null} cell={{ width: 8, height: 16 }}
      on_select={select} on_cancel={vi.fn()} />);

    expect(screen.getByRole("dialog").classList.contains(`is-${mode}`)).toBe(true);
    const first = screen.getByRole("button", { name: /1 Build.*pnpm dev.*web.*17 × 6/ });
    const second = screen.getByRole("button", { name: /2 Build.*zsh.*api.*17 × 6.*Current/, current: true });
    expect(first.querySelector(".directory-label")?.textContent).toBe("~/project/web");
    expect(first.querySelector("bdi[title]")?.getAttribute("title")).toBe("pnpm dev");
    expect(second.querySelector(".directory-label")?.textContent).toBe("/work/api");
    expect(second.textContent).not.toContain("pnpm dev");
    expect(document.activeElement).toBe(second);
    fireEvent.click(first);
    expect(select).toHaveBeenCalledExactlyOnceWith("first");
  });

  it("aligns badges with a vertically centered grid while panning horizontally", () => {
    const viewport = document.createElement("div");
    viewport.getBoundingClientRect = () => new DOMRect(80, 30, 500, 240);
    const canvas = document.createElement("div");
    canvas.className = "view-panes";
    canvas.getBoundingClientRect = () => new DOMRect(80 - viewport.scrollLeft, 54, 648, 192);
    viewport.append(canvas);
    const panes = [
      { terminal_id: "first", left: 0, top: 0, width: 40, height: 12, visible: true },
      { terminal_id: "second", left: 41, top: 0, width: 40, height: 12, visible: true },
    ];
    render(<PanePicker panes={panes} names={new Map()} focused="second"
      viewport={viewport} cell={{ width: 8, height: 16 }} on_select={vi.fn()} on_cancel={vi.fn()} />);
    const first = screen.getByRole("button", { name: /Pane 1/ });
    const second = screen.getByRole("button", { name: /Pane 2/ });
    expect(first.style.top).toBe("54px");
    expect(second.style.left).toBe("408px");
    expect(second.style.width).toBe("172px");
    viewport.scrollLeft = 80;
    fireEvent.scroll(viewport);
    expect(first.style.width).toBe("240px");
    expect(second.style.left).toBe("328px");
    expect(second.style.top).toBe("54px");
    expect(second.style.width).toBe("252px");
  });

  it("drops outdated details on exit without losing keyboard selection or repeating the pane name", () => {
    const panes = [
      { terminal_id: "first", left: 0, top: 0, width: 40, height: 20, visible: true },
      { terminal_id: "second", left: 41, top: 0, width: 40, height: 20, visible: true },
    ];
    const props = {
      panes, names: new Map([["first", "pnpm dev"]]), shells: new Map([["first", shell]]),
      focused: "second", viewport: null, cell: { width: 8, height: 16 }, on_select: vi.fn(), on_cancel: vi.fn(),
    };
    const mounted = render(<PanePicker {...props} />);
    const second = screen.getByRole("button", { name: /Pane 2.*Current/ });
    fireEvent.keyDown(second, { key: "ArrowUp" });
    const first = screen.getByRole("button", { name: /pnpm dev.*web/ });
    expect(first.textContent?.match(/pnpm dev/g)).toHaveLength(1);
    mounted.rerender(<PanePicker {...props} exited={new Set(["first"])} />);
    expect(document.activeElement).toBe(first);
    expect(first.textContent).toContain("Exited");
    expect(first.querySelector(".directory-label")).toBeNull();
    fireEvent.keyDown(first, { key: "Enter" });
    expect(props.on_select).toHaveBeenCalledExactlyOnceWith("first");
  });
});

function picker(count: number, exited?: ReadonlySet<string>) {
  const panes = Array.from({ length: count }, (_, index) => ({
    terminal_id: `term-${index + 1}`, left: index * 11, top: 0, width: 10, height: 20, visible: true,
  }));
  const select = vi.fn();
  const cancel = vi.fn();
  render(<PanePicker panes={panes} names={new Map()} focused="term-2" viewport={null} exited={exited}
    cell={{ width: 8, height: 16 }} on_select={select} on_cancel={cancel} />);
  const press = (key: string, extra?: KeyboardEventInit) => fireEvent.keyDown(document.activeElement!, { key, ...extra });
  return { select, cancel, press };
}

describe("numbered pane list", () => {
  it.each(["1", "Enter"])("keeps held %s out of the selected terminal", (key) => {
    const { press, select } = picker(2);
    press(key);
    expect(select).toHaveBeenCalledOnce();
    cleanup();
    const { getByRole } = render(<textarea />);
    const input = getByRole("textbox");
    expect(fireEvent.keyDown(input, { key, repeat: true })).toBe(false);
    fireEvent.keyUp(input, { key });
    expect(fireEvent.keyDown(input, { key, repeat: true })).toBe(true);
  });

  it("identifies exited panes independently of the arrow highlight and the current pane", () => {
    const { press, select } = picker(3, new Set(["term-1"]));
    const retained = screen.getByRole("button", { name: /Pane 1.*Exited/ });
    press("ArrowUp");
    expect(document.activeElement).toBe(retained);
    expect(screen.getByRole("button", { current: true }).textContent).toContain("Pane 2");
    press("Enter");
    expect(select).toHaveBeenCalledExactlyOnceWith("term-1");
  });

  it("keeps the current pane marked as the keyboard highlight moves", () => {
    const { press, select } = picker(3);
    const buttons = screen.getAllByRole("button", { name: /Pane \d/ });
    expect(document.activeElement).toBe(buttons[1]);
    press("ArrowUp");
    expect(document.activeElement).toBe(buttons[0]);
    expect(buttons[1].getAttribute("aria-current")).toBe("true");
    press("Enter");
    expect(select).toHaveBeenCalledExactlyOnceWith("term-1");
  });

  it("waits for a second digit when needed and allows correcting the selection", () => {
    const { press, select } = picker(12);
    press("1");
    expect(select).not.toHaveBeenCalled();
    expect(screen.getByText("Press Enter for pane 1 or keep typing")).toBeTruthy();
    press("Backspace");
    expect(document.activeElement?.getAttribute("aria-current")).toBe("true");
    press("1");
    press("2");
    expect(select).toHaveBeenCalledExactlyOnceWith("term-12");
  });

  it("ignores modified, composing, held and invalid digits and accepts a shorter number with Enter", () => {
    const { press, select } = picker(10);
    press("4", { ctrlKey: true });
    press("2", { isComposing: true });
    press("2", { repeat: true });
    press("0");
    press("1");
    press("Enter");
    expect(select).toHaveBeenCalledExactlyOnceWith("term-1");
  });
});
