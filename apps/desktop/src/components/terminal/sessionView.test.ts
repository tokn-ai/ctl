// @vitest-environment jsdom
import { afterAll, afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Mock } from "vitest";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Terminal } from "@xterm/xterm";

const original_get_context = vi.hoisted(() => {
  const original = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  return original;
});

afterAll(() => { HTMLCanvasElement.prototype.getContext = original_get_context; });

let pane: HTMLElement;
let styles: HTMLStyleElement;
let terminal: Terminal;
let on_input: Mock<(data: string) => void>;

beforeEach(() => {
  vi.stubGlobal("OffscreenCanvas", class {
    getContext() {
      return { font: "", measureText: (text: string) => ({ width: text.length * 8, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 2 }) };
    }
  });
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 0));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
  vi.stubGlobal("matchMedia", () => ({ matches: false, addListener() {}, removeListener() {} }));
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
    return this.classList.contains("xterm-char-measure-element") ? (this.textContent?.length ?? 0) * 8 : 0;
  });
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(13);
  styles = document.createElement("style");
  // Vitest stubs CSS imports; apply the shipped styles to the real xterm DOM.
  const source_dir = dirname(fileURLToPath(import.meta.url));
  styles.textContent = readFileSync(resolve(source_dir, "../../../node_modules/@xterm/xterm/css/xterm.css"), "utf8") +
    readFileSync(resolve(source_dir, "sessionView.css"), "utf8");
  document.head.append(styles);
  pane = document.createElement("div");
  pane.className = "view-pane";
  document.body.append(pane);
  terminal = new Terminal({ cols: 20, rows: 6, scrollback: 100, fontSize: 13, lineHeight: 1.18 });
  terminal.open(pane);
  on_input = vi.fn();
  terminal.onData(on_input);
});

afterEach(() => {
  terminal.dispose();
  pane.remove();
  styles.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function bufferLines(): string[] {
  const buffer = terminal.buffer.active;
  return Array.from({ length: buffer.length }, (_, index) => buffer.getLine(index)?.translateToString(true) ?? "");
}

function expectVisibleRows(): void {
  const buffer = terminal.buffer.active;
  const rows = [...pane.querySelectorAll(".xterm-rows > div")];
  expect(rows).toHaveLength(terminal.rows);
  expect(rows.map((row) => row.textContent?.trimEnd())).toEqual(
    Array.from({ length: terminal.rows }, (_, index) => buffer.getLine(buffer.viewportY + index)?.translateToString(true) ?? ""),
  );
}

it("distinguishes a retained selection across text and blank cells without changing application colors", async () => {
  // jsdom applies screen media rules but doesn't evaluate contrast preferences.
  styles.textContent = styles.textContent!.replace(
    "@media (forced-colors: none) and (prefers-contrast: no-preference)", "@media screen",
  );
  const viewport = document.createElement("div");
  viewport.className = "view-viewport";
  const layout = document.createElement("div");
  layout.className = "view-panes";
  pane.before(viewport);
  viewport.append(layout);
  layout.append(pane);
  try {
    await new Promise<void>((resolve) => terminal.write("\x1b[?25l\x1b[48;2;14;62;92mtest\x1b[0m plain", resolve));
    await vi.waitFor(expectVisibleRows);
    const screen = pane.querySelector<HTMLElement>(".xterm-screen")!;
    const rows = screen.querySelector<HTMLElement>(".xterm-rows")!;
    const cell = rows.querySelector<HTMLElement>("span")!;
    const fill = (node: HTMLElement) => getComputedStyle(node).backgroundColor;
    const normal = fill(screen);
    const opacity = getComputedStyle(rows).opacity;
    expect(fill(cell)).toBe("rgb(14, 62, 92)");
    pane.dataset.active = "false";
    expect(fill(screen)).toBe(normal);
    expect(fill(viewport)).toBe(normal);
    layout.dataset.split = "true";
    expect(fill(screen)).not.toBe(normal);
    expect(fill(viewport)).toBe(fill(screen));
    expect(fill(cell)).toBe("rgb(14, 62, 92)");
    expect(getComputedStyle(rows).opacity).toBe(opacity);
    terminal.select(5, 0, 9);
    await vi.waitFor(() => expect(rows.querySelector(".xterm-decoration-top")).not.toBeNull());
    const selection = screen.querySelector<HTMLElement>(".xterm-selection div")!;
    const text = rows.querySelector<HTMLElement>(".xterm-decoration-top")!;
    const retained = fill(selection);
    expect(fill(text)).toBe(retained);
    const foreground = getComputedStyle(text).color;
    expect(fill(rows.querySelector<HTMLElement>("span")!)).toBe("rgb(14, 62, 92)");
    pane.dataset.active = "true";
    expect(fill(screen)).toBe(normal);
    expect(fill(selection)).not.toBe(retained);
    expect(fill(text)).toBe(fill(selection));
    expect(getComputedStyle(text).color).toBe(foreground);
    expect(terminal.getSelection()).toBe("plain");
    pane.dataset.active = "false";
    expect(fill(selection)).toBe(retained);
    delete layout.dataset.split;
    expect(fill(selection)).not.toBe(retained);
    layout.dataset.split = "true";
    pane.hidden = true;
    expect(fill(screen)).toBe(normal);
    expect(fill(selection)).not.toBe(retained);
    expect(on_input).not.toHaveBeenCalled();
  } finally {
    viewport.replaceWith(pane);
  }
});

it("hides the xterm 6 pane overlay after resizing while wheel scrolling retains correct rows", async () => {
  await new Promise<void>((resolve) => terminal.write(Array.from({ length: 30 }, (_, index) => `row ${index}`).join("\r\n"), resolve));
  terminal.resize(18, 4);
  await vi.waitFor(expectVisibleRows);
  const scrollbar = pane.querySelector<HTMLElement>(".xterm-scrollable-element > .scrollbar.vertical")!;
  expect(scrollbar).not.toBeNull();
  expect(terminal.buffer.active.baseY).toBeGreaterThan(0);
  expect(getComputedStyle(scrollbar).display).toBe("none");
  const lines = bufferLines();
  const initial_viewport = terminal.buffer.active.viewportY;
  const screen = pane.querySelector<HTMLElement>(".xterm-screen")!;
  screen.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: -120 }));
  await vi.waitFor(() => {
    expect(terminal.buffer.active.viewportY).toBeLessThan(initial_viewport);
    expectVisibleRows();
  });
  screen.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: 1200 }));
  await vi.waitFor(() => {
    expect(terminal.buffer.active.viewportY).toBe(terminal.buffer.active.baseY);
    expectVisibleRows();
  });
  expect(bufferLines()).toEqual(lines);
  expect(on_input).not.toHaveBeenCalled();
});

it("keeps the scrollbar policy scoped to session panes", () => {
  const scrollbar = pane.querySelector<HTMLElement>(".xterm-scrollable-element > .scrollbar.vertical")!;
  expect(getComputedStyle(scrollbar).display).toBe("none");
  pane.classList.remove("view-pane");
  expect(getComputedStyle(scrollbar).display).not.toBe("none");
});
