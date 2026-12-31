// @vitest-environment jsdom
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Terminal, type ILink, type ILinkProvider } from "@xterm/xterm";
import { XtermRenderer } from "./XtermRenderer";
import type { SessionSummary, TerminalSize } from "../../lib/types";

const original_get_context = vi.hoisted(() => {
  // xterm's import-time CSS color fallback permits a missing canvas context.
  const original = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  return original;
});

afterAll(() => { HTMLCanvasElement.prototype.getContext = original_get_context; });

const size: TerminalSize = { columns: 20, rows: 2, pixel_width: null, pixel_height: null };
const encoder = new TextEncoder();
let container: HTMLElement;
let renderer: XtermRenderer;
let terminals: Terminal[];
let link_providers: Map<Terminal, ILinkProvider[]>;
let on_input: ReturnType<typeof vi.fn<(data: Uint8Array, terminal_reply?: boolean) => void>>;
let on_open_link: ReturnType<typeof vi.fn<(url: string) => void>>;
let on_copy_text: ReturnType<typeof vi.fn<(text: string) => void>>;

function measurable(element: HTMLElement): boolean {
  return element.isConnected && !element.closest("[hidden]") &&
    ![element, ...ancestors(element)].some((candidate) => candidate.style.display === "none");
}

function ancestors(element: HTMLElement): HTMLElement[] {
  const result: HTMLElement[] = [];
  for (let parent = element.parentElement; parent; parent = parent.parentElement) result.push(parent);
  return result;
}

beforeEach(() => {
  terminals = [];
  link_providers = new Map();
  on_input = vi.fn();
  on_open_link = vi.fn();
  on_copy_text = vi.fn();
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  const register = Terminal.prototype.registerLinkProvider;
  vi.spyOn(Terminal.prototype, "registerLinkProvider").mockImplementation(function (this: Terminal, provider: ILinkProvider) {
    link_providers.set(this, [...(link_providers.get(this) ?? []), provider]);
    return register.call(this, provider);
  });
  const open = Terminal.prototype.open;
  vi.spyOn(Terminal.prototype, "open").mockImplementation(function (this: Terminal, parent: HTMLElement) {
    terminals.push(this);
    open.call(this, parent);
  });
  // Exercise xterm's real DOM renderer. Canvas glyph metrics remain available
  // while DOM WidthCache measurements require a connected, laid-out element.
  vi.stubGlobal("OffscreenCanvas", class {
    getContext() {
      return { font: "", measureText: (text: string) => ({ width: text.length * 8, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 2 }) };
    }
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 0));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
  vi.stubGlobal("matchMedia", () => ({ matches: false, addListener() {}, removeListener() {} }));
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
    return this.classList.contains("xterm-char-measure-element") && measurable(this) ? (this.textContent?.length ?? 0) * 8 : 0;
  });
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) { return measurable(this) ? 13 : 0; });
  container = document.createElement("div");
  document.body.append(container);
  renderer = new XtermRenderer(container, on_input, size, on_open_link, on_copy_text);
});

afterEach(async () => {
  renderer.dispose();
  await Promise.resolve();
  container.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function rowContainer(): HTMLElement {
  return container.querySelector<HTMLElement>(".xterm-rows")!;
}

function expectMeasuredSpacing(rows: HTMLElement): void {
  const glyphs = [...rows.querySelectorAll<HTMLElement>("span")].filter((span) => span.textContent?.trim());
  expect(glyphs.length).toBeGreaterThan(0);
  expect(rows.style.letterSpacing).toBe("0px");
  for (const span of glyphs) expect(span.style.letterSpacing || rows.style.letterSpacing).toBe("0px");
}

function activeTerminal(owner_container: HTMLElement = container): Terminal {
  return terminals.find((terminal) => terminal.element && owner_container.contains(terminal.element))!;
}

function expectVisibleRows(): void {
  const terminal = activeTerminal();
  const buffer = terminal.buffer.active;
  expect([...rowContainer().children].map((row) => row.textContent?.trimEnd())).toEqual(
    Array.from({ length: terminal.rows }, (_, index) => (buffer.getLine(buffer.viewportY + index)?.translateToString(true) ?? "").trimEnd()),
  );
}

function linksAt(terminal: Terminal, line: number): ILink[] {
  const links: ILink[] = [];
  for (const provider of link_providers.get(terminal) ?? []) provider.provideLinks(line, (found) => links.push(...found ?? []));
  return links;
}

function terminalMouse(terminal: Terminal) {
  const element = terminal.element!;
  const screen = element.querySelector<HTMLElement>(".xterm-screen")!;
  const width = parseFloat(screen.style.width);
  const height = parseFloat(screen.style.height);
  element.style.padding = "0px";
  screen.style.padding = "0px";
  vi.spyOn(element, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, width, height));
  vi.spyOn(screen, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, width, height));
  return (type: string, column: number, row = 1, init: MouseEventInit = {}) => {
    screen.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true,
      clientX: (column - 0.5) * width / terminal.cols, clientY: (row - 0.5) * height / terminal.rows, ...init }));
  };
}

function expectLocalSelection(terminal: Terminal): void {
  expect(terminal.element!.querySelector(".terminal-selection-overlay")).not.toBeNull();
  expect(terminal.element!.querySelectorAll(".terminal-selection-rect").length).toBeGreaterThan(0);
  expect(terminal.hasSelection()).toBe(false);
}

function expectNoSelection(terminal: Terminal): void {
  expect(terminal.element!.querySelector(".terminal-selection-overlay")).toBeNull();
  expect(terminal.hasSelection()).toBe(false);
}

describe("retained terminal content", () => {
  it("distinguishes automatic cursor reports from a paste of the same bytes", async () => {
    await renderer.write(encoder.encode("\x1b[6n"), "4", "0");
    const report = "\x1b[1;1R";
    expect(on_input).toHaveBeenLastCalledWith(encoder.encode(report), true);
    activeTerminal().paste(report);
    expect(on_input).toHaveBeenLastCalledWith(encoder.encode(report));
  });

  it("scrolls by line, page and boundary without losing a selection or sending input", async () => {
    await renderer.resize({ ...size, rows: 4 });
    const lines = Array.from({ length: 12 }, (_, index) => `line ${index}`);
    await renderer.write(encoder.encode(lines.join("\r\n")), "1", "0");
    const terminal = activeTerminal();
    terminal.select(0, 8, 6);
    expect(terminal.buffer.active.viewportY).toBe(8);

    // A page in xterm keeps one row of context.
    for (const [key, row] of [
      ["ArrowUp", 7], ["PageUp", 4], ["Home", 0], ["ArrowUp", 0],
      ["ArrowDown", 1], ["PageDown", 4], ["End", 8], ["ArrowDown", 8],
    ] as const) {
      expect(renderer.scrollOutput(key)).toBe(true);
      expect(terminal.buffer.active.viewportY).toBe(row);
      expect(terminal.getSelection()).toBe("line 8");
    }
    expect(on_input).not.toHaveBeenCalled();
  });

  it.each(["End", "jump", "scroll back"])("keeps a deliberate %s during a clipped preview", async (action) => {
    const history = Array.from({ length: 12 }, (_, index) => `line ${index}`);
    const payload = encoder.encode("live");
    const empty = new Uint8Array();
    await renderer.restoreCheckpoint(size, history, payload, empty, "0");
    activeTerminal().scrollToTop();
    const preview = action === "scroll back" ? history.slice(-3) : [];
    await renderer.restoreCheckpoint(size, preview, payload, empty, "0", "snapshot");
    if (action === "jump") renderer.jumpToLatestOutput();
    else if (action === "End") renderer.scrollOutput("End");
    else {
      renderer.scrollOutput("ArrowDown");
      renderer.scrollOutput("ArrowUp");
    }
    expect(await renderer.syncHistory({ snapshot_id: "snapshot", rows: history.map((text) => ({ text, wrapped: false })) })).toBe(true);
    const buffer = activeTerminal().buffer.active;
    expect(buffer.viewportY).toBe(history.length - preview.length);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("declines unrelated keys and scrolling without an active adapter", async () => {
    await renderer.write(encoder.encode("first\r\nsecond\r\nthird"), "1", "0");
    expect(renderer.scrollOutput("Enter")).toBe(false);
    expect(activeTerminal().buffer.active.viewportY).toBe(1);
    renderer.dispose();
    expect(renderer.scrollOutput("Home")).toBe(false);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("retains readable content after the safe replay cursor is invalidated", async () => {
    expect(renderer.hasContent()).toBe(false);
    await renderer.resize(size);
    expect(renderer.hasContent()).toBe(false);
    await renderer.write(encoder.encode("last known screen"), "17", "0");
    renderer.invalidateResumeSequence();
    expect(renderer.resumeSequence()).toBeNull();
    expect(renderer.hasContent()).toBe(true);
    expect(activeTerminal().buffer.active.getLine(0)?.translateToString(true)).toBe("last known screen");
    await renderer.recreate(size);
    expect(renderer.hasContent()).toBe(false);
  });

  it("reports content for each cached session independently of the selected tab", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "background", name: "background",
      status: "running", terminal_size: size, next_sequence: "0" };
    const background = renderer.sessionRenderer(session);
    await background.restoreCheckpoint(size, [], encoder.encode("cached background"), new Uint8Array(), "0");
    background.invalidateResumeSequence();
    expect(background.hasContent?.()).toBe(true);
    expect(renderer.hasContent()).toBe(false);
    renderer.selectSession(session);
    expect(renderer.hasContent()).toBe(true);
    expect(renderer.resumeSequence()).toBeNull();
  });

  it("keeps inline history completion with the pane that restored it", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "background", name: "background",
      status: "running", terminal_size: size, next_sequence: "0" };
    const background = renderer.sessionRenderer(session);
    const lines = Array.from({ length: 80 }, (_, index) => `history ${index}`);
    await background.restoreCheckpoint(size, lines, encoder.encode("live"), new Uint8Array(), "0");
    const pending = background.pendingHistory?.();
    expect(renderer.pendingHistory()).toBeNull();
    expect(await pending).toBe(true);
    renderer.selectSession(session);
    expect(renderer.pendingHistory()).toBe(pending);
    expect(activeTerminal().buffer.normal.getLine(0)?.translateToString(true)).toBe("history 0");
  });

  it("disposes the visible terminal when its last tab is pruned", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "closed", name: "closed",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    const scoped = renderer.sessionRenderer(session);
    await scoped.write(encoder.encode("old output"), "10", "0");
    const terminal = activeTerminal();
    const dispose = vi.spyOn(terminal, "dispose");

    renderer.retainSessions(new Set());
    scoped.cancelHistory?.();
    scoped.invalidateResumeSequence();
    await scoped.write(encoder.encode("late output"), "21", "10");
    await vi.waitFor(() => expect(dispose).toHaveBeenCalledOnce());
    expect(container.querySelector(".xterm")).toBeNull();
    expect(scoped.hasContent?.()).toBe(false);
    expect(renderer.resumeSequence()).toBeNull();

    renderer.selectSession(session);
    await scoped.write(encoder.encode("more stale output"), "38", "21");
    expect(renderer.hasContent()).toBe(false);
    expect(activeTerminal()).not.toBe(terminal);
  });

  it("does not recreate xterm from a stale handle after renderer disposal", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "disposed", name: "disposed",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    const scoped = renderer.sessionRenderer(session);
    const stop_observing = scoped.observeDimensions(vi.fn());
    const disconnect = vi.spyOn(ResizeObserver.prototype, "disconnect");
    renderer.dispose();
    stop_observing();
    expect(disconnect).toHaveBeenCalledTimes(2);
    const opened = terminals.length;

    scoped.cancelHistory?.();
    scoped.invalidateResumeSequence();
    scoped.activateSession(session);
    scoped.adoptSession(session);
    await scoped.restoreCheckpoint(size, [], encoder.encode("late checkpoint"), new Uint8Array(), "0");
    expect(scoped.historyBytes?.()).toBeNull();
    expect(terminals).toHaveLength(opened);
    expect(container.querySelector(".xterm")).toBeNull();
  });
});

describe("terminal links", () => {
  function enableFileLinks() {
    renderer.dispose();
    const on_file = vi.fn();
    renderer = new XtermRenderer(container, on_input, size, on_open_link, on_copy_text, on_file);
    return on_file;
  }

  it.each(["src/main.rs#L10", "src/main.rs:10"])("opens %s when clicking its wrapped line number", async (text) => {
    const on_file = enableFileLinks();
    await renderer.write(encoder.encode(`source: ${text}: error`), "1", "0");
    const terminal = activeTerminal();
    expect(linksAt(terminal, 2).map((link) => link.text)).toEqual([text]);
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2, 2);
    mouse("mousedown", 2, 2, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 2, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({ path: "src/main.rs", line: 10, column: null });
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it("opens the Markdown heading when clicking the wrapped end of a section link", async () => {
    const on_file = enableFileLinks();
    const text = "docs/engine.md#one-game-and-several-ui-clients";
    await renderer.write(encoder.encode(text), "1", "0");
    const terminal = activeTerminal();
    for (const row of [1, 2, 3]) expect(linksAt(terminal, row).map((link) => link.text)).toEqual([text]);
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2, 2);
    mouse("mousedown", 2, 2, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 2, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({
      path: "docs/engine.md", anchor: "one-game-and-several-ui-clients", line: null, column: null,
    });
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it("detects wrapped file paths after wide characters and uses the shared modifier gesture", async () => {
    const on_file = enableFileLinks();
    await renderer.write(encoder.encode("界 (src/terminal/main.rs:12:3),"), "1", "0");
    const terminal = activeTerminal();
    for (const row of [1, 2]) expect(linksAt(terminal, row).map(({ text, range }) => ({ text, range }))).toEqual([
      { text: "src/terminal/main.rs:12:3", range: { start: { x: 5, y: 1 }, end: { x: 9, y: 2 } } },
    ]);
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 6);
    mouse("mousedown", 6, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 6, 1, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({ path: "src/terminal/main.rs", line: 12, column: 3 });
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it.each([
    ["src/", "terminal/", "src/terminal/main.rs"],
    ["C:\\src\\", "terminal\\", "C:\\src\\terminal\\main.rs"],
  ])("previews one path across padded hard lines starting with %s", async (start, middle, path) => {
    const on_file = enableFileLinks();
    const output = [`  ${start}  `, `    ${middle}  `, "    main.rs:12:3  "].join("\r\n");
    await renderer.write(encoder.encode(output), "1", "0");

    const terminal = activeTerminal();
    for (const line of [1, 2, 3]) {
      expect(terminal.buffer.active.getLine(line - 1)?.isWrapped).toBe(false);
      expect(linksAt(terminal, line).map((link) => link.text)).toEqual([`${path}:12:3`]);
    }
    const mouse = terminalMouse(terminal);
    // The middle and final rows are visible. Their margins belong to the terminal.
    for (const [column, row] of [[15, 1], [3, 2]]) {
      mouse("mousemove", column, row);
      mouse("mousedown", column, row, { metaKey: true, buttons: 1 });
      mouse("mouseup", column, row, { metaKey: true });
    }
    expect(on_file).not.toHaveBeenCalled();
    mouse("mousemove", 6, 2);
    mouse("mousedown", 6, 2, { metaKey: true, buttons: 1 });
    mouse("mouseup", 6, 2, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({ path, line: 12, column: 3 });
  });

  it.each([
    {
      name: "a printed break after a filename separator without padding",
      output: "src/terminal-\r\nselection.ts",
      path: "src/terminal-selection.ts", wraps: [false, false],
    },
    {
      name: "a printed break in a filename with a line fragment",
      output: "src/termi\r\n  nal.rs#L10:",
      path: "src/terminal.rs#L10", wraps: [false, false],
    },
    {
      name: "a soft wrap padded on both sides",
      output: "src/components/".padEnd(size.columns) + "  main.rs:2",
      path: "src/components/main.rs:2", wraps: [false, true],
    },
    {
      name: "a basename split by a padded newline between two soft-wrapped fragments",
      output: "src/terminal-selection-render  \r\n  er-regression-test.ts:9",
      path: "src/terminal-selection-renderer-regression-test.ts:9", wraps: [false, true, false, true],
    },
  ])("recovers $name", async ({ output, path, wraps }) => {
    enableFileLinks();
    await renderer.write(encoder.encode(output), "1", "0");
    const terminal = activeTerminal();
    for (const [index, wrapped] of wraps.entries()) {
      expect(terminal.buffer.active.getLine(index)?.isWrapped).toBe(wrapped);
      expect(linksAt(terminal, index + 1).map((link) => link.text)).toEqual([path]);
    }
  });

  it("keeps independent file paths separate and stops at blank lines and prose", async () => {
    enableFileLinks();
    const lines = ["src/first.rs", "  src/second.rs", "src/", "", "  after.md", "src/", "  build completed", "  report.md",
      "src/", "  ~/docs/readme.md", "src/Makefile", "  other.md"];
    await renderer.write(encoder.encode(lines.join("\r\n")), "1", "0");

    const terminal = activeTerminal();
    const links = lines.map((_, index) => linksAt(terminal, index + 1).map((link) => link.text));
    expect(links).toEqual([["src/first.rs"], ["src/second.rs"], ["src/"], [], ["after.md"], ["src/"], [], ["report.md"],
      ["src/"], ["~/docs/readme.md"], ["src/Makefile"], ["other.md"]]);
  });

  it("stops at the ends of a full scrollback buffer", async () => {
    enableFileLinks();
    const terminal = activeTerminal();
    terminal.options.scrollback = 1;
    await renderer.write(encoder.encode("discard\r\n  oldest.md\r\nprose\r\nnewest/"), "1", "0");
    expect(terminal.buffer.active.length).toBe(3);
    expect(linksAt(terminal, 1).map((link) => link.text)).toEqual(["oldest.md"]);
    expect(linksAt(terminal, 3).map((link) => link.text)).toEqual(["newest/"]);
  });

  it("preserves spaces inside a quoted filename at a natural wrap", async () => {
    enableFileLinks();
    const path = "src/long_directory  spaces.md";
    await renderer.write(encoder.encode(`"${path}"`), "1", "0");

    const terminal = activeTerminal();
    expect(terminal.buffer.active.getLine(1)?.isWrapped).toBe(true);
    for (const line of [1, 2]) expect(linksAt(terminal, line).map((link) => link.text)).toEqual([path]);
  });

  it("routes HTML through the originating pane only on a modified click", async () => {
    const on_file = enableFileLinks();
    await renderer.write(encoder.encode("index.html"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    expect(terminal.element!.title).toBe("Cmd-click to open\nindex.html");
    mouse("mousedown", 2, 1, { buttons: 1 });
    mouse("mouseup", 2);
    expect(on_file).not.toHaveBeenCalled();
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({ path: "index.html", line: null, column: null });
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it("previews OSC 8 file URLs on the owning terminal without sending them to a browser", async () => {
    const on_file = enableFileLinks();
    await renderer.write(encoder.encode("\u001b]8;;file://terminal-host/work/a%20b.rs#L9\u0007Open source\u001b]8;;\u0007"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_file).toHaveBeenCalledExactlyOnceWith({ path: "/work/a b.rs", line: 9, column: null });
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it("detects naturally wrapped URLs with wide Unicode prefixes and surrounding punctuation", async () => {
    const url = "https://example.com/docs?q=one#part";
    await renderer.write(encoder.encode(`界 (${url}),`), "1", "0");
    const terminal = activeTerminal();
    expect(terminal.buffer.active.getLine(1)?.isWrapped).toBe(true);
    for (const line of [1, 2]) {
      expect(linksAt(terminal, line).map(({ text, range }) => ({ text, range }))).toEqual([
        { text: url, range: { start: { x: 5, y: 1 }, end: { x: 19, y: 2 } } },
      ]);
    }
    // The final punctuation wraps again and scrolls the first URL row away.
    // Clicking its continuation must account for the viewport's buffer offset.
    expect(terminal.buffer.active.viewportY).toBe(1);
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_open_link).toHaveBeenCalledExactlyOnceWith(url);
    terminal.scrollToTop();
    mouse("mousemove", 2, 2);
    mouse("mousedown", 2, 2, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 2, { metaKey: true });
    expect(on_open_link).toHaveBeenCalledTimes(2);
  });

  it("keeps ordinary text selection over detected URLs", async () => {
    await renderer.write(encoder.encode("https://example.com"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    mouse("mousedown", 2, 1, { buttons: 1, detail: 1 });
    mouse("mousemove", 8, 1, { buttons: 1 });
    mouse("mouseup", 8);
    expect(terminal.getSelection().length).toBeGreaterThan(0);
    expect(on_open_link).not.toHaveBeenCalled();
  });

  it("uses the same modifier gesture for live OSC 8 links", async () => {
    const url = "https://example.com/details";
    await renderer.write(encoder.encode(`\u001b]8;;${url}\u0007Details\u001b]8;;\u0007`), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    expect(terminal.element!.title).toBe(`Cmd-click to open\n${url}`);
    mouse("mousedown", 2, 1, { buttons: 1 });
    mouse("mouseup", 2);
    expect(on_open_link).not.toHaveBeenCalled();
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_open_link).toHaveBeenCalledExactlyOnceWith(url);
  });

  it.each([1000, 1002, 1003])("consumes Cmd-click without sending PTY mouse reports in mode %s", async (mode) => {
    const url = "https://example.com";
    await renderer.write(encoder.encode(`${url}\u001b[?${mode}h\u001b[?1006h`), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    expect(terminal.element!.title).toContain(url);
    on_input.mockClear();
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mousemove", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_open_link).toHaveBeenCalledExactlyOnceWith(url);
    expect(on_input).not.toHaveBeenCalled();
    mouse("mousedown", 2, 1, { buttons: 1 });
    mouse("mouseup", 2);
    expect(on_input.mock.calls.map(([data]) => new TextDecoder().decode(data))).toEqual(["\u001b[<0;2;1M", "\u001b[<0;2;1m"]);
    expect(on_open_link).toHaveBeenCalledOnce();
  });

  it("installs links on recreated and staged history adapters and releases the previous adapter", async () => {
    const original = activeTerminal();
    await renderer.recreate(size);
    expect(activeTerminal()).not.toBe(original);
    const url = "https://example.com";
    await renderer.restoreCheckpoint(size, [], encoder.encode(url), new Uint8Array(), "0", "links");
    const previous = activeTerminal();
    const dispose = vi.spyOn(previous, "dispose");
    expect(await renderer.syncHistory({ snapshot_id: "links", rows: [{ text: url, wrapped: false }] })).toBe(true);
    const terminal = activeTerminal();
    expect(terminal).not.toBe(previous);
    expect(dispose).toHaveBeenCalledOnce();
    expect(linksAt(terminal, 1).map((link) => link.text)).toEqual([url]);
    expect(linksAt(terminal, 2).map((link) => link.text)).toEqual([url]);
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 2);
    mouse("mousedown", 2, 1, { metaKey: true, buttons: 1 });
    mouse("mouseup", 2, 1, { metaKey: true });
    expect(on_open_link).toHaveBeenCalledExactlyOnceWith(url);
  });
});

describe("terminal context menu", () => {
  it("reports the active input and current mouse mode without disturbing a selection", async () => {
    await renderer.write(encoder.encode("selected"), "1", "0");
    const terminal = activeTerminal();
    terminal.select(0, 0, 8);
    expect(renderer.contextMenuTarget()?.input).toBe(terminal.textarea);
    expect(renderer.contextMenuTarget()?.mouse_tracking).toBe(false);
    expect(terminal.getSelection()).toBe("selected");
    await renderer.write(encoder.encode("\u001b[?1002h"), "2", "1");
    expect(renderer.contextMenuTarget()?.mouse_tracking).toBe(true);
    await renderer.write(encoder.encode("\u001b[?1002l"), "3", "2");
    expect(renderer.contextMenuTarget()?.mouse_tracking).toBe(false);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("lets xterm normalize newlines and honor bracketed paste mode", async () => {
    const input = renderer.contextMenuTarget()!.input;
    renderer.focus();
    expect(renderer.pasteText("one\ntwo\r\n", input)).toBe(true);
    await renderer.write(encoder.encode("\u001b[?2004h"), "1", "0");
    expect(renderer.pasteText("three\n四", input)).toBe(true);
    expect(on_input.mock.calls.map(([data]) => new TextDecoder().decode(data))).toEqual([
      "one\rtwo\r", "\u001b[200~three\r四\u001b[201~",
    ]);
  });

  it("keeps a cached tab's mouse mode and pending paste out of the newly focused tab", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "one", name: "one",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    await renderer.write(encoder.encode("\u001b[?1003h"), "1", "0");
    renderer.focus();
    const input = renderer.contextMenuTarget()!.input;
    renderer.selectSession({ ...session, session_id: "two", name: "two" });
    renderer.focus();
    expect(input.isConnected).toBe(true);
    expect(renderer.contextMenuTarget()?.input).toBe(document.activeElement);
    expect(renderer.contextMenuTarget()?.mouse_tracking).toBe(false);
    expect(renderer.pasteText("stale", input)).toBe(false);
    expect(on_input).not.toHaveBeenCalled();
    renderer.selectSession(session);
    expect(renderer.contextMenuTarget()?.input).toBe(input);
    expect(renderer.contextMenuTarget()?.mouse_tracking).toBe(true);
  });

  it("rejects a stale paste when history replay replaces the focused input", async () => {
    const payload = encoder.encode("live");
    const input_prefix = new Uint8Array();
    await renderer.restoreCheckpoint(size, [], payload, input_prefix, "0", "snapshot");
    renderer.focus();
    const input = renderer.contextMenuTarget()!.input;
    const pending = renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "history", wrapped: false }] });
    expect(renderer.contextMenuTarget()?.input).toBe(input);
    expect(await pending).toBe(true);
    const replacement = renderer.contextMenuTarget()!.input;
    expect(replacement).not.toBe(input);
    expect(document.activeElement).toBe(replacement);
    expect(renderer.pasteText("stale", input)).toBe(false);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("declines empty input and paste into unfocused, disabled, hidden or disposed terminals", () => {
    const input = renderer.contextMenuTarget()!.input;
    expect(renderer.pasteText("unfocused", input)).toBe(false);
    renderer.focus();
    expect(renderer.pasteText("", input)).toBe(false);
    activeTerminal().options.disableStdin = true;
    expect(renderer.pasteText("disabled", input)).toBe(false);
    activeTerminal().options.disableStdin = false;
    container.hidden = true;
    expect(renderer.contextMenuTarget()).toBeUndefined();
    expect(renderer.pasteText("hidden", input)).toBe(false);
    container.hidden = false;
    renderer.dispose();
    expect(renderer.contextMenuTarget()).toBeUndefined();
    expect(renderer.pasteText("disposed", input)).toBe(false);
    expect(on_input).not.toHaveBeenCalled();
  });
});

describe("copying a native terminal selection", () => {
  it("publishes availability without reading selected text, even on a click after Select All", async () => {
    await renderer.write(encoder.encode("first\r\nsecond"), "1", "0");
    const terminal = activeTerminal();
    const read = vi.spyOn(terminal, "getSelection");
    const { subscribeSelection, canCopySelection } = renderer;
    const changes: boolean[] = [];
    const stop = subscribeSelection(() => changes.push(canCopySelection()));
    expect(canCopySelection()).toBe(false);
    renderer.selectAllOutput();
    renderer.selectAllOutput();
    expect(changes).toEqual([true]);
    expect(read).not.toHaveBeenCalled();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { buttons: 1, detail: 1 });
    mouse("mouseup", 1);
    expect(changes).toEqual([true, false]);
    stop();
    terminal.select(0, 0, 2);
    expect(canCopySelection()).toBe(true);
    expect(changes).toEqual([true, false]);
    expect(on_copy_text).not.toHaveBeenCalled();
  });

  it("follows the selected session and ignores changes in cached terminals", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "one", name: "one",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    await renderer.write(encoder.encode("first"), "1", "0");
    const first = activeTerminal();
    const changes: boolean[] = [];
    renderer.subscribeSelection(() => changes.push(renderer.canCopySelection()));
    first.select(0, 0, 2);
    first.select(0, 0, 4);
    renderer.selectSession({ ...session, session_id: "two", name: "two" });
    const check = vi.spyOn(first, "hasSelection");
    first.clearSelection();
    first.selectAll();
    expect(check).not.toHaveBeenCalled();
    expect(changes).toEqual([true, false]);
    renderer.selectSession(session);
    renderer.retainSessions(new Set());
    expect(changes).toEqual([true, false, true, false]);
  });

  it("drops a preview selection when history replaces xterm and clears availability on disposal", async () => {
    const payload = encoder.encode("live");
    const input_prefix = new Uint8Array();
    await renderer.restoreCheckpoint(size, [], payload, input_prefix, "0", "snapshot");
    const changes: boolean[] = [];
    renderer.subscribeSelection(() => changes.push(renderer.canCopySelection()));
    renderer.selectAllOutput();
    expect(await renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "history", wrapped: false }] })).toBe(true);
    expect(changes).toEqual([true, false]);
    renderer.selectAllOutput();
    renderer.dispose();
    expect(renderer.canCopySelection()).toBe(false);
    expect(changes).toEqual([true, false, true, false]);
  });

  it("notices when new output trims the selected line from scrollback", async () => {
    await renderer.write(encoder.encode("first\r\nsecond\r\nthird"), "1", "0");
    const terminal = activeTerminal();
    terminal.options.scrollback = 1;
    terminal.selectLines(0, 0);
    const changed = vi.fn();
    renderer.subscribeSelection(changed);
    expect(renderer.canCopySelection()).toBe(true);
    await renderer.write(encoder.encode("\r\nlast"), "2", "1");
    expect(renderer.canCopySelection()).toBe(false);
    expect(changed).toHaveBeenCalledOnce();
    const check = vi.spyOn(terminal, "hasSelection");
    await renderer.write(encoder.encode("\r\nmore"), "3", "2");
    expect(check).not.toHaveBeenCalled();
  });

  it("selects the active terminal including scrollback without scrolling, copying or touching a cached tab", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "one", name: "one",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    await renderer.write(encoder.encode("background"), "1", "0");
    const cached = activeTerminal();
    renderer.selectSession({ ...session, session_id: "two", name: "two" });
    const lines = Array.from({ length: size.rows + 6 }, (_, index) => `line ${index}`);
    await renderer.write(encoder.encode(lines.join("\r\n")), "1", "0");
    const current = terminals.find((terminal) => terminal.element && measurable(terminal.element))!;
    expect(current).not.toBe(cached);
    current.scrollLines(-2);
    const position = current.buffer.active.viewportY;
    expect(position).toBeGreaterThan(0);
    renderer.selectAllOutput();
    expect(current.buffer.active.viewportY).toBe(position);
    expect(current.getSelection()).toBe(lines.join("\n"));
    expect(cached.hasSelection()).toBe(false);
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it("selects only the foreground program when it uses the alternate screen", async () => {
    await renderer.write(encoder.encode("shell\r\n\x1b[?1049h\x1b[Heditor"), "1", "0");
    renderer.selectAllOutput();
    expect(activeTerminal().getSelection().trim()).toBe("editor");
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it("copies multiline text with indentation and keeps the selection", async () => {
    await renderer.write(encoder.encode("  first\r\nsecond line"), "1", "0");
    const terminal = activeTerminal();
    terminal.select(0, 0, terminal.cols + 6);

    expect(renderer.copySelection()).toBe(true);
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("  first\nsecond");
    expect(terminal.hasSelection()).toBe(true);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("leaves the clipboard alone when only a background tab has a selection", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "one", name: "one",
      status: "running", terminal_size: size, next_sequence: "0" };
    renderer.selectSession(session);
    await renderer.write(encoder.encode("first"), "1", "0");
    const first = activeTerminal();
    first.select(0, 0, 5);
    renderer.selectSession({ ...session, session_id: "two", name: "two" });
    await renderer.write(encoder.encode("second"), "1", "0");

    expect(first.hasSelection()).toBe(true);
    expect(renderer.copySelection()).toBe(false);
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it("reports that copy was unavailable without a clipboard handler", async () => {
    renderer.dispose();
    renderer = new XtermRenderer(container, on_input, size);
    await renderer.write(encoder.encode("selected"), "1", "0");
    const changed = vi.fn();
    renderer.subscribeSelection(changed);
    activeTerminal().select(0, 0, 8);
    expect(renderer.canCopySelection()).toBe(false);
    expect(changed).not.toHaveBeenCalled();
    expect(renderer.copySelection()).toBe(false);
  });
});

describe("modified terminal selection", () => {
  beforeEach(() => {
    // Exercise the Ctrl gesture here; the separate browser-bundle suite covers
    // macOS Cmd gestures with xterm's actual browser platform detection.
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
    renderer.dispose();
    renderer = new XtermRenderer(container, on_input, size, on_open_link, on_copy_text);
  });

  it.each(["normal", "alternate"].flatMap((buffer) => [null, 9, 1000, 1002, 1003].map((mode) => ({ buffer, mode }))))(
    "copies once without PTY input in $buffer buffer with mouse mode $mode", async ({ buffer, mode }) => {
      const buffer_control = buffer === "alternate" ? "\u001b[?1049h" : "";
      const mouse_control = mode === null ? "" : `\u001b[?${mode}h\u001b[?1006h`;
      await renderer.write(encoder.encode(`${buffer_control}${mouse_control}alpha beta gamma`), "1", "0");
      const terminal = activeTerminal();
      expect(terminal.buffer.active.type).toBe(buffer);
      const mouse = terminalMouse(terminal);
      mouse("mousemove", 1);
      on_input.mockClear();
      mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
      expectNoSelection(terminal);
      mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
      expectLocalSelection(terminal);
      mouse("mouseup", 11, 1, { ctrlKey: true });
      mouse("mouseup", 11, 1, { ctrlKey: true });
      expectNoSelection(terminal);
      expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
      expect(on_open_link).not.toHaveBeenCalled();
      expect(on_input).not.toHaveBeenCalled();
    },
  );

  it("copies a reverse drag after the modifier is released", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const mouse = terminalMouse(activeTerminal());
    mouse("mousedown", 11, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 1, 1, { buttons: 1 });
    mouse("mouseup", 1);
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    expectNoSelection(activeTerminal());
    expect(on_input).not.toHaveBeenCalled();
  });

  it("keeps modifier hover silent before and after selecting in ANY mouse mode", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 1, 1, { ctrlKey: true });
    expect(on_input).not.toHaveBeenCalled();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    mouse("mousemove", 12, 1, { ctrlKey: true });
    expectNoSelection(terminal);
    expect(on_input).not.toHaveBeenCalled();
    // Releasing the modifier restores the program's ordinary mouse behavior.
    mouse("mousemove", 13);
    expect(on_input.mock.calls.map(([data]) => new TextDecoder().decode(data))).toEqual(["\u001b[<35;13;1M"]);
  });

  it("keeps wheel input local during a captured drag and still copies on release", async () => {
    await renderer.write(encoder.encode("older 0\r\nolder 1\r\nalpha beta gamma\r\nbottom row\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    expectLocalSelection(terminal);
    // The captured gesture stays local even if Ctrl is released while scrolling.
    terminal.element!.querySelector(".xterm-screen")!.dispatchEvent(new WheelEvent("wheel", {
      bubbles: true, cancelable: true, clientX: 84, clientY: 8, buttons: 1, deltaY: -30,
    }));
    expect(on_input).not.toHaveBeenCalled();
    expectLocalSelection(terminal);
    mouse("mouseup", 11);
    expect(on_copy_text).toHaveBeenCalledOnce();
    expectNoSelection(terminal);
    expect(on_copy_text.mock.calls[0][0].length).toBeGreaterThan(0);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("keeps native focus reports silent throughout a modified gesture", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1004h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    terminal.blur();
    on_input.mockClear();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    expect(on_input).not.toHaveBeenCalled();
    expect(terminal.options.disableStdin).toBe(false);
    terminal.blur();
    on_input.mockClear();
    mouse("mousedown", 1, 1, { buttons: 1 });
    mouse("mouseup", 1);
    expect(on_input.mock.calls.some(([data]) => new TextDecoder().decode(data) === "\u001b[I")).toBe(true);
  });

  it("keeps stale mouse listeners and focus reports in another pane silent", async () => {
    const other_container = document.createElement("div");
    document.body.append(other_container);
    const other_input = vi.fn<(data: Uint8Array) => void>();
    const other_renderer = new XtermRenderer(other_container, other_input, size);
    try {
      await other_renderer.write(encoder.encode("other pane\u001b[?1002h\u001b[?1004h\u001b[?1006h"), "1", "0");
      const other_terminal = activeTerminal(other_container);
      const other_mouse = terminalMouse(other_terminal);
      other_mouse("mousedown", 1, 1, { buttons: 1 });
      expect(other_input).toHaveBeenCalled();
      // The lost release leaves document-level PTY listeners owned by this pane.
      window.dispatchEvent(new Event("blur"));
      other_input.mockClear();
      await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
      const mouse = terminalMouse(activeTerminal());
      mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
      mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
      mouse("mouseup", 11, 1, { ctrlKey: true });
      expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
      expectNoSelection(activeTerminal());
      expect(on_input).not.toHaveBeenCalled();
      expect(other_input).not.toHaveBeenCalled();
      expect(other_terminal.options.disableStdin).toBe(false);
      // Silencing a selection must not disable later interaction with either pane.
      other_mouse("mousedown", 2, 1, { buttons: 1 });
      other_mouse("mouseup", 2);
      expect(other_input).toHaveBeenCalled();
    } finally {
      other_renderer.dispose();
      other_container.remove();
    }
  });

  it("clears an unfinished native selection in another pane before starting its own drag", async () => {
    const other_container = document.createElement("div");
    document.body.append(other_container);
    const other_input = vi.fn<(data: Uint8Array) => void>();
    const other_renderer = new XtermRenderer(other_container, other_input, size);
    try {
      await other_renderer.write(encoder.encode("other pane words"), "1", "0");
      const other_terminal = activeTerminal(other_container);
      const other_mouse = terminalMouse(other_terminal);
      other_mouse("mousedown", 1, 1, { buttons: 1, detail: 1 });
      other_mouse("mousemove", 6, 1, { buttons: 1 });
      expect(other_terminal.getSelection()).toBe("other");
      // Leave the native drag unfinished, as when the pointer release is lost.
      await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
      const terminal = activeTerminal();
      const mouse = terminalMouse(terminal);
      mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
      expectNoSelection(other_terminal);
      mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
      expectLocalSelection(terminal);
      mouse("mouseup", 11, 1, { ctrlKey: true });
      expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
      expectNoSelection(terminal);
      other_mouse("mousemove", 12, 1, { ctrlKey: true });
      expectNoSelection(other_terminal);
      expect(on_input).not.toHaveBeenCalled();
      expect(other_input).not.toHaveBeenCalled();
    } finally {
      other_renderer.dispose();
      other_container.remove();
    }
  });

  it("scrolls only the pane owning a local drag when wheel input targets another pane", async () => {
    const content = Array.from({ length: 6 }, (_, index) => `line ${index} selection`).join("\r\n");
    await renderer.write(encoder.encode(`${content}\u001b[?1003h\u001b[?1006h`), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    const other_container = document.createElement("div");
    document.body.append(other_container);
    const other_input = vi.fn<(data: Uint8Array) => void>();
    const other_renderer = new XtermRenderer(other_container, other_input, size);
    try {
      await other_renderer.write(encoder.encode(`${content}\u001b[?1003h\u001b[?1006h`), "1", "0");
      const other_terminal = activeTerminal(other_container);
      terminalMouse(other_terminal);
      const source_offset = terminal.buffer.active.viewportY;
      const other_offset = other_terminal.buffer.active.viewportY;
      expect(source_offset).toBeGreaterThan(0);
      expect(other_offset).toBeGreaterThan(0);
      mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
      mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
      other_terminal.element!.querySelector(".xterm-screen")!.dispatchEvent(new WheelEvent("wheel", {
        bubbles: true, cancelable: true, clientX: 84, clientY: 8,
        ctrlKey: true, buttons: 1, deltaY: -15,
      }));
      expect(terminal.buffer.active.viewportY).toBeLessThan(source_offset);
      expect(other_terminal.buffer.active.viewportY).toBe(other_offset);
      expect(on_input).not.toHaveBeenCalled();
      expect(other_input).not.toHaveBeenCalled();
      mouse("mouseup", 11, 1, { ctrlKey: true });
      expect(on_copy_text).toHaveBeenCalledOnce();
      expectNoSelection(terminal);
      expect(other_input).not.toHaveBeenCalled();
    } finally {
      other_renderer.dispose();
      other_container.remove();
    }
  });

  it.each([1002, 1003])("does not leak input through stale TUI mouse listeners in mode %s", async (mode) => {
    await renderer.write(encoder.encode(`alpha beta gamma\r\nsecond row\r\nthird row\r\nbottom row\u001b[?${mode}h\u001b[?1006h`), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { buttons: 1 });
    expect(on_input).toHaveBeenCalled();
    // The release occurred outside the window, so xterm never received it.
    window.dispatchEvent(new Event("blur"));
    terminal.scrollToTop();
    expect(terminal.buffer.active.viewportY).toBe(0);
    on_input.mockClear();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    expectNoSelection(terminal);
    expect(on_input).not.toHaveBeenCalled();
    expect(terminal.buffer.active.viewportY).toBe(0);
  });

  it.each(["resize", "buffer change", "blur"])("owns a cancelled local release after %s despite a stale PTY listener", async (reason) => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1002h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { buttons: 1 });
    expect(on_input).toHaveBeenCalled();
    // Releasing outside the window leaves xterm's document PTY listener alive.
    window.dispatchEvent(new Event("blur"));
    on_input.mockClear();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    expect(container.querySelector(".terminal-selection-overlay")).not.toBeNull();
    expect(on_input).not.toHaveBeenCalled();
    if (reason === "resize") await renderer.resize({ ...size, columns: 18 });
    else if (reason === "buffer change") await renderer.write(encoder.encode("\u001b[?1049h"), "2", "1");
    else window.dispatchEvent(new Event("blur"));
    expect(container.querySelector(".terminal-selection-overlay")).toBeNull();
    mouse("mousemove", 12, 1, { buttons: 1 });
    expect(container.querySelector(".terminal-selection-overlay")).toBeNull();
    expect(on_input).not.toHaveBeenCalled();
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_input).not.toHaveBeenCalled();
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_open_link).not.toHaveBeenCalled();
    // Cancellation must relinquish ownership after the physical release.
    mouse("mousedown", 1, 1, { buttons: 1 });
    mouse("mouseup", 1);
    expect(on_input).toHaveBeenCalled();
  });

  it.each(["active", "cancelled"])("restores sidebar scrolling after a missed mouseup (%s selection)", async (state) => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    // An earlier release outside the window left xterm listening on the document.
    mouse("mousedown", 1, 1, { buttons: 1 });
    window.dispatchEvent(new Event("blur"));
    on_input.mockClear();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { buttons: 1 });
    expectLocalSelection(terminal);
    if (state === "cancelled") window.dispatchEvent(new Event("blur"));

    const sidebar = document.createElement("aside");
    document.body.append(sidebar);
    const scroll = () => sidebar.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: 30 }));
    try {
      // A wheel event can omit the held buttons even when the drag continues.
      expect(scroll()).toBe(false);
      mouse("mousemove", 12, 1, { buttons: 1 });
      if (state === "active") expectLocalSelection(terminal);
      expect(on_input).not.toHaveBeenCalled();

      mouse("mousemove", 13, 1, { buttons: 0 });
      expectNoSelection(terminal);
      expect(scroll()).toBe(true);
      // Some drags get a late mouseup. Others go straight to a new press.
      if (state === "cancelled") mouse("mouseup", 13);
      expect(on_input).not.toHaveBeenCalled();
      expect(on_copy_text).not.toHaveBeenCalled();
      expect(on_open_link).not.toHaveBeenCalled();
      mouse("mousemove", 14);
      expect(on_input).toHaveBeenCalledOnce();
      mouse("mousedown", 1, 1, { buttons: 1 });
      mouse("mouseup", 1);
      expect(on_input).toHaveBeenCalledTimes(3);
    } finally {
      sidebar.remove();
    }
  });

  it("ends cancelled ownership on the next primary press outside the terminal", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const mouse = terminalMouse(activeTerminal());
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    window.dispatchEvent(new Event("blur"));
    const button = document.createElement("button");
    const down = vi.fn();
    button.addEventListener("mousedown", down);
    document.body.append(button);
    try {
      for (const type of ["mousedown", "mousemove", "mouseup"]) {
        const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, buttons: type === "mouseup" ? 0 : 1 });
        button.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(false);
      }
      expect(down).toHaveBeenCalledOnce();
      expect(on_copy_text).not.toHaveBeenCalled();
      expect(container.querySelector(".terminal-selection-overlay")).toBeNull();
      mouse("mousedown", 1, 1, { buttons: 1 });
      mouse("mouseup", 1);
      expect(on_input).toHaveBeenCalled();
    } finally {
      button.remove();
    }
  });

  it("owns the cancelled release after its renderer is disposed while another pane has stale PTY listeners", async () => {
    const other_container = document.createElement("div");
    document.body.append(other_container);
    const other_input = vi.fn<(data: Uint8Array) => void>();
    const other_renderer = new XtermRenderer(other_container, other_input, size);
    try {
      await other_renderer.write(encoder.encode("other pane\u001b[?1002h\u001b[?1006h"), "1", "0");
      const other_mouse = terminalMouse(activeTerminal(other_container));
      other_mouse("mousedown", 1, 1, { buttons: 1 });
      window.dispatchEvent(new Event("blur"));
      other_input.mockClear();
      await renderer.write(encoder.encode("alpha beta gamma"), "1", "0");
      const terminal = activeTerminal();
      const mouse = terminalMouse(terminal);
      mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
      mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
      const disposed = vi.spyOn(terminal, "dispose");
      renderer.dispose();
      await vi.waitFor(() => expect(disposed).toHaveBeenCalledOnce());
      document.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: 80, clientY: 8, buttons: 1 }));
      document.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, clientX: 80, clientY: 8 }));
      expect(on_copy_text).not.toHaveBeenCalled();
      expect(other_input).not.toHaveBeenCalled();
      other_mouse("mousedown", 1, 1, { buttons: 1 });
      other_mouse("mouseup", 1);
      expect(other_input).toHaveBeenCalled();
    } finally {
      other_renderer.dispose();
      other_container.remove();
    }
  });

  it("removes lost PTY mouse listeners before disposing their renderer", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { buttons: 1 });
    expect(on_input).toHaveBeenCalled();
    on_input.mockClear();
    const disposed = vi.spyOn(terminal, "dispose");
    renderer.dispose();
    await vi.waitFor(() => expect(disposed).toHaveBeenCalledOnce());
    const errors: string[] = [];
    const error = (event: ErrorEvent) => { errors.push(event.message); event.preventDefault(); };
    window.addEventListener("error", error);
    try {
      document.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: 80, clientY: 8, buttons: 1 }));
      document.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, clientX: 80, clientY: 8 }));
      expect(errors).toEqual([]);
      expect(on_input).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("error", error);
    }
  });

  it("uses the final release position when no intermediate mousemove arrives", async () => {
    await renderer.write(encoder.encode("alpha beta gamma"), "1", "0");
    const mouse = terminalMouse(activeTerminal());
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    expectNoSelection(activeTerminal());
    expect(on_input).not.toHaveBeenCalled();
  });

  it("preserves Unicode and hard newlines while joining naturally wrapped rows", async () => {
    await renderer.resize({ ...size, columns: 8, rows: 4 });
    const text = "界e\u0301abcdEF\r\nsecond";
    await renderer.write(encoder.encode(text), "1", "0");
    const terminal = activeTerminal();
    expect(terminal.buffer.active.getLine(1)?.isWrapped).toBe(true);
    expect(terminal.buffer.active.getLine(2)?.isWrapped).toBe(false);
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 7, 3, { ctrlKey: true, buttons: 1 });
    expectLocalSelection(terminal);
    mouse("mouseup", 7, 3, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("界e\u0301abcdEF\nsecond");
    expectNoSelection(terminal);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("copies a drag that starts on a link without opening that link", async () => {
    await renderer.write(encoder.encode("https://example.com"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousemove", 1);
    expect(terminal.element!.title).toContain("https://example.com");
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 9, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 9, 1, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("https://");
    expectNoSelection(terminal);
    expect(on_open_link).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it.each([false, true])("resets previous rectangular selection when mouse reporting is %s", async (reporting) => {
    await renderer.write(encoder.encode("alpha beta\r\nsecond row"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { altKey: true, buttons: 1, detail: 1 });
    mouse("mousemove", 5, 2, { altKey: true, buttons: 1 });
    mouse("mouseup", 5, 2, { altKey: true });
    expect(terminal.getSelection()).toBe("alph\nseco");
    expect(on_copy_text).not.toHaveBeenCalled();
    if (reporting) await renderer.write(encoder.encode("\u001b[?1003h\u001b[?1006h"), "2", "1");
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    expectNoSelection(terminal);
    mouse("mousemove", 7, 2, { ctrlKey: true, buttons: 1 });
    expectLocalSelection(terminal);
    mouse("mouseup", 7, 2, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta\nsecond");
    expectNoSelection(terminal);
    expect(on_input).not.toHaveBeenCalled();
  });

  it.each(["blur", "resize", "buffer change", "dispose"])("cancels an in-progress drag on %s", async (transition) => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    expectLocalSelection(terminal);
    if (transition === "blur") window.dispatchEvent(new Event("blur"));
    else if (transition === "resize") await renderer.resize({ ...size, columns: 18 });
    else if (transition === "buffer change") await renderer.write(encoder.encode("\u001b[?1049h"), "2", "1");
    else {
      renderer.dispose();
      // Presenter disposal waits for its current parser operation to settle.
      await vi.waitFor(() => expectNoSelection(terminal));
    }
    expectNoSelection(terminal);
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_open_link).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it("continues selecting through edge autoscroll and copies on release", async () => {
    await renderer.write(encoder.encode(Array.from({ length: 10 }, (_, index) => `line ${index}`).join("\r\n")), "1", "0");
    const terminal = activeTerminal();
    terminal.scrollToTop();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 7, 4, { ctrlKey: true, buttons: 1 });
    await vi.waitFor(() => expect(terminal.buffer.active.viewportY).toBeGreaterThan(0));
    expectLocalSelection(terminal);
    mouse("mouseup", 7, 4, { ctrlKey: true });
    expect(on_copy_text).toHaveBeenCalledOnce();
    expectNoSelection(terminal);
    expect(on_copy_text.mock.calls[0][0]).toMatch(/^line 0\nline 1\nline 2/);
    expect(on_input).not.toHaveBeenCalled();
  });

  it("reads copied text without using xterm selection APIs or forwarding drag events", async () => {
    await renderer.write(encoder.encode("alpha beta gamma\u001b[?1003h\u001b[?1006h"), "1", "0");
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    const read = vi.spyOn(terminal, "getSelection");
    const select = vi.spyOn(terminal, "select");
    const select_all = vi.spyOn(terminal, "selectAll");
    const select_lines = vi.spyOn(terminal, "selectLines");
    const delivered = vi.fn();
    for (const type of ["mousedown", "mousemove", "mouseup"]) terminal.element!.addEventListener(type, delivered);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    expectNoSelection(terminal);
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    expectLocalSelection(terminal);
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expectNoSelection(terminal);
    expect(on_copy_text).toHaveBeenCalledExactlyOnceWith("alpha beta");
    expect(delivered).not.toHaveBeenCalled();
    for (const method of [read, select, select_all, select_lines]) expect(method).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });

  it("does not show an overlay for a press or copy an empty drag", async () => {
    const terminal = activeTerminal();
    const mouse = terminalMouse(terminal);
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    expectNoSelection(terminal);
    mouse("mouseup", 1, 1, { ctrlKey: true });
    expectNoSelection(terminal);
    expect(on_copy_text).not.toHaveBeenCalled();
    mouse("mousedown", 1, 1, { ctrlKey: true, buttons: 1 });
    mouse("mousemove", 11, 1, { ctrlKey: true, buttons: 1 });
    mouse("mouseup", 11, 1, { ctrlKey: true });
    expectNoSelection(terminal);
    expect(on_copy_text).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
  });
});

describe("offline history demand", () => {
  const saved = {
    terminal_id: "pane", history_generation: "1", history_gap: false,
    checkpoint: {
      format: "vt", format_version: 1, sequence: "5", terminal_size: size,
      payload_base64: btoa("live"), input_prefix_base64: "",
    },
    history: ["needle", "two", "three"],
  };

  async function preview() {
    await renderer.restoreCheckpoint(size, ["three"], encoder.encode("live"), new Uint8Array(), "5", null,
      { preview_terminal_id: "pane", generation: "1" });
    return activeTerminal();
  }

  it.each(["find", "select", "cancel"])("completes %s against all cached rows", async (action) => {
    const before = await preview();
    const load = vi.fn().mockResolvedValue(saved);
    renderer.bindHistoryCache(load, true);
    if (action === "find") renderer.find({ term: "needle" });
    else renderer.selectAllOutput();
    if (action === "cancel") before.clearSelection();
    await vi.waitFor(() => expect(activeTerminal().buffer.normal.baseY).toBe(3));
    if (action === "find") await vi.waitFor(() => expect(renderer.getFindStatus().total).toBe(1));
    if (action === "select") expect(activeTerminal().getSelection()).toMatch(/^needle/);
    if (action === "cancel") expect(activeTerminal().hasSelection()).toBe(false);
    expect(renderer.resumeSequence()).toBeNull();
    activeTerminal().scrollToTop();
    expect(load).toHaveBeenCalledOnce();
  });

  it.each(["reconnect", "resize", "write", "pane", "generation", "sequence", "failure"])(
    "leaves the current display intact on a stale or failed disk read (%s)", async (change) => {
      const before = await preview();
      let finish!: (value: typeof saved | null) => void;
      const read = new Promise<typeof saved | null>((resolve) => { finish = resolve; });
      const load = vi.fn(() => read);
      renderer.bindHistoryCache(load, true);
      before.scrollToTop();
      expect(load).toHaveBeenCalledOnce();
      if (change === "reconnect") {
        renderer.bindHistoryRequest(vi.fn(), true);
        await renderer.restoreCheckpoint(size, [], encoder.encode("reconnected"), new Uint8Array(), "5", "new",
          { generation: "1", total_rows: "0" });
      }
      if (change === "resize") await renderer.resize({ ...size, columns: 21 });
      if (change === "write") await renderer.write(encoder.encode("!"), "6", "5", "raw");
      const opened = terminals.length;
      const writes = vi.spyOn(Terminal.prototype, "write");
      finish(change === "failure" ? null : {
        ...saved, terminal_id: change === "pane" ? "other" : "pane", history_generation: change === "generation" ? "0" : "1",
        checkpoint: { ...saved.checkpoint, sequence: change === "sequence" ? "4" : "5" },
      });
      await read;
      await Promise.resolve();
      expect(writes).not.toHaveBeenCalled();
      expect(terminals).toHaveLength(opened);
      expect(activeTerminal()).toBe(before);
      const buffer = before.buffer.normal;
      expect(buffer.getLine(buffer.baseY)?.translateToString(true)).toBe(
        change === "reconnect" ? "reconnected" : change === "write" ? "live!" : "live",
      );
    },
  );

  it("cancels a disk expansion already parsing when the new transport takes over", async () => {
    const before = await preview();
    renderer.bindHistoryCache(async () => saved, true);
    before.scrollToTop();
    await Promise.resolve();
    expect(document.querySelector(".terminal-measurement")).not.toBeNull();
    renderer.bindHistoryRequest(vi.fn(), true);
    await vi.waitFor(() => expect(document.querySelector(".terminal-measurement")).toBeNull());
    expect(activeTerminal()).toBe(before);
    expect(before.buffer.normal.baseY).toBe(1);
    expect(renderer.historyDepth()).toBeUndefined();
  });
});

describe("expanding a verified scrollback window", () => {
  async function startStreaming(windows = true, limit = 10000) {
    const request = vi.fn().mockResolvedValue(undefined);
    const unbind = renderer.bindHistoryRequest(request, windows);
    const initial = activeTerminal();
    await renderer.restoreCheckpoint(size, [], encoder.encode("first"), new Uint8Array(), "0", "empty", {
      generation: "1", total_rows: "0", deferred_rows: "0", scrollback_limit: String(limit),
    });
    expect(await renderer.syncHistory({ snapshot_id: "empty", rows: [] })).toBe(true);
    expect(activeTerminal()).toBe(initial);
    let cursor = 0;
    return { request, unbind, print: async (count: number) => {
      const bytes = encoder.encode(Array.from({ length: count }, (_, index) => "\r\nline " + index).join(""));
      const start = cursor;
      cursor += bytes.length;
      await renderer.write(bytes, String(cursor), String(start), "raw");
      return String(cursor);
    } };
  }

  it.each([true, false])("bounds a new shell only when the peer supports on-demand history (%s)", async (windows) => {
    const { request, print } = await startStreaming(windows);
    const sequence = await print(601);
    const terminal = activeTerminal();
    expect(terminal.buffer.normal.baseY).toBe(windows ? 256 : 600);
    expect(terminal.buffer.normal.getLine(terminal.buffer.normal.baseY)?.translateToString(true)).toBe("line 599");
    expect(request).not.toHaveBeenCalled();
    terminal.scrollToTop();
    if (!windows) {
      expect(request).not.toHaveBeenCalled();
      return;
    }
    expect(request).toHaveBeenCalledExactlyOnceWith(1024);
    await renderer.restoreCheckpoint(size, [], encoder.encode("line 599\r\nline 600"), new Uint8Array(), sequence, "more", {
      generation: "1", total_rows: "600", deferred_rows: "0", scrollback_limit: "10000",
    });
    const rows = Array.from({ length: 600 }, (_, i) => ({ text: i === 0 ? "first" : "line " + (i - 1), wrapped: false }));
    expect(await renderer.syncHistory({ snapshot_id: "more", rows })).toBe(true);
    const buffer = activeTerminal().buffer.normal;
    expect(buffer.baseY).toBe(600);
    expect(buffer.viewportY).toBe(344);
    expect(buffer.getLine(buffer.viewportY)?.translateToString(true)).toBe("line 343");
    activeTerminal().scrollToTop();
    expect(request).toHaveBeenCalledOnce();
  });

  it.each(["search", "selection"])("requests all retained rows after local rotation on %s", async (action) => {
    const { request, print } = await startStreaming();
    await print(600);
    if (action === "search") renderer.find({ term: "first" });
    else renderer.selectAllOutput();
    expect(request).toHaveBeenCalledExactlyOnceWith(10000);
  });

  it("releases a completed full search at the live edge and can fetch those rows again", async () => {
    const { request, print } = await startStreaming();
    const sequence = await print(601);
    renderer.find({ term: "first" });
    await renderer.restoreCheckpoint(size, [], encoder.encode("line 599\r\nline 600"), new Uint8Array(), sequence, "all", {
      generation: "1", total_rows: "600", deferred_rows: "0", scrollback_limit: "10000",
    });
    const rows = Array.from({ length: 600 }, (_, i) => ({ text: i === 0 ? "first" : "line " + (i - 1), wrapped: false }));
    expect(await renderer.syncHistory({ snapshot_id: "all", rows })).toBe(true);
    await vi.waitFor(() => expect(renderer.getFindStatus().total).toBe(1));
    const terminal = activeTerminal();
    terminal.scrollToBottom();
    await print(3);
    expect(terminal.buffer.normal.baseY).toBe(603);
    renderer.clearFind();
    renderer.scrollOutput("End");
    await print(3);
    expect(terminal.buffer.normal.baseY).toBe(256);
    expect(renderer.historyDepth()).toBeUndefined();
    expect(request).toHaveBeenCalledExactlyOnceWith(10000);
    terminal.scrollToTop();
    expect(request.mock.calls).toEqual([[10000], [1024]]);
  });

  it("remembers evictions after a taller grid pulls history back into the viewport", async () => {
    const { request, print } = await startStreaming();
    await print(601);
    await renderer.resize({ ...size, rows: 10 });
    const buffer = activeTerminal().buffer.normal;
    expect(buffer.baseY).toBeLessThan(256);
    renderer.scrollOutput("Home");
    expect(request).toHaveBeenCalledExactlyOnceWith(buffer.baseY * 4);
  });

  it("leaves custom tab stops and the live cursor intact during review and release", async () => {
    const { print } = await startStreaming();
    const seq = Number(await print(10));
    const setup = encoder.encode("\x1b[3g\r");
    await renderer.write(setup, String(seq + setup.length), String(seq), "raw");
    const terminal = activeTerminal();
    terminal.scrollToTop();
    const offset = seq + setup.length;
    await renderer.write(encoder.encode("\t"), String(offset + 1), String(offset), "raw");
    expect(terminal.buffer.active.cursorX).toBe(19);
    terminal.scrollToBottom();
    await renderer.write(encoder.encode("\r\t"), String(offset + 3), String(offset + 1), "raw");
    expect(terminal.buffer.active.cursorX).toBe(19);
  });

  it("lets a frozen viewport and selection survive a burst and returns to the live budget at the prompt", async () => {
    const { request, print } = await startStreaming();
    await print(200);
    const terminal = activeTerminal();
    terminal.scrollToLine(10);
    terminal.select(0, 10, 6);
    await print(400);
    expect(terminal.buffer.normal.viewportY).toBe(10);
    expect(terminal.getSelection()).toBe("line 9");
    terminal.scrollToBottom();
    await print(100);
    expect(terminal.getSelection()).toBe("line 9");
    terminal.clearSelection();
    await print(1);
    expect(terminal.buffer.normal.baseY).toBe(256);
    expect(terminal.buffer.normal.viewportY).toBe(256);
    expect(request).not.toHaveBeenCalled();
  });

  it("respects the daemon's smaller retention limit even in review", async () => {
    const { request, print } = await startStreaming(true, 100);
    await print(200);
    activeTerminal().scrollToTop();
    await print(20);
    expect(activeTerminal().buffer.normal.baseY).toBe(100);
    expect(request).not.toHaveBeenCalled();
  });

  it.each(["normal", "alternate"])("preserves scrolling margins and pending autowrap on the %s grid when limiting history", async (grid) => {
    renderer.bindHistoryRequest(vi.fn().mockResolvedValue(undefined), true);
    const frame = { ...size, rows: 4 };
    const payload = (grid === "alternate" ? "\x1b[?1049h" : "") + "\x1b[2;3r\x1b[3;1H" + "x".repeat(20);
    await renderer.restoreCheckpoint(frame, [], encoder.encode(payload), new Uint8Array(), "0", "base", {
      generation: "1", total_rows: "1", deferred_rows: "0", scrollback_limit: "10000",
    });
    expect(await renderer.syncHistory({ snapshot_id: "base", rows: [{ text: "saved", wrapped: false }] })).toBe(true);
    const terminal = activeTerminal();
    expect(terminal.buffer.active.type).toBe(grid);
    expect(terminal.buffer.active.cursorX).toBe(20);
    if (grid === "normal") terminal.scrollToTop();
    await renderer.write(encoder.encode("Y"), "1", "0", "raw");
    const buffer = terminal.buffer.active;
    expect(buffer.getLine(buffer.baseY + 1)?.translateToString(true)).toBe("x".repeat(20));
    expect(buffer.getLine(buffer.baseY + 2)?.translateToString(true)).toBe("Y");
    expect(buffer.cursorY).toBe(2);
    expect(buffer.cursorX).toBe(1);
  });

  function replace(id: string, depth: number) {
    const coverage = {
      generation: "3", total_rows: String(depth), deferred_rows: String(320 - depth), scrollback_limit: "10000",
    };
    return renderer.restoreCheckpoint(size, [], encoder.encode("live"), new Uint8Array(), "0", id, coverage);
  }

  async function install(id: string, depth: number) {
    const rows = Array.from({ length: depth }, (_, index) => ({
      text: depth === 320 && !index ? "needle" : "prompt",
      wrapped: false,
    }));
    expect(await renderer.syncHistory({ snapshot_id: id, rows })).toBe(true);
  }

  it.each(["same", "generation", "cursor", "invalidated"])("retains extra rows from contiguous output only for a matching refresh (%s)", async (change) => {
    const request = vi.fn().mockResolvedValue(undefined);
    renderer.bindHistoryRequest(request);
    await replace("initial", 64);
    const rows = Array.from({ length: 64 }, (_, i) => ({ text: "row " + i, wrapped: false }));
    expect(await renderer.syncHistory({ snapshot_id: "initial", rows })).toBe(true);
    const output = encoder.encode("\r\nnext\r\nnewest");
    await renderer.write(output, String(output.length), "0", "raw");
    const previous = activeTerminal();
    expect(activeTerminal().buffer.normal.baseY).toBe(65);
    if (change === "invalidated") renderer.invalidateResumeSequence();
    const coverage = {
      generation: change === "generation" ? "4" : "3",
      total_rows: "64", deferred_rows: "256", scrollback_limit: "10000",
    };
    const sequence = String(output.length + Number(change === "cursor"));
    await renderer.restoreCheckpoint(size, [], encoder.encode("next\r\nnewest"), new Uint8Array(), sequence, "new", coverage);
    const suffix = [...rows.slice(1), { text: "live", wrapped: false }];
    expect(await renderer.syncHistory({ snapshot_id: "new", rows: suffix })).toBe(true);
    const current = activeTerminal().buffer.normal;
    expect(activeTerminal() === previous).toBe(change === "same");
    expect(current.baseY).toBe(change === "same" ? 65 : 64);
    expect(current.getLine(0)?.translateToString(true)).toBe(change === "same" ? "row 0" : "row 1");
    expect(current.getLine(current.baseY - 1)?.translateToString(true)).toBe("live");
    expect(request).not.toHaveBeenCalled();
  });

  it.each(["equal", "text", "style", "wrapped", "trim"])("compares a verified suffix at its checkpoint while output advances (%s)", async (change) => {
    const rows = [
      { text: "prefix", wrapped: false },
      { text: "wide 界e\u0301".padEnd(20), wrapped: false, styles: [{ start: 0, length: 4, style: { bold: true } }] },
      { text: "last", wrapped: false },
    ];
    await replace("before", rows.length);
    const opens = terminals.length;
    expect(await renderer.syncHistory({ snapshot_id: "before", rows })).toBe(true);
    // The scratch parser never opens an xterm display.
    expect(terminals).toHaveLength(opens + 1);
    const before = activeTerminal();
    const marker = vi.spyOn(before, "registerMarker");
    const suffix = rows.slice(1);
    if (change === "text") suffix[0] = { ...suffix[0], text: "different" };
    if (change === "style") suffix[0] = { ...suffix[0], styles: [] };
    if (change === "wrapped") suffix[0] = { ...suffix[0], wrapped: true };
    const coverage = {
      generation: "3", total_rows: "2", deferred_rows: change === "trim" ? "0" : "1", scrollback_limit: "10000",
    };
    await renderer.restoreCheckpoint(size, [], encoder.encode("updated"), new Uint8Array([0xe2, 0x82]), "0", "after", coverage);
    const bytes = new Uint8Array([0xac, ...encoder.encode("\r\nnext\r\nnewest")]);
    const writing = renderer.write(bytes, String(bytes.length), "0", "raw");
    expect(await renderer.syncHistory({ snapshot_id: "after", rows: suffix })).toBe(true);
    await writing;
    const current = activeTerminal();
    expect(current === before).toBe(change === "equal");
    expect(marker.mock.results[0].value.isDisposed).toBe(true);
    const buffer = current.buffer.normal;
    const first = change === "trim" ? 0 : 1;
    if (first) expect(buffer.getLine(0)?.translateToString(true)).toBe("prefix");
    expect(buffer.getLine(first)?.translateToString(true)).toBe(suffix[0].text);
    expect(!!buffer.getLine(first)?.getCell(0)?.isBold()).toBe(change !== "style");
    expect(buffer.getLine(first + 1)?.isWrapped).toBe(change === "wrapped");
    expect(Array.from({ length: buffer.length - first - 1 }, (_, i) => buffer.getLine(first + i + 1)?.translateToString(true)))
      .toEqual(["last", "updated€", "next", "newest"]);
    expect(renderer.resumeSequence()).toBe(String(bytes.length));
    expect(await renderer.syncHistory({ snapshot_id: "after", rows: suffix })).toBe(false);
  });

  it("rejects malformed styles on matching text and leaves the live terminal usable", async () => {
    await replace("before", 1);
    await install("before", 1);
    const before = activeTerminal();
    await replace("after", 1);
    const styles = [{ start: 0, length: 1, style: { foreground: { kind: "indexed" as const, index: 256 } } }];
    expect(await renderer.syncHistory({ snapshot_id: "after", rows: [{ text: "prompt", wrapped: false, styles }] })).toBe(false);
    await renderer.write(encoder.encode("!"), "1", "0", "raw");
    expect(activeTerminal()).toBe(before);
    expect(before.buffer.normal.getLine(1)?.translateToString(true)).toBe("live!");
    await install("after", 1);
    expect(activeTerminal()).toBe(before);
  });

  it("retires an old marker and rejects its queued comparison even when the next snapshot has the same id", async () => {
    await replace("initial", 64);
    await install("initial", 64);
    const terminal = activeTerminal();
    const marker = vi.spyOn(terminal, "registerMarker");
    await replace("refresh", 64);
    expect(marker.mock.results[0].value.isDisposed).toBe(false);
    const pending = renderer.syncHistory({ snapshot_id: "refresh", rows: [] });
    await replace("refresh", 64);
    expect(await pending).toBe(false);
    expect(marker.mock.results[0].value.isDisposed).toBe(true);
    await install("refresh", 64);
    expect(activeTerminal()).not.toBe(terminal);
  });

  it.each([3, 10])("rebuilds only the surviving prefix when %i more lines rotate a full ring during verification", async (count) => {
    const saved = Array.from({ length: 8 }, (_, i) => "old " + i);
    const checkpoint = (id: string, depth: number) =>
      renderer.restoreCheckpoint(size, [], encoder.encode("a\r\nb"), new Uint8Array(), "0", id, {
        generation: "5", total_rows: String(depth), deferred_rows: String(8 - depth), scrollback_limit: "8",
      });
    const rows = (lines: string[]) => lines.map((text) => ({ text, wrapped: false }));
    await checkpoint("before", 8);
    await renderer.syncHistory({ snapshot_id: "before", rows: rows(saved) });
    await checkpoint("short", 2);
    const output = Array.from({ length: count }, (_, i) => "new " + i);
    const bytes = encoder.encode("\r\n" + output.join("\r\n"));
    await renderer.write(bytes, String(bytes.length), "0", "raw");
    const suffix = ["corrected", "old 7"];
    expect(await renderer.syncHistory({ snapshot_id: "short", rows: rows(suffix) })).toBe(true);
    const buffer = activeTerminal().buffer.normal;
    expect(Array.from({ length: buffer.length }, (_, i) => buffer.getLine(i)?.translateToString(true)))
      .toEqual([...saved.slice(0, 6), ...suffix, "a", "b", ...output].slice(-10));
  });

  it("keeps exact coordinates even when every prompt matches and avoids activation demand", async () => {
    const request = vi.fn().mockResolvedValue(undefined);
    renderer.bindHistoryRequest(request);
    await replace("initial", 64);
    await install("initial", 64);
    await replace("automatic", 64);
    await install("automatic", 64);
    expect(request).not.toHaveBeenCalled();
    const previous = activeTerminal();
    previous.scrollToLine(2);
    previous.select(0, 3, 6);
    expect(request).toHaveBeenCalledExactlyOnceWith(256);
    await replace("larger", 256);
    await install("larger", 256);
    const current = activeTerminal();
    expect(current.buffer.active.viewportY).toBe(194);
    expect(current.getSelectionPosition()?.start.y).toBe(195);
    expect(current.getSelection()).toBe("prompt");
    expect(request).toHaveBeenCalledOnce();
  });

  it.each(["search", "select", "clear"])("handles full-depth %s while a smaller window is in flight", async (action) => {
    const request = vi.fn().mockResolvedValue(undefined);
    renderer.bindHistoryRequest(request);
    await replace("initial", 64);
    await install("initial", 64);
    activeTerminal().scrollToTop();
    expect(request).toHaveBeenCalledExactlyOnceWith(256);
    await replace("larger", 256);
    if (action === "search") renderer.find({ term: "needle" });
    else renderer.selectAllOutput();
    expect(request).toHaveBeenCalledOnce();
    await install("larger", 256);
    expect(request.mock.calls).toEqual([[256], [10_000]]);
    if (action === "clear") activeTerminal().clearSelection();
    await replace("all", 320);
    await install("all", 320);
    if (action === "search") {
      await vi.waitFor(() => expect(renderer.getFindStatus().total).toBe(1));
    } else if (action === "select") {
      expect(activeTerminal().getSelection()).toMatch(/^needle/);
      expect(activeTerminal().getSelection()).toContain("live");
    } else {
      expect(activeTerminal().hasSelection()).toBe(false);
    }
    expect(request).toHaveBeenCalledTimes(2);
  });

  it("carries a search from a preview into the first verified window", async () => {
    const request = vi.fn().mockResolvedValue(undefined);
    await renderer.restoreCheckpoint(size, ["offline"], encoder.encode("preview"), new Uint8Array(), "0", null,
      { preview_terminal_id: "pane", generation: "3" });
    renderer.find({ term: "needle" });
    renderer.bindHistoryRequest(request, true);
    await replace("initial", 64);
    await install("initial", 64);
    expect(request).toHaveBeenCalledExactlyOnceWith(10000);
    await replace("all", 320);
    await install("all", 320);
    await vi.waitFor(() => expect(renderer.getFindStatus().total).toBe(1));
    expect(request).toHaveBeenCalledOnce();
  });
});

describe("resizing with history", () => {
  it("measures rendered live history once per changed adapter and keeps primary history in alternate screen", async () => {
    await renderer.write(encoder.encode("one\r\ntwo\r\nlive"), "14", "0");
    const buffer = activeTerminal().buffer.normal;
    const read = vi.spyOn(buffer, "getLine");
    expect(renderer.historyBytes()).toBe(4);
    const reads = read.mock.calls.length;
    expect(reads).toBeGreaterThan(0);
    expect(renderer.historyBytes()).toBe(4);
    expect(read).toHaveBeenCalledTimes(reads);
    await renderer.write(encoder.encode("\r\nnext"), "20", "14");
    expect(renderer.historyBytes()).toBe(8);
    expect(read.mock.calls.length).toBeGreaterThan(reads);
    await renderer.write(encoder.encode("\u001b[?1049halt"), "31", "20");
    expect(renderer.historyBytes()).toBe(8);
    await renderer.write(encoder.encode("\u001b[?1049l\u001b[3J"), "43", "31");
    expect(renderer.historyBytes()).toBe(0);
  });

  it("measures the committed history adapter and invalidates measurements on resize", async () => {
    await renderer.restoreCheckpoint(size, [], encoder.encode("live"), new Uint8Array(), "0", "snapshot");
    expect(renderer.historyBytes()).toBe(0);
    expect(await renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] })).toBe(true);
    expect(renderer.historyBytes()).toBe(6);
    const buffer = activeTerminal().buffer.normal;
    const read = vi.spyOn(buffer, "getLine");
    await renderer.resize({ ...size, columns: 18 });
    renderer.historyBytes();
    expect(read).toHaveBeenCalled();
  });

  it.each([[2, 4], [4, 2]])("keeps reviewed rows when a bottom-aligned prompt reconnects from %i to %i rows", async (from, to) => {
    const lines = Array.from({ length: 25 }, (_, index) => `turn ${index}`);
    const prefix = new Uint8Array();
    const prompt = encoder.encode(`old grid\x1b[${from};1Hoffline`);
    await renderer.restoreCheckpoint({ ...size, rows: from }, lines, prompt, prefix, "7", null,
      { preview_terminal_id: "saved", generation: "0" });
    const terminal = activeTerminal();
    terminal.scrollToLine(3);
    terminal.select(0, 4, 6);
    const live = { ...size, columns: 30, rows: to };
    await renderer.restoreCheckpoint(live, [], encoder.encode("online"), prefix, "8", "live",
      { generation: "0", total_rows: "25" });
    expect(terminal.buffer.normal.baseY).toBe(25);
    expect(terminal.buffer.normal.viewportY).toBe(3);
    expect(terminal.buffer.normal.getLine(24)?.translateToString(true)).toBe("turn 24");
    expect(terminal.buffer.normal.getLine(25)?.translateToString(true)).toBe("online");
    expect(terminal.getSelection()).toBe("turn 4");
    await renderer.syncHistory({ snapshot_id: "live", rows: lines.map((text) => ({ text, wrapped: false })) });
    expect(activeTerminal().getSelection()).toBe("turn 4");
    expect(activeTerminal().buffer.active.viewportY).toBe(3);
  });

  it.each(["prepend", "append", "edit", "rollover"])("keeps the read position and only an unchanged selection on history %s", async (change) => {
    const lines = Array.from({ length: 25 }, (_, index) => `turn ${index}`);
    const payload = encoder.encode("Ask Codex");
    const prefix = new Uint8Array();
    const restore = (id: string, count: number, preview: string[]) =>
      renderer.restoreCheckpoint(size, preview, payload, prefix, "0", id, { generation: "2", total_rows: String(count) });
    await restore("initial", lines.length, lines);
    const previous = activeTerminal();
    previous.scrollToLine(3);
    previous.select(0, 4, 6);
    expect(previous.getSelection()).toBe("turn 4");
    const next = change === "prepend" ? ["before", ...lines] : [...lines, "after"];
    if (change === "rollover") next.shift();
    if (change === "edit") next[4] = "changed";
    await restore("new", next.length, []);
    expect(previous.getSelection()).toBe("turn 4");
    expect(previous.buffer.active.viewportY).toBe(3);
    expect(await renderer.syncHistory({ snapshot_id: "new", rows: next.map((text) => ({ text, wrapped: false })) })).toBe(true);
    const current = activeTerminal();
    expect(current).not.toBe(previous);
    expect(current.buffer.active.viewportY).toBe(next.indexOf("turn 3"));
    expect(current.getSelection()).toBe(change === "edit" ? "" : "turn 4");
  });

  it("paints the current viewport after repeated checkpoints, history activation and wheel scrolling", async () => {
    const history = Array.from({ length: 50 }, (_, index) => ({ text: `older ${index}`, wrapped: false }));
    const sizes = [{ columns: 60, rows: 6 }, { columns: 32, rows: 3 }, { columns: 80, rows: 8 }, { columns: 24, rows: 2 }];
    for (const [index, geometry] of sizes.entries()) {
      const current_size = { ...size, ...geometry };
      const prompt = `\u001b[2J\u001b[HRestored session: Wed Oct 7\u001b[2;1H\u001b[34mclouds\u001b[0m@host ~ % `;
      const payload = encoder.encode(prompt);
      const snapshot_id = `snapshot-${index}`;
      await renderer.restoreCheckpoint(current_size, history.map((row) => row.text), payload, new Uint8Array(), "0", snapshot_id);
      expect(await renderer.syncHistory({ snapshot_id, rows: history })).toBe(true);
      await vi.waitFor(expectVisibleRows);
      let terminal = activeTerminal();
      const screen = container.querySelector<HTMLElement>(".xterm-screen")!;
      screen.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: -120 }));
      await vi.waitFor(() => {
        expect(terminal.buffer.active.viewportY).toBeLessThan(terminal.buffer.active.baseY);
        expectVisibleRows();
      });
      await renderer.write(encoder.encode("cccclc"), "6", "0");
      await vi.waitFor(expectVisibleRows);
      terminal.scrollToBottom();
      await vi.waitFor(() => {
        expect(terminal.buffer.active.viewportY).toBe(terminal.buffer.active.baseY);
        expectVisibleRows();
        expect(rowContainer().children[1].textContent?.trimEnd()).toBe("clouds@host ~ % cccclc");
      });
      terminal.scrollLines(-3);
      await vi.waitFor(() => expect(terminal.buffer.active.viewportY).toBeLessThan(terminal.buffer.active.baseY));
    }
  });
});

describe("terminal font measurement", () => {
  async function measuredViewport(ratio: number) {
    vi.stubGlobal("devicePixelRatio", ratio);
    vi.stubGlobal("OffscreenCanvas", class {
      getContext() {
        return {
          font: "",
          measureText() {
            if (this.font.startsWith("10px ")) return { width: 6, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 2 };
            if (this.font.startsWith("16px ")) return { width: 9.5, fontBoundingBoxAscent: 17, fontBoundingBoxDescent: 3 };
            return { width: 752 / 96, fontBoundingBoxAscent: 14, fontBoundingBoxDescent: 3 };
          },
        };
      }
    });
    const viewport = document.createElement("div");
    const width = vi.spyOn(viewport, "clientWidth", "get").mockReturnValue(752);
    const height = vi.spyOn(viewport, "clientHeight", "get").mockReturnValue(618);
    await renderer.recreate(size);
    renderer.setViewport(viewport);
    const screen = container.querySelector<HTMLElement>(".xterm-screen")!;
    vi.spyOn(screen, "getBoundingClientRect").mockImplementation(() =>
      new DOMRect(0, 0, parseFloat(screen.style.width), parseFloat(screen.style.height)));
    return { screen, width, height };
  }

  it.each([1, 1.25, 2])("fits the same viewport from full and split grids at pixel ratio %s", async (ratio) => {
    const { screen, width } = await measuredViewport(ratio);
    for (const [columns, pixels] of [[128, 1003], [95, 744], [96, 752], [39, 306]]) {
      await renderer.resize({ ...size, columns, rows: 30 });
      expect(screen.style.width).toBe(`${pixels}px`);
      expect(renderer.proposeDimensions()).toEqual({ columns: 96, rows: 30 });
    }
    width.mockReturnValue(751);
    expect(renderer.proposeDimensions()).toEqual({ columns: 95, rows: 30 });
    width.mockReturnValue(0);
    expect(renderer.proposeDimensions()).toBeNull();
  });

  it.each([1, 1.25, 2])("scales and lays out a split from the full grid at pixel ratio %s", async (ratio) => {
    const { screen } = await measuredViewport(ratio);
    await renderer.resize({ ...size, columns: 39, rows: 30 });
    // Multiplying the rounded pane width (306px / 39) by 96 would be 753px.
    const layout = vi.fn();
    const stopLayout = renderer.observeCellDimensions(layout);
    const fit = vi.fn();
    const stopFit = renderer.observeGridFit({ columns: 96, rows: 30 }, 13, fit);
    await vi.waitFor(() => expect(fit).toHaveBeenLastCalledWith({ size: 13, clipped: false }));
    expect(layout.mock.lastCall![0].width * 96).toBeCloseTo(752);
    stopFit();
    stopLayout();

    const terminal = activeTerminal();
    const resize = vi.spyOn(terminal, "resize");
    const stopScale = renderer.observeGridFit({ columns: 78, rows: 24 }, 13, ({ size }) => renderer.setFontSize(13, size));
    await vi.waitFor(() => expect(terminal.options.fontSize).toBe(16));
    expect(screen.style.width).toBe("371px");
    expect(renderer.proposeDimensions()).toEqual({ columns: 96, rows: 30 });
    expect(resize).not.toHaveBeenCalled();
    expect(on_input).not.toHaveBeenCalled();
    stopScale();
  });

  it("fits a split locally while proposing the shared grid at the preferred font size", async () => {
    const { screen, width, height } = await measuredViewport(1.25);
    await renderer.resize({ ...size, columns: 39, rows: 30 });
    const terminal = activeTerminal();
    renderer.focus();
    const textarea = container.querySelector("textarea")!;
    expect(screen.style.width).toBe("306px");
    expect(renderer.proposeDimensions()).toEqual({ columns: 96, rows: 30 });

    renderer.setFontSize(13, 10);
    expect(terminal.options.fontSize).toBe(10);
    expect(screen.style.width).toBe("234px");
    expect(renderer.cellDimensions()?.width).toBe(6);
    expect(renderer.proposeDimensions()).toEqual({ columns: 96, rows: 30 });
    width.mockReturnValue(751);
    height.mockReturnValue(480);
    expect(renderer.proposeDimensions()).toEqual({ columns: 95, rows: 24 });
    expect([terminal.cols, terminal.rows]).toEqual([39, 30]);
    expect(document.activeElement).toBe(textarea);

    renderer.setFontSize(13);
    expect(terminal.options.fontSize).toBe(13);
    expect(screen.style.width).toBe("306px");
    expect(renderer.proposeDimensions()).toEqual({ columns: 95, rows: 24 });
    expect(document.activeElement).toBe(textarea);
  });

  it("uses measured bounds when the painted cells disagree with the renderer metrics", () => {
    const viewport = document.createElement("div");
    vi.spyOn(viewport, "clientWidth", "get").mockReturnValue(720);
    vi.spyOn(viewport, "clientHeight", "get").mockReturnValue(480);
    const screen = container.querySelector<HTMLElement>(".xterm-screen")!;
    vi.spyOn(screen, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, size.columns * 9, size.rows * 20));
    renderer.setViewport(viewport);
    expect(renderer.proposeDimensions()).toEqual({ columns: 80, rows: 24 });
  });

  it("changes the live font in place without disturbing input focus, scrollback or the replay cursor", async () => {
    const output = encoder.encode("older\r\ncurrent\r\nlast");
    await renderer.write(output, String(output.length), "0");
    const terminal = activeTerminal();
    expect(terminal.options.fontSize).toBe(13);
    renderer.focus();
    const textarea = container.querySelector("textarea")!;
    terminal.scrollToTop();

    for (const font_size of [17, 13]) {
      renderer.setFontSize(font_size);
      expect(activeTerminal()).toBe(terminal);
      expect(terminal.options.fontSize).toBe(font_size);
      expect(document.activeElement).toBe(textarea);
      expect(terminal.buffer.active.viewportY).toBe(0);
      expect(terminal.buffer.active.getLine(0)?.translateToString(true)).toBe("older");
      expect(terminal.buffer.active.getLine(2)?.translateToString(true)).toBe("last");
      expect(renderer.resumeSequence()).toBe(String(output.length));
    }
    expect(on_input).not.toHaveBeenCalled();
  });

  it("uses the selected font when showing earlier and newly cached sessions", async () => {
    const first: SessionSummary = { target: { kind: "local" }, session_id: "first", name: "first",
      status: "running", terminal_size: size, next_sequence: "0" };
    const visible = () => activeTerminal(container.querySelector<HTMLElement>(".terminal-session:not([hidden])")!);
    renderer.selectSession(first);
    await renderer.write(encoder.encode("first"), "5", "0");
    const cached = visible();
    renderer.selectSession({ ...first, session_id: "other" });
    renderer.setFontSize(16);
    const later = { ...first, session_id: "later" };
    await renderer.sessionRenderer(later).write(encoder.encode("new"), "3", "0");

    renderer.selectSession(first);
    expect(visible()).toBe(cached);
    expect(cached.options.fontSize).toBe(16);
    expect(cached.element?.querySelector<HTMLElement>(".xterm-rows")?.style.letterSpacing).toBe("0px");
    expect(cached.buffer.active.getLine(0)?.translateToString(true)).toBe("first");
    expect(renderer.resumeSequence()).toBe("5");
    renderer.selectSession(later);
    expect(visible().options.fontSize).toBe(16);
    expect(visible().buffer.active.getLine(0)?.translateToString(true)).toBe("new");
    expect(renderer.resumeSequence()).toBe("3");
  });

  it("keeps the latest font when a history replay started at the old size becomes visible", async () => {
    const payload = encoder.encode("live");
    await renderer.restoreCheckpoint(size, [], payload, new Uint8Array(), "4", "snapshot");
    const pending = renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] });
    expect(document.querySelector(".terminal-measurement")).not.toBeNull();
    renderer.setFontSize(15);
    expect(await pending).toBe(true);
    expect(activeTerminal().options.fontSize).toBe(15);
    expect(activeTerminal().buffer.normal.getLine(0)?.translateToString(true)).toBe("older");
    expect(renderer.resumeSequence()).toBe("4");
  });

  it("measures a font change in a hidden split without leaving its contents offscreen", async () => {
    await renderer.write(encoder.encode("split"), "5", "0");
    const rows = rowContainer();
    container.hidden = true;
    renderer.setFontSize(18);
    container.hidden = false;
    expect(activeTerminal().options.fontSize).toBe(18);
    expect(rowContainer()).toBe(rows);
    expect(rows.style.letterSpacing).toBe("0px");
    expect(document.querySelector(".terminal-measurement")).toBeNull();
  });

  it("opens the live terminal with measurable glyph widths", async () => {
    await renderer.write(encoder.encode("compact"), "7", "0");
    expect(rowContainer().style.letterSpacing).toBe("0px");
  });

  it("measures staged history without adding visual spaces when it becomes live", async () => {
    await renderer.restoreCheckpoint(size, [], encoder.encode("live"), new Uint8Array(), "0", "snapshot");
    const previous = rowContainer();
    const pending = renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] });
    expect(rowContainer()).toBe(previous);
    expect(await pending).toBe(true);
    expect(rowContainer()).not.toBe(previous);
    await vi.waitFor(() => expect(rowContainer().textContent).toContain("live"));
    expectMeasuredSpacing(rowContainer());
    expect(document.querySelectorAll(".terminal-measurement")).toHaveLength(0);
  });

  it("keeps the focused textarea and live DOM through replacing resize checkpoints", async () => {
    await renderer.restoreCheckpoint(size, [], encoder.encode("first"), new Uint8Array(), "0", "first");
    const previous = rowContainer();
    const textarea = container.querySelector<HTMLTextAreaElement>("textarea")!;
    renderer.focus();
    expect(document.activeElement).toBe(textarea);
    await renderer.restoreCheckpoint({ ...size, columns: 18 }, [], encoder.encode("next"), new Uint8Array([0xe2, 0x82]), "2", "next");
    await renderer.write(new Uint8Array([0xac]), "3", "2");
    expect(rowContainer()).toBe(previous);
    expect(container.querySelector("textarea")).toBe(textarea);
    expect(document.activeElement).toBe(textarea);
    await vi.waitFor(() => expect(rowContainer().textContent).toContain("next€"));
    expect(renderer.resumeSequence()).toBe("3");
  });

  it("measures history outside hidden session ancestors and preserves focus on activation", async () => {
    await renderer.restoreCheckpoint(size, [], encoder.encode("live"), new Uint8Array(), "0", "snapshot");
    const textarea = container.querySelector<HTMLTextAreaElement>("textarea")!;
    renderer.focus();
    container.hidden = true;
    const pending = renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] });
    const host = document.querySelector<HTMLElement>(".terminal-measurement")!;
    expect(host.parentElement).toBe(document.body);
    expect(host.style.visibility).toBe("hidden");
    expect(host.style.display).not.toBe("none");
    container.hidden = false;
    expect(await pending).toBe(true);
    expect(document.activeElement).not.toBe(textarea);
    expect(document.activeElement).toBe(container.querySelector("textarea"));
    expect(rowContainer().style.letterSpacing).toBe("0px");
    expect(document.querySelectorAll(".terminal-measurement")).toHaveLength(0);
  });

  it.each(["cancel", "dispose"])("removes a pending history measurement host on %s", async (transition) => {
    await renderer.restoreCheckpoint(size, [], encoder.encode("live"), new Uint8Array(), "0", "snapshot");
    const previous = rowContainer();
    const pending = renderer.syncHistory({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] });
    expect(document.querySelectorAll(".terminal-measurement")).toHaveLength(1);
    if (transition === "cancel") renderer.cancelHistory();
    else renderer.dispose();
    expect(await pending).toBe(false);
    expect(document.querySelectorAll(".terminal-measurement")).toHaveLength(0);
    if (transition === "cancel") expect(rowContainer()).toBe(previous);
  });

  it("retains measured glyph spacing when a hidden cached session is selected", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "background", name: "background",
      status: "running", terminal_size: size, next_sequence: "0" };
    const background = renderer.sessionRenderer(session);
    await background.restoreCheckpoint(size, [], encoder.encode("background"), new Uint8Array(), "0", "snapshot");
    expect(container.querySelector<HTMLElement>(".terminal-session[hidden]")).not.toBeNull();
    const pending = background.syncHistory!({ snapshot_id: "snapshot", rows: [{ text: "older", wrapped: false }] });
    expect(await pending).toBe(true);
    renderer.selectSession(session);
    const selected = container.querySelector<HTMLElement>(".terminal-session:not([hidden]) .xterm-rows")!;
    await vi.waitFor(() => expect(selected.textContent).toContain("background"));
    expectMeasuredSpacing(selected);
    expect(document.querySelectorAll(".terminal-measurement")).toHaveLength(0);
  });

  it("shows a restored tab with correct spacing before its first visible refresh", async () => {
    const session: SessionSummary = { target: { kind: "local" }, session_id: "background", name: "background",
      status: "running", terminal_size: size, next_sequence: "0" };
    const background = renderer.sessionRenderer(session);
    await background.restoreCheckpoint(size, [], encoder.encode("background"), new Uint8Array(), "0", "snapshot");
    const rows = container.querySelector<HTMLElement>(".terminal-session[hidden] .xterm-rows")!;
    await vi.waitFor(() => expect(rows.textContent).toContain("background"));
    renderer.selectSession(session);
    // The browser can paint the cached rows before xterm processes refresh().
    expect(rows.closest("[hidden]")).toBeNull();
    expectMeasuredSpacing(rows);
  });

  it("measures new glyphs under a hidden pane and releases the measurements on disposal", async () => {
    container.hidden = true;
    await renderer.restoreCheckpoint(size, [], encoder.encode("plain \x1b[1mbold"), new Uint8Array(), "0");
    await vi.waitFor(() => expect(rowContainer().textContent).toContain("plain bold"));
    container.hidden = false;
    expectMeasuredSpacing(rowContainer());
    renderer.dispose();
    await vi.waitFor(() => expect(document.querySelector(".xterm-width-cache-measure-container")).toBeNull());
  });
});
