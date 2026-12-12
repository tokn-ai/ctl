// @vitest-environment jsdom
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Terminal } from "@xterm/xterm";
import type { SessionSummary, TerminalSize } from "../../lib/types";
import { FIND_REVEAL_EVENT, TerminalFind } from "./terminalFind";
import { XtermRenderer } from "./XtermRenderer";

const original_get_context = vi.hoisted(() => {
  const original = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  return original;
});
afterAll(() => { HTMLCanvasElement.prototype.getContext = original_get_context; });

const encoder = new TextEncoder();
const size: TerminalSize = { columns: 12, rows: 4, pixel_width: null, pixel_height: null };
const empty = new Uint8Array();
let terminals: Terminal[];
let owner: HTMLElement;
let renderer: XtermRenderer;

beforeEach(() => {
  terminals = [];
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
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function activeTerminal(): Terminal {
  return terminals.find((terminal) => terminal.element?.closest(".terminal-session:not([hidden])") && owner.contains(terminal.element))!;
}

async function matches(total: number): Promise<void> {
  await vi.waitFor(() => expect(renderer.getFindStatus()).toMatchObject({ total, searching: false }));
}

describe("terminal scrollback search", () => {
  it("resumes an exact match after releasing the index and ignores a stale range", async () => {
    const text = encoder.encode("log log log");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "log" });
    await matches(3);
    renderer.navigateFind(1);
    const range = renderer.getFindRange();
    expect(range?.start).toEqual({ x: 4, y: 0 });
    renderer.clearFind();
    renderer.find({ term: "log" }, range);
    await matches(3);
    expect(renderer.getFindStatus().current).toBe(2);
    renderer.clearFind();
    renderer.find({ term: "log" }, { start: { x: 4, y: 0 }, end: { x: 6, y: 0 } });
    await matches(3);
    expect(renderer.getFindStatus().current).toBe(1);
  });

  it("starts at the selected occurrence, including a soft wrap, then navigates normally", async () => {
    const text = encoder.encode("foo bar\r\n123456789foo bar\r\nfoo bar");
    await renderer.write(text, String(text.length));
    const terminal = activeTerminal();
    terminal.select(9, 1, 7);
    const term = renderer.getFindSelection();
    expect(term).toBe("foo bar");
    renderer.find({ term });
    await matches(3);
    expect(renderer.getFindStatus().current).toBe(2);
    expect(terminal.getSelectionPosition()?.start).toEqual({ x: 9, y: 1 });
    renderer.navigateFind(1);
    expect(renderer.getFindStatus().current).toBe(3);
    renderer.clearFind();
    expect(renderer.getFindSelection()).toBe("");
  });

  it("preserves selected spaces and avoids reading a multiline selection into Find", async () => {
    const text = encoder.encode("  word  \r\nnext");
    await renderer.write(text, String(text.length));
    const terminal = activeTerminal();
    terminal.select(1, 0, 6);
    expect(renderer.getFindSelection()).toBe(" word ");
    terminal.selectAll();
    const read = vi.spyOn(terminal, "getSelection");
    expect(renderer.getFindSelection()).toBe("");
    expect(read).not.toHaveBeenCalled();
    expect(terminal.hasSelection()).toBe(true);
  });

  it("reveals combined and wide cells across a natural wrap and never joins hard lines", async () => {
    await renderer.resize({ ...size, columns: 6 });
    await renderer.write(encoder.encode("abcde\u0301界F\r\nABC\r\n界F"), "25");
    renderer.find({ term: "É界f" });
    expect(renderer.getFindStatus().searching).toBe(true);
    await matches(1);
    expect(activeTerminal().getSelectionPosition()).toEqual({ start: { x: 4, y: 0 }, end: { x: 3, y: 1 } });
    await vi.waitFor(() => expect(owner.querySelectorAll(".terminal-find-current")).toHaveLength(2));
    renderer.find({ term: "É界F", case_sensitive: true });
    await matches(0);
    renderer.find({ term: "é界F", case_sensitive: true });
    await matches(1);
    expect(activeTerminal().getSelectionPosition()).toEqual({ start: { x: 4, y: 0 }, end: { x: 3, y: 1 } });
    renderer.find({ term: "c界" });
    await matches(0);
    expect(activeTerminal().hasSelection()).toBe(false);
  });

  it("rechecks an unchanged query when match case toggles and applies it to live output", async () => {
    await renderer.write(encoder.encode("Log log"), "7");
    renderer.find({ term: "log" });
    await matches(2);
    expect(activeTerminal().getSelection()).toBe("Log");
    renderer.find({ term: "log", case_sensitive: true });
    await matches(1);
    expect(activeTerminal().getSelection()).toBe("log");
    await renderer.write(encoder.encode("\r\nLOG log"), "16");
    await matches(2);
    renderer.navigateFind(1);
    expect(activeTerminal().getSelectionPosition()).toEqual({ start: { x: 4, y: 1 }, end: { x: 7, y: 1 } });
    renderer.find({ term: "log", case_sensitive: false });
    await matches(4);
    expect(activeTerminal().getSelection()).toBe("Log");
  });

  it("preserves a printed space at the margin of a wrapped search match", async () => {
    await renderer.resize({ ...size, columns: 6 });
    const text = encoder.encode("hello world");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "hello world" });
    await matches(1);
    expect(activeTerminal().getSelection()).toBe("hello world");
    renderer.find({ term: "helloworld" });
    await matches(0);
  });

  it("checks whole words with Unicode neighbors, case, and live edits", async () => {
    const text = encoder.encode("log logs log2 log_id pre_log\r\nLog [log] 界log log界 𐐀log log𐐀 log\u0338");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "log" });
    await matches(12);
    renderer.find({ term: "log", whole_word: true });
    await matches(3);
    renderer.find({ term: "log", whole_word: true, case_sensitive: true });
    await matches(2);
    const more = encoder.encode("\r\nlog");
    await renderer.write(more, String(text.length + more.length));
    await matches(3);
    await renderer.write(encoder.encode("s"), String(text.length + more.length + 1));
    await matches(2);
  });

  it("defers a word at the end of a scan slice and checks both sides of soft wraps", async () => {
    await renderer.resize({ ...size, columns: 4 });
    const text = encoder.encode("\r\n".repeat(127) + " logx\r\n log!\r\nxxxxlog\r\n...log\r\n log\r\nother");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "log", whole_word: true });
    await matches(3);
    expect(activeTerminal().getSelection()).toBe("log");
    renderer.navigateFind(1);
    expect(activeTerminal().getSelectionPosition()?.start.y).toBe(129);
  });

  it("checks both neighbors of a single-character query across row boundaries", async () => {
    await renderer.resize({ ...size, columns: 3 });
    const text = encoder.encode("  ax\r\nxxxa\r\n  a!\r\n...a\r\na");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "a", whole_word: true });
    await matches(3);
  });

  it("signals one painted segment per reveal and leaves the outer viewport alone on live updates", async () => {
    const targets: (EventTarget | null)[] = [];
    owner.addEventListener(FIND_REVEAL_EVENT, (event) => targets.push(event.target));
    await renderer.resize({ ...size, columns: 6 });
    const text = encoder.encode("hello world\r\no w");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "o w" });
    await matches(2);
    await vi.waitFor(() => expect(targets).toHaveLength(1));
    expect(owner.querySelectorAll(".terminal-find-current")).toHaveLength(2);
    expect(targets[0]).toBe(owner.querySelector(".terminal-find-current"));

    renderer.navigateFind(1);
    await vi.waitFor(() => expect(targets).toHaveLength(2));
    expect(targets[1]).toBe(owner.querySelector(".terminal-find-current"));
    const more = encoder.encode("\r\no w\r\no w");
    await renderer.write(more, String(text.length + more.length));
    await matches(4);
    await vi.waitFor(() => expect(owner.querySelectorAll(".terminal-find-highlight")).toHaveLength(4));
    activeTerminal().scrollToTop();
    await new Promise(requestAnimationFrame);
    expect(targets).toHaveLength(2);

    renderer.navigateFind(-1);
    renderer.clearFind();
    await new Promise(requestAnimationFrame);
    expect(targets).toHaveLength(2);
    expect(owner.querySelector(".terminal-find-overlay")).toBeNull();
  });

  it("navigates literal matches, wraps the count, and clears the find decorations", async () => {
    await renderer.write(encoder.encode("a+b\r\nA+B\r\naxb"), "13");
    const updates = vi.fn();
    const stop = renderer.subscribeFind(updates);
    renderer.find({ term: "a+b" });
    await matches(2);
    expect(renderer.getFindStatus().current).toBe(1);
    renderer.navigateFind(-1);
    expect(renderer.getFindStatus().current).toBe(2);
    expect(activeTerminal().getSelection()).toBe("A+B");
    renderer.navigateFind(1);
    expect(renderer.getFindStatus().current).toBe(1);
    stop();
    updates.mockClear();
    renderer.clearFind();
    expect(renderer.getFindStatus()).toEqual({ total: 0, current: 0, searching: false });
    expect(owner.querySelector(".terminal-find-overlay")).toBeNull();
    expect(updates).not.toHaveBeenCalled();
  });

  it("jumps directly to numbered matches and continues navigation from the selected result", async () => {
    const text = encoder.encode("hit hit hit\r\nr1\r\nr2\r\nr3\r\nr4\r\nhit");
    await renderer.write(text, String(text.length));
    renderer.find({ term: "hit" });
    await matches(4);
    const updates = vi.fn();
    const stop = renderer.subscribeFind(updates);
    renderer.jumpToFindMatch(2);
    expect(renderer.getFindStatus()).toMatchObject({ current: 2, total: 4, searching: false });
    expect(renderer.getFindRange()?.start).toEqual({ x: 4, y: 0 });
    expect(updates).toHaveBeenCalledOnce();
    stop();
    renderer.navigateFind(1);
    expect(renderer.getFindRange()?.start).toEqual({ x: 8, y: 0 });
    renderer.jumpToFindMatch(1);
    expect(renderer.getFindRange()?.start).toEqual({ x: 0, y: 0 });
    renderer.jumpToFindMatch(4);
    expect(renderer.getFindRange()?.start).toEqual({ x: 0, y: 5 });
    expect(renderer.getFindStatus().map?.active).toBe(5 / 6);
  });

  it("ignores invalid result numbers and jumps without a completed index", async () => {
    await renderer.write(encoder.encode("hit hit hit"), "11");
    renderer.find({ term: "hit" });
    renderer.jumpToFindMatch(2);
    await matches(3);
    expect(renderer.getFindStatus().current).toBe(1);
    renderer.jumpToFindMatch(2);
    const status = renderer.getFindStatus();
    const range = renderer.getFindRange();
    for (const invalid of [0, -1, 1.5, 4, NaN, Infinity, -Infinity, Number.MAX_SAFE_INTEGER]) {
      renderer.jumpToFindMatch(invalid);
      expect(renderer.getFindStatus()).toBe(status);
      expect(renderer.getFindRange()).toBe(range);
    }
    renderer.clearFind();
    renderer.jumpToFindMatch(1);
    expect(renderer.getFindRange()).toBeUndefined();
    expect(renderer.getFindStatus().current).toBe(0);
  });

  it("keeps overlapping matches navigable without tinting the active match twice", async () => {
    await renderer.resize({ ...size, columns: 10 });
    await renderer.write(encoder.encode("banana"), "6");
    renderer.find({ term: "ana" });
    await matches(2);
    const segments = () => Array.from(owner.querySelectorAll<HTMLElement>(".terminal-find-highlight"),
      ({ style }) => [style.left, style.width]);
    await vi.waitFor(() => expect(segments()).toEqual([["10%", "30%"], ["40%", "20%"]]));
    expect(activeTerminal().getSelection()).toBe("ana");
    renderer.navigateFind(1);
    await vi.waitFor(() => expect(segments()).toEqual([["30%", "30%"], ["10%", "20%"]]));
    expect(activeTerminal().getSelectionPosition()?.start.x).toBe(3);
  });

  it("refreshes matches for new output and for rewritten screen text", async () => {
    await renderer.write(encoder.encode("needle\r\n"), "8");
    renderer.find({ term: "needle" });
    await matches(1);
    await renderer.write(encoder.encode("needle"), "14");
    await matches(2);
    await renderer.write(encoder.encode("\r\x1b[2Kupdated"), "25");
    await matches(1);
    expect(renderer.getFindStatus().current).toBe(1);
  });

  it("drops trimmed matches and keeps the active result anchored", async () => {
    activeTerminal().options.scrollback = 3;
    const initial = encoder.encode("needle old\r\nr1\r\nr2\r\nneedle keep\r\nr4\r\nr5\r\nr6");
    await renderer.write(initial, String(initial.length));
    renderer.find({ term: "needle" });
    await matches(2);
    expect(renderer.getFindStatus().current).toBe(2);
    const tail = encoder.encode("\r\nr7\r\nneedle fresh");
    await renderer.write(tail, String(initial.length + tail.length));
    await vi.waitFor(() => expect(renderer.getFindStatus()).toMatchObject({ total: 2, current: 1, searching: false }));
    expect(renderer.getFindStatus().map?.marks).toEqual([1 / 7, 6 / 7]);
    expect(activeTerminal().getSelection()).toBe("needle");
    renderer.clearFind();
    expect(activeTerminal().hasSelection()).toBe(false);
  });

  it("maps hits by position in scrollback and updates their positions when the count stays the same", async () => {
    const text = encoder.encode(["hit", "hit", "hit", "r3", "r4", "r5", "hit", "r7", "r8", "hit"].join("\r\n"));
    await renderer.write(text, String(text.length));
    renderer.find({ term: "hit" });
    await matches(5);
    expect(renderer.getFindStatus().map?.marks).toEqual([0, 0.1, 0.2, 0.6, 0.9]);
    renderer.seekFind(0.5);
    expect(renderer.getFindStatus().current).toBe(4);
    expect(renderer.getFindStatus().map?.active).toBe(0.6);
    expect(activeTerminal().getSelectionPosition()?.start.y).toBe(6);
    renderer.seekFind(0);
    expect(activeTerminal().getSelectionPosition()?.start.y).toBe(0);
    renderer.seekFind(1);
    expect(activeTerminal().getSelectionPosition()?.start.y).toBe(9);
    const more = encoder.encode("\r\nr10");
    await renderer.write(more, String(text.length + more.length));
    await vi.waitFor(() => expect(renderer.getFindStatus().map?.active).toBe(9 / 11));
    renderer.find({ term: "r10" });
    await matches(1);
    expect(renderer.getFindStatus().map).toBeUndefined();
  });

  it("searches only the alternate screen while it is active", async () => {
    const primary = encoder.encode("needle\r\nneedle");
    await renderer.write(primary, String(primary.length));
    renderer.find({ term: "needle" });
    await matches(2);
    const alternate = encoder.encode("\x1b[?1049hneedle");
    await renderer.write(alternate, String(primary.length + alternate.length));
    await matches(1);
    const exit = encoder.encode("\x1b[?1049l");
    await renderer.write(exit, String(primary.length + alternate.length + exit.length));
    await matches(2);
  });

  it("tracks a restored history adapter and only scans the visible session", async () => {
    const background: SessionSummary = { target: { kind: "local" }, session_id: "background", name: "build",
      status: "running", terminal_size: size, next_sequence: "0" };
    const pane = renderer.sessionRenderer(background);
    await pane.write(encoder.encode("needle"), "6");
    await renderer.write(encoder.encode("visible"), "7");
    renderer.find({ term: "needle" });
    await matches(0);
    const history = ["needle old", ...Array.from({ length: 240 }, (_, row) => `line ${row}`)];
    await renderer.restoreCheckpoint(size, history, encoder.encode("needle live"), empty, "8");
    expect(await renderer.pendingHistory()).toBe(true);
    await matches(2);
    renderer.selectSession(background);
    expect(renderer.getFindStatus()).toEqual({ total: 0, current: 0, searching: false });
    renderer.find({ term: "needle" });
    await matches(1);
    expect(activeTerminal().getSelection()).toBe("needle");
  });

  it("breaks a large scan into slices and cancels it when the query or case mode changes", async () => {
    const length = 100_000;
    const getLine = vi.fn((row: number) => row < length ? {
      isWrapped: false,
      translateToString: () => row === length - 1 ? "last marker" : "log MARKER",
    } : undefined);
    const find = new TerminalFind();
    const buffer = { getLine, length, baseY: length - 4, viewportY: length - 4, cursorY: 0, type: "normal" };
    const terminal = {
      buffer: { active: buffer }, cols: 12, rows: 4,
      registerMarker: () => ({ line: buffer.baseY - 1, isDisposed: false, dispose: vi.fn() }),
      onScroll: () => ({ dispose: vi.fn() }),
      select: vi.fn(), getSelectionPosition: vi.fn(), scrollToLine: vi.fn(),
    } as unknown as Terminal;
    vi.useFakeTimers();
    find.setTerminal(terminal);
    find.find({ term: "log" });
    await vi.advanceTimersToNextTimerAsync();
    expect(find.getStatus().searching).toBe(true);
    expect(getLine.mock.calls.length).toBeLessThan(1_000);
    find.find({ term: "marker" });
    await vi.advanceTimersToNextTimerAsync();
    expect(find.getStatus().searching).toBe(true);
    find.find({ term: "marker", case_sensitive: true });
    await vi.runAllTimersAsync();
    expect(find.getStatus()).toEqual({ total: 1, current: 1, searching: false });
    expect(terminal.select).toHaveBeenCalledExactlyOnceWith(5, length - 1, 6);
    find.dispose();
    expect(vi.getTimerCount()).toBe(0);
  });
});
