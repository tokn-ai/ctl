// @vitest-environment jsdom
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Terminal } from "@xterm/xterm";
import type { SessionSummary, TerminalSize } from "../../lib/types";
import { FIND_REVEAL_EVENT, TerminalFind } from "./terminalFind";
import type { ReadHistoryFind } from "./HistoryWindow";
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

describe("Find with saved rows in Rust", () => {
  const prefix = 300;
  const total = prefix + 256;
  const saved = Array.from({ length: total }, (_, row) => ({
    text: row === 20 ? "界面 OLD" : row === 180 ? "old prompt" : "row " + row,
    wrapped: false,
  }));
  const payload = encoder.encode("old live\r\nnext\r\n>\r\n");
  const coverage = (loaded: number) => ({
    generation: "1", total_rows: String(loaded), deferred_rows: String(total - loaded), scrollback_limit: String(total),
  });
  const position = (row: number, scalar = 0) => (row - prefix) * size.columns + scalar;
  const ranges = [position(20, 3), position(20, 6), position(180), position(180, 3)];

  function page() {
    return terminals.find(term => term.element?.closest(".terminal-find-page") && owner.contains(term.element));
  }

  const read: ReadHistoryFind = async (_, action) => {
    if (action.kind === "search") return { ranges: action.case_sensitive ? ranges.slice(2) : [...ranges] };
    if (action.kind === "page") return { rows: saved.slice(action.first, action.first + action.count) };
    return null;
  };

  async function requestSearch(search: ReadHistoryFind = read) {
    const request = vi.fn<(depth: number, find_id?: number) => Promise<void>>().mockResolvedValue(undefined);
    const native = vi.fn(search);
    const unbind = renderer.bindHistoryRequest(request, true, native);
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "initial", coverage(64));
    expect(await renderer.syncHistory({ snapshot_id: "initial", rows: saved.slice(-64) })).toBe(true);
    renderer.find({ term: "old" });
    expect(request).toHaveBeenCalledExactlyOnceWith(total, expect.any(Number));
    const id = request.mock.calls[0][1]!;
    const install = async () => {
      await renderer.restoreCheckpoint(size, [], payload, empty, "100", "deep", coverage(total));
      expect(await renderer.syncHistory({
        snapshot_id: "deep", rows: saved.slice(prefix), find_prefix: { id, rows: prefix },
      })).toBe(true);
    };
    return { id, request, native, install, unbind };
  }

  it("finds, selects and copies remote matches while only the live xterm replies", async () => {
    renderer.dispose();
    const input = vi.fn(), copy = vi.fn();
    renderer = new XtermRenderer(owner, input, size, vi.fn(), copy);
    const { id, native, request, install } = await requestSearch();
    await install();
    await matches(3);
    const live = activeTerminal();
    expect(live.buffer.normal.baseY).toBe(256);
    expect(live.getSelection()).toBe("old");
    expect(page()).toBeUndefined();
    expect(renderer.getFindStatus().current).toBe(3);
    expect(renderer.getFindStatus().map?.marks).toHaveLength(3);
    renderer.navigateFind(1);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("OLD"));
    expect(page()?.getSelectionPosition()?.start.x).toBe(5);
    expect(renderer.getFindSelection()).toBe("OLD");
    expect(renderer.copySelection()).toBe(true);
    expect(copy).toHaveBeenCalledWith("OLD");
    expect(live.getSelection()).toBe("");
    expect(renderer.getFindStatus().current).toBe(1);
    expect(renderer.getLatestOutputStatus().above_latest).toBe(true);
    expect(renderer.getReviewDistance()).toBe(total - 19);
    expect(native).toHaveBeenCalledWith(id, { kind: "page", snapshot_id: "deep", first: 15, count: 12 });
    await vi.waitFor(() => expect(page()?.element?.querySelector(".terminal-find-current")).toBeTruthy());
    const data = encoder.encode("\x1b[6n");
    await renderer.write(data, "104", "100", "raw");
    expect(input).toHaveBeenCalledTimes(1);
    expect(input).toHaveBeenCalledWith(encoder.encode("\x1b[4;1R"), true);
    expect(renderer.resumeSequence()).toBe("104");
    expect(page()?.getSelection()).toBe("OLD");
    expect(renderer.getLatestOutputStatus()).toEqual({ above_latest: true, new_output: false });
    renderer.seekFind(180 / (total + size.rows));
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    await vi.waitFor(() => {
      const highlight = page()?.element?.querySelector<HTMLElement>(".terminal-find-current");
      expect(highlight?.style.left).toBe("0%");
      expect(highlight?.style.width).toBe("25%");
    });
    expect(renderer.getFindStatus().current).toBe(2);
    renderer.jumpToFindMatch(3);
    expect(live.getSelection()).toBe("old");
    expect(page()).toBeUndefined();
    renderer.find({ term: "old", case_sensitive: true, whole_word: true });
    await matches(2);
    expect(native).toHaveBeenCalledWith(id, {
      kind: "search", snapshot_id: "deep", term: "old", case_sensitive: true, whole_word: true,
    });
    renderer.clearFind();
    expect(native).toHaveBeenCalledWith(id, { kind: "release" });
    expect(request).toHaveBeenCalledOnce();
  });

  it("keeps a saved result visible while new results arrive and drops expired rows", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(2);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    const data = encoder.encode("\r\nold".repeat(40));
    await renderer.write(data, String(100 + data.length), "100", "raw");
    await matches(42);
    expect(renderer.getFindStatus().current).toBe(1);
    expect(page()?.getSelection()).toBe("old");
    expect(renderer.getLatestOutputStatus()).toEqual({ above_latest: true, new_output: true });
    renderer.jumpToLatestOutput();
    expect(page()).toBeUndefined();
    expect(activeTerminal().buffer.normal.baseY).toBe(296);
    expect(request).toHaveBeenCalledOnce();
  });

  it("checks the join after replay and counts new rows exactly once", async () => {
    const { id, request } = await requestSearch();
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "deep", coverage(total));
    const data = encoder.encode("\r\nold".repeat(40));
    await renderer.write(data, String(100 + data.length), "100", "raw");
    expect(await renderer.syncHistory({
      snapshot_id: "deep", rows: saved.slice(prefix), find_prefix: { id, rows: prefix },
    })).toBe(true);
    await matches(42);
    renderer.jumpToFindMatch(1);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    expect(activeTerminal().buffer.normal.baseY).toBe(296);
    expect(request).toHaveBeenCalledOnce();
  });

  it("renews a pending Find after cursor-only reconnect and keeps older peers on ordinary checkpoints", async () => {
    const { id, native, unbind } = await requestSearch();
    unbind?.();
    expect(native).toHaveBeenCalledWith(id, { kind: "release" });
    expect(renderer.historyDepth()).toBeUndefined();
    const renew = vi.fn().mockResolvedValue(undefined);
    const detach = renderer.bindHistoryRequest(renew, true, native);
    expect(renew).toHaveBeenCalledExactlyOnceWith(total, expect.any(Number));
    expect(renew.mock.calls[0][1]).not.toBe(id);
    detach?.();
    const legacy = vi.fn().mockResolvedValue(undefined);
    renderer.bindHistoryRequest(legacy, false, native);
    expect(legacy).toHaveBeenCalledExactlyOnceWith(total);
  });

  it("honors Select All between the full manifest and a cancelled Find response", async () => {
    const { id, request } = await requestSearch();
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "deep", coverage(total));
    renderer.clearFind();
    renderer.selectAllOutput();
    expect(await renderer.syncHistory({
      snapshot_id: "deep", rows: saved.slice(prefix), find_prefix: { id, rows: prefix },
    })).toBe(true);
    expect(request).toHaveBeenLastCalledWith(total);
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "all", coverage(total));
    await renderer.syncHistory({ snapshot_id: "all", rows: saved });
    expect(activeTerminal().getSelection()).toContain("row 0");
  });

  it("cannot release a reopened search when the cancelled checkpoint arrives", async () => {
    const { id, request, install, native } = await requestSearch();
    renderer.clearFind();
    renderer.find({ term: "old" });
    await install();
    expect(request).toHaveBeenCalledTimes(2);
    const next = request.mock.calls[1][1]!;
    expect(next).not.toBe(id);
    expect(native).toHaveBeenCalledExactlyOnceWith(id, { kind: "release" });
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "next", coverage(total));
    await renderer.syncHistory({
      snapshot_id: "next", rows: saved.slice(prefix), find_prefix: { id: next, rows: prefix },
    });
    await matches(3);
    expect(native).toHaveBeenLastCalledWith(next, expect.objectContaining({ kind: "search", snapshot_id: "next" }));
  });

  it("coalesces short drafts and ignores a late response for a previous query", async () => {
    let finish!: () => void;
    const { install, native, request } = await requestSearch((id, action) =>
      action.kind === "search" && action.term === "previous"
        ? new Promise(resolve => { finish = () => resolve(null); }) : read(id, action));
    await install();
    await matches(3);
    native.mockClear();
    renderer.find({ term: "p" });
    renderer.find({ term: "pr" });
    renderer.find({ term: "previous" });
    await vi.waitFor(() => expect(finish).toBeDefined());
    expect(native).toHaveBeenCalledOnce();
    renderer.find({ term: "old" });
    await matches(3);
    finish();
    await Promise.resolve();
    await matches(3);
    expect(request).toHaveBeenCalledOnce();
  });

  it("drops the page when the live anchor rotates and requests a fresh complete window", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(2);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    const data = encoder.encode("\r\nfresh".repeat(300));
    await renderer.write(data, String(100 + data.length), "100", "raw");
    expect(page()).toBeUndefined();
    expect(request).toHaveBeenLastCalledWith(total);
    await matches(1);
  });

  it("searches only the TUI on an alternate screen and renews history after returning", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(1);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("OLD"));
    const enter = encoder.encode("\x1b[?1049h\x1b[Hnew prompt");
    const exit = encoder.encode("\x1b[?1049l");
    await renderer.write(enter, String(100 + enter.length), "100", "raw");
    await matches(0);
    expect(page()).toBeUndefined();
    expect(request).toHaveBeenCalledOnce();
    await renderer.write(exit, String(100 + enter.length + exit.length), String(100 + enter.length), "raw");
    expect(request).toHaveBeenLastCalledWith(total, expect.any(Number));
  });

  it("uses the saved viewport when refining a search and invalidates a resized page", async () => {
    const { install, request, id, native } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(1);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("OLD"));
    renderer.find({ term: "old", case_sensitive: true });
    await matches(2);
    expect(renderer.getFindStatus().current).toBe(1);
    expect(page()?.getSelection()).toBe("old");
    await renderer.resize({ ...size, columns: 16 });
    expect(page()).toBeUndefined();
    expect(native).toHaveBeenCalledWith(id, { kind: "release" });
    expect(request).toHaveBeenCalledTimes(2);
  });

  it("cannot commit a superseded page or a page from a closed attachment", async () => {
    const pages: (() => void)[] = [];
    const { install, unbind } = await requestSearch((id, action) => action.kind === "page"
      ? new Promise(resolve => pages.push(() => resolve(read(id, action)))) : read(id, action));
    await install();
    await matches(3);
    renderer.jumpToFindMatch(1);
    expect(pages).toHaveLength(1);
    renderer.scrollOutput("End");
    pages.shift()!();
    await matches(3);
    expect(page()).toBeUndefined();
    renderer.jumpToFindMatch(1);
    await vi.waitFor(() => expect(pages).toHaveLength(1));
    renderer.jumpToFindMatch(3);
    pages.shift()!();
    await matches(3);
    expect(page()).toBeUndefined();
    renderer.jumpToFindMatch(2);
    await vi.waitFor(() => expect(pages).toHaveLength(1));
    unbind?.();
    pages.shift()!();
    await matches(1);
    expect(page()).toBeUndefined();
  });

  it.each(["search", "page"])("falls back to a complete window when native %s is unavailable", async kind => {
    const { install, request } = await requestSearch((id, action) =>
      action.kind === kind ? Promise.resolve(null) : read(id, action));
    await install();
    if (kind === "page") {
      await matches(3);
      renderer.jumpToFindMatch(1);
    }
    await vi.waitFor(() => expect(request).toHaveBeenLastCalledWith(total));
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "fallback", coverage(total));
    expect(await renderer.syncHistory({ snapshot_id: "fallback", rows: saved })).toBe(true);
    await matches(3);
    expect(request).toHaveBeenCalledTimes(2);
    expect(activeTerminal().buffer.normal.baseY).toBe(total);
  });

  it("keeps Select All on the full history path", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.selectAllOutput();
    expect(request).toHaveBeenLastCalledWith(total);
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "all", coverage(total));
    await renderer.syncHistory({ snapshot_id: "all", rows: saved });
    await matches(3);
    expect(activeTerminal().getSelection()).toContain("row 0");
    expect(activeTerminal().getSelection()).toContain("old live");
  });

  it("honors Home during an active search when handing the page to ordinary scrollback", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(2);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    renderer.scrollOutput("Home");
    expect(request).toHaveBeenLastCalledWith(total);
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "all", coverage(total));
    await renderer.syncHistory({ snapshot_id: "all", rows: saved });
    await matches(3);
    expect(page()).toBeUndefined();
    expect(activeTerminal().buffer.normal.viewportY).toBe(0);
    renderer.jumpToFindMatch(2);
    expect(activeTerminal().getSelection()).toBe("old");
    expect(activeTerminal().buffer.normal.viewportY).toBe(179);
  });

  it("releases the native window on close and keeps reading until ordinary scrollback takes over", async () => {
    const { install, id, native, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(2);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("old"));
    const distance = renderer.getReviewDistance();
    renderer.clearFind();
    expect(native).toHaveBeenCalledWith(id, { kind: "release" });
    expect(renderer.getReviewDistance()).toBe(distance);
    expect(page()?.getSelection()).toBe("");
    expect(page()?.element?.querySelector(".terminal-find-current")).toBeNull();
    expect(request).toHaveBeenCalledOnce();
    renderer.scrollOutput("PageUp");
    renderer.scrollOutput("PageUp");
    expect(request).toHaveBeenLastCalledWith(total);
    await renderer.restoreCheckpoint(size, [], payload, empty, "100", "scroll", coverage(total));
    expect(await renderer.syncHistory({ snapshot_id: "scroll", rows: saved })).toBe(true);
    expect(page()).toBeUndefined();
    expect(activeTerminal().buffer.normal.viewportY).toBe(175);
    expect(renderer.getReviewDistance()).toBe(total - 175);
  });

  it("keeps input on the live parser and leaves a frozen page when its position expires", async () => {
    const { install, request } = await requestSearch();
    await install();
    await matches(3);
    renderer.jumpToFindMatch(1);
    await vi.waitFor(() => expect(page()?.getSelection()).toBe("OLD"));
    page()?.focus();
    expect(document.activeElement).toBe(activeTerminal().textarea);
    page()?.select(0, 5, 4);
    renderer.clearFind();
    expect(page()?.getSelection()).toBe("界面");
    const data = encoder.encode("\r\nnext".repeat(40));
    await renderer.write(data, String(100 + data.length), "100", "raw");
    expect(page()).toBeUndefined();
    expect(request).toHaveBeenCalledOnce();
  });
});
