// @vitest-environment jsdom
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Terminal } from "@xterm/xterm";
import type { SessionSummary, TerminalSize } from "../../lib/types";
import { XtermRenderer, type AttachmentRenderer } from "./XtermRenderer";

const original_get_context = vi.hoisted(() => {
  const original = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  return original;
});
afterAll(() => { HTMLCanvasElement.prototype.getContext = original_get_context; });

const size: TerminalSize = { columns: 24, rows: 4, pixel_width: null, pixel_height: null };
const encoder = new TextEncoder();
const zero = { above_latest: false, new_output: false };
const reviewing = { above_latest: true, new_output: false };
const unread = { above_latest: true, new_output: true };
const history = Array.from({ length: 16 }, (_, index) => `log line ${index}`);
let terminals: Terminal[];
let owner: HTMLElement;
let renderer: XtermRenderer;
let sequence: number;

beforeEach(() => {
  terminals = [];
  sequence = 0;
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  vi.stubGlobal("OffscreenCanvas", class {
    getContext() {
      return { font: "", measureText: (text: string) => ({ width: text.length * 8, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 2 }) };
    }
  });
  vi.stubGlobal("matchMedia", () => ({ matches: false, addListener() {}, removeListener() {} }));
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => setTimeout(() => callback(performance.now()), 0));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
  const open = Terminal.prototype.open;
  vi.spyOn(Terminal.prototype, "open").mockImplementation(function (this: Terminal, container) {
    terminals.push(this);
    return open.call(this, container);
  });
  owner = document.createElement("div");
  document.body.append(owner);
  renderer = new XtermRenderer(owner, vi.fn(), size);
});

afterEach(async () => {
  renderer.dispose();
  await Promise.resolve();
  owner.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function activeTerminal(): Terminal {
  return terminals.find((terminal) => terminal.element?.closest(".terminal-session:not([hidden])") && owner.contains(terminal.element))!;
}

function topLine(terminal: Terminal): string | undefined {
  const buffer = terminal.buffer.active;
  return buffer.getLine(buffer.viewportY)?.translateToString(true);
}

function write(text: string, target: Pick<AttachmentRenderer, "write"> = renderer): Promise<void> {
  const data = encoder.encode(text);
  const start = sequence;
  sequence += data.length;
  return target.write(data, String(sequence), String(start));
}

function session(session_id: string): SessionSummary {
  return { target: { kind: "local" }, session_id, name: session_id, status: "running", terminal_size: size, next_sequence: "0" };
}

describe("latest terminal output", () => {
  it("updates only the distance subscriber while scrolling and stays quiet at latest or unread", async () => {
    const { getReviewDistance, subscribeReviewDistance } = renderer;
    const distances: number[] = [];
    const status = vi.fn(() => getReviewDistance());
    const stop = subscribeReviewDistance(() => distances.push(getReviewDistance()));
    renderer.subscribeLatestOutput(status);
    await write(history.join("\r\n"));
    expect(distances).toEqual([]);
    const terminal = activeTerminal();
    terminal.scrollToLine(2);
    terminal.scrollLines(1);
    await write("\r\n");
    expect(distances).toEqual([10, 9, 10]);
    expect(status).toHaveBeenCalledTimes(1);
    expect(status).toHaveReturnedWith(10);
    await write("\r\nnew output");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    expect(getReviewDistance()).toBe(0);
    expect(status).toHaveLastReturnedWith(0);
    await write("\r\nmore output");
    terminal.scrollToTop();
    renderer.jumpToLatestOutput();
    await write("\r\nlive");
    expect(distances).toEqual([10, 9, 10, 0]);
    stop();
    terminal.scrollLines(-1);
    expect(getReviewDistance()).toBe(1);
    expect(distances).toHaveLength(4);
  });

  it("counts physical rows for wrapped text and hides distance on blank and alternate screens", async () => {
    const terminal = activeTerminal();
    await write("\r\n".repeat(12));
    terminal.scrollToTop();
    expect(renderer.getReviewDistance()).toBe(0);
    terminal.scrollToBottom();
    await write("\x1bc" + "x".repeat(size.columns * 8));
    terminal.scrollToTop();
    expect(renderer.getReviewDistance()).toBe(4);
    await write("\x1b[?1049h");
    expect(renderer.getReviewDistance()).toBe(0);
    await write("\x1b[?1049l");
    expect(renderer.getReviewDistance()).toBe(4);
    renderer.dispose();
    expect(renderer.getReviewDistance()).toBe(0);
  });

  it("clears a reviewed distance when a blank checkpoint replaces previous text", async () => {
    await write(history.join("\r\n"));
    activeTerminal().scrollToTop();
    expect(renderer.getReviewDistance()).toBe(12);
    await renderer.restoreCheckpoint(size, history.map(() => ""), new Uint8Array(), new Uint8Array(), "0");
    expect(renderer.getReviewDistance()).toBe(0);
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
  });

  it("publishes the selected tab's distance even when both tabs are reviewing output", async () => {
    const first = session("first");
    const second = session("second");
    const first_stream = renderer.sessionRenderer(first);
    renderer.selectSession(first);
    await write(history.join("\r\n"), first_stream);
    activeTerminal().scrollToLine(2);
    renderer.selectSession(second);
    await write(history.join("\r\n"));
    activeTerminal().scrollToLine(7);
    const distances: number[] = [];
    const change = vi.fn();
    renderer.subscribeReviewDistance(() => distances.push(renderer.getReviewDistance()));
    renderer.subscribeLatestOutput(change);
    await write("\r\nhidden", first_stream);
    expect(renderer.getReviewDistance()).toBe(5);
    renderer.selectSession(first);
    renderer.selectSession(second);
    expect(distances).toEqual([11, 5]);
    expect(change).not.toHaveBeenCalled();
    renderer.retainSessions(new Set());
    expect(distances).toEqual([11, 5, 0]);
  });

  it("tracks the visible preview and the replacement adapter without publishing staged writes", async () => {
    const payload = encoder.encode("screen");
    const empty = new Uint8Array();
    const distances: number[] = [];
    renderer.subscribeReviewDistance(() => distances.push(renderer.getReviewDistance()));
    await renderer.restoreCheckpoint(size, history, payload, empty, "0");
    activeTerminal().scrollToLine(3);
    await renderer.restoreCheckpoint(size, history.slice(-2), payload, empty, "0", "snapshot");
    expect(distances).toEqual([13, 2]);
    expect(await renderer.syncHistory({
      terminal_size: size, rows: history.map((text) => ({ text, wrapped: false })),
      payload, input_prefix: empty, sequence: "0", snapshot_id: "snapshot", scrollback_limit: "8",
    })).toBe(true);
    activeTerminal().scrollLines(1);
    expect(distances).toEqual([13, 2, 8, 7]);
  });

  it("leaves selection, scrollback and application mouse handling in place on a pane click", async () => {
    await write(history.join("\r\n"));
    const terminal = activeTerminal();
    expect(renderer.canRevealOnClick()).toBe(true);
    terminal.select(0, terminal.buffer.active.baseY, 3);
    expect(renderer.canRevealOnClick()).toBe(false);
    terminal.clearSelection();
    terminal.scrollToTop();
    expect(renderer.canRevealOnClick()).toBe(false);
    terminal.scrollToBottom();
    await write("\x1b[?1000h");
    expect(renderer.canRevealOnClick()).toBe(false);
    await write("\x1b[?1000l\x1b[?1049h");
    expect(renderer.canRevealOnClick()).toBe(false);
    await write("\x1b[?1049l");
    expect(renderer.canRevealOnClick()).toBe(true);
  });

  it("locates the live cursor at the final cell while wrap is pending", async () => {
    await write("x".repeat(size.columns));
    const terminal = activeTerminal();
    expect(terminal.buffer.active.cursorX).toBe(size.columns);
    const screen = terminal.element!.querySelector(".xterm-screen")!;
    vi.spyOn(screen, "getBoundingClientRect").mockReturnValue(new DOMRect(200, 50, 240, 80));
    expect(renderer.liveCursorRect()).toMatchObject({ left: 430, top: 50, width: 10, height: 20 });
    expect(renderer.jumpToLatestOutput()).toBeUndefined();
  });

  it("skips cursor measurement while reviewing even blank scrollback", async () => {
    await write("\r\n".repeat(12));
    const terminal = activeTerminal();
    terminal.scrollToTop();
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
    const measure = vi.spyOn(terminal.element!.querySelector(".xterm-screen")!, "getBoundingClientRect");
    expect(renderer.liveCursorRect()).toBeUndefined();
    expect(measure).not.toHaveBeenCalled();
    expect(terminal.buffer.active.viewportY).toBe(0);
  });

  it("keeps the reviewed line, flags new text once, and jumps to the bottom", async () => {
    const change = vi.fn();
    const stop = renderer.subscribeLatestOutput(change);
    const blank = renderer.getLatestOutputStatus();
    expect(blank).toEqual(zero);
    await write(history.join("\r\n"));
    expect(renderer.getLatestOutputStatus()).toBe(blank);
    expect(change).not.toHaveBeenCalled();

    const terminal = activeTerminal();
    terminal.scrollToLine(2);
    const reviewed_line = topLine(terminal);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    expect(change).toHaveBeenCalledTimes(1);
    await write("\x1b[?25l\x1b[31m\x1b[?1h");
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    expect(change).toHaveBeenCalledTimes(1);
    await write("\r\nnew output");
    expect(topLine(terminal)).toBe(reviewed_line);
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    expect(change).toHaveBeenCalledTimes(2);
    await write("\r\nmore output");
    expect(change).toHaveBeenCalledTimes(2);

    const screen = terminal.element!.querySelector(".xterm-screen")!;
    vi.spyOn(screen, "getBoundingClientRect").mockReturnValue(new DOMRect(200, 50, 240, 80));
    const cursor = renderer.jumpToLatestOutput();
    expect(cursor).toMatchObject({ left: 310, top: 110, width: 10, height: 20 });
    expect(terminal.buffer.active.viewportY).toBe(terminal.buffer.active.baseY);
    expect(renderer.getLatestOutputStatus()).toBe(blank);
    expect(change).toHaveBeenCalledTimes(3);
    expect(renderer.jumpToLatestOutput()).toBeUndefined();
    stop();
  });

  it("raises unread only when a blank reviewing pane receives printable output", async () => {
    await write("\r\n".repeat(12));
    const terminal = activeTerminal();
    terminal.scrollToTop();
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
    await write("new output");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    terminal.scrollToBottom();
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
  });

  it("recognizes retained rows after a scrollback trim and ignores a trailing blank line", async () => {
    const terminal = activeTerminal();
    terminal.options.scrollback = 4;
    await write(history.join("\r\n"));
    terminal.scrollToLine(1);
    const reviewed_line = topLine(terminal);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    await write("\r\n");
    expect(topLine(terminal)).toBe(reviewed_line);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    await write("fresh");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
  });

  it("keeps viewport and unread state separate for each cache and ignores hidden writes", async () => {
    const first = session("first");
    const second = session("second");
    const first_stream = renderer.sessionRenderer(first);
    renderer.selectSession(first);
    await write(history.join("\r\n"), first_stream);
    activeTerminal().scrollToLine(2);
    const reviewed_line = topLine(activeTerminal());
    renderer.selectSession(second);
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
    await write("\r\nhidden output", first_stream);
    renderer.selectSession(first);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    expect(topLine(activeTerminal())).toBe(reviewed_line);
    await write("\r\nvisible output", first_stream);
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    renderer.selectSession(second);
    expect(renderer.getLatestOutputStatus()).toEqual(zero);
    renderer.selectSession(first);
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    expect(topLine(activeTerminal())).toBe(reviewed_line);
  });

  it.each(["review", "jump"])("keeps a deep history %s through a short checkpoint preview and fresh output", async (action) => {
    const payload = encoder.encode("one\r\ntwo\r\nthree\r\nfour");
    const empty = new Uint8Array();
    await renderer.restoreCheckpoint(size, history, payload, empty, "0");
    activeTerminal().scrollToLine(3);
    await renderer.restoreCheckpoint(size, history.slice(-2), payload, empty, "0", "snapshot");
    expect(topLine(activeTerminal())).toBe(history[14]);
    const pending = renderer.syncHistory({
      terminal_size: size, rows: history.map((text) => ({ text, wrapped: false })),
      payload, input_prefix: empty, sequence: "0", snapshot_id: "snapshot", scrollback_limit: "128",
    });
    await write("\r\nfresh output");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    if (action === "jump") renderer.jumpToLatestOutput();
    expect(await pending).toBe(true);
    expect(topLine(activeTerminal())).toBe(action === "jump" ? "two" : history[3]);
    expect(renderer.getLatestOutputStatus()).toEqual(action === "jump" ? zero : unread);
  });

  it("preserves a reviewed position through a staged restore without flagging hydrated history", async () => {
    const payload = encoder.encode("screen");
    const empty = new Uint8Array();
    await renderer.restoreCheckpoint(size, history, payload, empty, "0", "snapshot");
    const previous = activeTerminal();
    previous.scrollToLine(3);
    const reviewed_line = topLine(previous);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    expect(await renderer.syncHistory({
      terminal_size: size,
      rows: ["earlier line", ...history].map((text) => ({ text, wrapped: false })),
      payload, input_prefix: empty, sequence: "0", snapshot_id: "snapshot", scrollback_limit: "128",
    })).toBe(true);
    expect(activeTerminal()).not.toBe(previous);
    expect(topLine(activeTerminal())).toBe(reviewed_line);
    expect(renderer.getLatestOutputStatus()).toEqual(reviewing);
    await write("\r\nnew text");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
    await renderer.restoreCheckpoint(size, history, payload, empty, String(sequence), "new-snapshot");
    expect(renderer.getLatestOutputStatus()).toEqual(unread);
  });
});
