import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { folderState } from "../../lib/shellState";
import { ActivityReader, type ActivitySource } from "./activityReader";
import { defineExtension, type ActivityExtension } from "./extensions/api";
import { PaneActivity } from "./paneActivity";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

interface Signals {
  title?: string;
  osc?: [number, string][];
}

function codex(...messages: string[]): Signals {
  return { osc: messages.map((message) => [7501, "app=codex:state=" + message]) };
}

function pane(name: string | null, registered?: readonly ActivityExtension[]) {
  const shell = { ...folderState(null), foreground_process_name: name };
  const updates: PaneUpdate[] = [];
  let current: TabActivity | null = null;
  const handlers = new Map<number, (payload: string) => boolean>();
  let title: ((value: string) => void) | undefined;
  const reader = new ActivityReader({
    parser: { registerOscHandler: (code: number, handler: (payload: string) => boolean) => handlers.set(code, handler) },
    onTitleChange: (handler: (value: string) => void) => { title = handler; },
  } as unknown as Terminal, registered);
  let rows: string[] = [];
  const source: ActivitySource = {
    lines: vi.fn(() => rows),
    takeHints: () => reader.takeHints(),
  };
  const tracker = new PaneActivity((update) => {
    if (update.activity !== undefined) current = update.activity;
    updates.push(update);
  }, registered);
  return {
    tracker, shell, source, updates, handlers, reader,
    current: () => current,
    dots: () => updates.filter((update) => update.unread),
    write(lines: string[], signals?: Signals, live = true) {
      rows = lines;
      reader.recording = true;
      if (signals?.title) title?.(signals.title);
      for (const [code, payload] of signals?.osc ?? []) handlers.get(code)?.(payload);
      reader.recording = false;
      tracker.observe(shell, source, live);
    },
  };
}

describe("per-pane application activity", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it("keeps normal output alerts and retracts only the same pane's alert on a late htop observation", () => {
    const p = pane(null);
    p.write(["initial"], undefined, false);
    expect(p.updates).toEqual([]);
    p.write(["CPU[ 70%]"]);
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
    p.tracker.syncShell({ ...p.shell, foreground_process_name: "htop" }, p.source);
    expect(p.updates[1]).toMatchObject({ pane: p.updates[0].pane, unread: false });
    expect(p.current()).toEqual({ kind: "metric", metric: "CPU", extension_id: "htop", name: "htop", samples: [70] });
    p.tracker.syncShell(p.shell, p.source);
    expect(p.current()).toBeNull();
    p.write(["shell"]);
    expect(p.dots()).toHaveLength(2);
  });

  it("coalesces htop redraws into a bounded trail, without polling or marking unread", () => {
    const p = pane("htop");
    p.write(["Avg[0%]"]);
    for (let i = 1; i <= 18; i++) {
      p.write(["Avg[99%]"]);
      p.write(["Avg[" + i + "%]"]);
      vi.advanceTimersByTime(1000);
    }
    expect(p.current()).toEqual({ kind: "metric", metric: "CPU", extension_id: "htop", name: "htop", samples: Array.from({ length: 16 }, (_, i) => i + 3) });
    expect(p.dots()).toEqual([]);
    expect(p.source.lines).toHaveBeenCalledTimes(19);
    expect(p.source.lines).toHaveBeenLastCalledWith("header");
    expect(vi.getTimerCount()).toBe(0);
    p.write(["Avg[28%]"]);
    p.tracker.reset();
    vi.advanceTimersByTime(1000);
    expect(p.current()).toBeNull();
    expect(p.source.lines).toHaveBeenCalledTimes(19);
  });

  it("keeps a monitor quiet even without a readable CPU meter", () => {
    const p = pane("htop");
    p.write(["Mem[43%]"]);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("uses Cargo's native progress until the build finishes, ignoring stale screen content", () => {
    const p = pane("cargo");
    p.write([], { osc: [[9, "4;3"]] });
    expect(p.current()).toMatchObject({ kind: "progress", percent: null });
    p.write([], { osc: [[9, "4;1;75"]] });
    p.write(["Building [==> ] 1/2"]);
    expect(p.current()).toMatchObject({ kind: "progress", percent: 75 });
    expect(p.dots()).toEqual([]);
    p.write([], { osc: [[9, "4;0"]] });
    p.write(["Building [==> ] 1/2"]);
    p.write([], { osc: [[9, "4;0"]] });
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
  });

  it("can seed Cargo progress from replay and use the final screen of a burst", () => {
    const p = pane("cargo");
    p.write(["Compiling sample"], undefined, false);
    expect(p.current()).toMatchObject({ kind: "progress", percent: null });
    p.write(["Building [=> ] 1/2"]);
    p.write(["Building [==>] 2/3"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject({ kind: "progress", percent: 66 });
    expect(p.dots()).toEqual([]);
    p.write(["Finished dev profile"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
  });

  it("recognizes explicit Codex status before process metadata and ignores redraws while idle", () => {
    const p = pane(null);
    p.write([], codex("done"), false);
    p.write([], codex("done"));
    p.write([], codex("working"));
    p.write(["? for shortcuts"]);
    expect(p.current()).toMatchObject({ kind: "running" });
    p.write([], codex("blocked:kind=permission"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    expect(p.dots()).toEqual([]);
    p.write([], codex("working"));
    p.write([], codex("done"));
    p.write([], codex("done"));
    p.write([], codex("idle"));
    p.write([], codex("done"));
    vi.mocked(p.source.lines).mockClear();
    p.write(["• Working (1s • esc to interrupt)"]);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
    p.write([], codex("working"));
    expect(p.updates[p.updates.length - 1].unread).toBe(false);
    p.write([], codex("done", "idle"));
    expect(p.dots()).toHaveLength(2);
    p.write([], codex("clear"));
    p.write(["plain shell output"]);
    expect(p.dots()).toHaveLength(3);
  });

  it("ignores late cleanup messages without claiming the next foreground app", () => {
    const p = pane(null);
    p.write([], codex("clear"));
    p.write([], codex("working"));
    p.write([], codex("clear"));
    p.write([], codex("clear", "clear:id=startup/trust"));
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(0);
    p.write(["normal output"]);
    expect(p.dots()).toHaveLength(1);

    const build = pane("cargo");
    build.write([], { osc: [[9, "4;1;55"]] });
    build.write([], codex("clear:id=startup/trust"));
    expect(build.current()).toMatchObject({ kind: "progress", percent: 55 });
  });

  it.each(["working", "other"] as const)("lets an unanswered question override %s until a plain redraw removes it", (state) => {
    const status = codex(state === "working" ? state : "blocked:kind=auth");
    const p = pane("codex");
    const running = "• Working (10s • esc to interrupt)";
    const queue = [running, "• Queued follow-up inputs", "? 1 question", "shift+← to answer", "› Ask Codex"];
    p.write([running], status);
    p.write(queue);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    const count = p.updates.length;
    p.write(queue, status);
    p.write(queue, { title: "[ ! ] Action Required" });
    p.write(queue, { title: "⠹ Working" });
    vi.advanceTimersByTime(150);
    expect(p.updates).toHaveLength(count);
    p.write([running, "Enter to submit answer · esc to interrupt"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    p.write([running, "› Ask Codex"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject(state === "working" ? { kind: "running" } : { kind: "attention", reason: "other" });
    expect(p.dots()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("leaves ambiguous Codex output alone and waits for a real return to the prompt", () => {
    const p = pane("codex");
    p.write(["› Ask Codex", "? for shortcuts"]);
    p.write(["• Reading (5s • esc to interrupt)", "› Follow up", "? for shortcuts"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject({ kind: "running" });
    p.write(["› Follow up"]);
    vi.advanceTimersByTime(60000);
    expect(p.current()).toMatchObject({ kind: "running" });
    expect(p.dots()).toEqual([]);
    p.write(["› Follow up", "? for shortcuts"]);
    p.write(["› Follow up", "? for shortcuts"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
  });

  it("does not equate waiting for a decision or replaying a final frame with finishing work", () => {
    const p = pane("codex");
    p.write([], { title: "⠋ Working" });
    p.write([], { title: "[ ! ] Action Required" });
    expect(p.current()).toMatchObject({ kind: "attention", reason: "other" });
    p.write([], { title: "Working" });
    p.write(["› Ask Codex", "? for shortcuts"], undefined, false);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("keeps one marker across replay, idle redraws and repeated requests, then resumes normally", () => {
    const p = pane("codex");
    p.write([], codex("blocked:kind=question"), false);
    const before = p.updates.length;
    p.write([], codex("blocked:kind=question"));
    p.write(["› Ask Codex", "? for shortcuts"], { title: "Ready" });
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    expect(p.updates).toHaveLength(before);
    p.write([], codex("blocked:kind=permission"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    p.write([], codex("blocked:kind=auth"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "other" });
    p.write([], codex("working"));
    expect(p.current()).toMatchObject({ kind: "running" });
    expect(p.dots()).toEqual([]);
    p.write([], codex("done"));
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
  });

  it("restores the current turn after a startup dialog without consuming a new dialog", () => {
    const p = pane("codex");
    p.write([], codex("working", "blocked:id=startup/trust"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    p.write([], codex("clear:id=startup/trust", "blocked:id=startup/update"));
    p.write([], codex("clear:id=startup/trust"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    p.write([], codex("clear:id=startup/update"));
    expect(p.current()).toMatchObject({ kind: "running" });
    p.write([], codex("blocked:id=startup/hooks"));
    p.write([], codex("idle"));
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    p.write([], codex("clear:id=startup/hooks"));
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("clears attention on shell exit or detach and cancels older samples", () => {
    const p = pane("codex");
    p.write(["• Reading (5s • esc to interrupt)"]);
    p.write(["› Ask Codex", "? for shortcuts"]);
    p.write([], codex("blocked:kind=question"));
    expect(vi.getTimerCount()).toBe(0);
    p.tracker.syncShell(folderState(null), p.source);
    expect(p.current()).toBeNull();
    p.write([], codex("blocked:kind=permission"));
    p.tracker.reset();
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("recognizes an approval after attach and does not count prompt dismissal as completion", () => {
    const p = pane("codex");
    p.write(["› 1. Yes, proceed (y)", "  2. Yes, and don’t ask again for commands that start with"], undefined, false);
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    p.write(["A partial redraw"]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    p.write(["› Ask Codex", "? for shortcuts"]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });
});

describe("desktop activity extensions", () => {
  it("can add a fourth application with private state, opt-in signals and no screen reads", () => {
    const exit = vi.fn();
    const parse = vi.fn();
    const exporter = defineExtension<{ percent: number; finished: boolean }>({
      id: "export",
      name: "Exporter",
      match: { processes: ["export-tool"] },
      osc: [123],
      onOsc(hints, code, payload) {
        parse(code, payload);
        hints.percent = Number(payload);
      },
      onTitleChange(hints, title) {
        hints.finished = title === "Export complete";
      },
      create(ctx) {
        ctx.setUnreadPolicy("completion");
        let running = false;
        return {
          onOutput(hints) {
            if (running && hints?.finished) {
              ctx.complete();
              running = false;
            } else if (hints?.percent !== undefined) {
              ctx.setProgress(hints.percent / 100);
              running = true;
            }
          },
          onExit: exit,
        };
      },
    });
    const a = pane("export-tool", [exporter]);
    const b = pane("export-tool", [exporter]);
    expect([...a.handlers.keys()]).toEqual([123]);
    // Offscreen reconstruction is never recorded.
    expect(a.handlers.get(123)?.("85")).toBe(false);
    expect(parse).not.toHaveBeenCalled();
    expect(a.reader.takeHints()).toBeUndefined();
    a.write([], { osc: [[123, "5"], [123, "65"]] });
    expect(a.current()).toEqual({ extension_id: "export", name: "Exporter", kind: "progress", percent: 65 });
    expect(a.updates.filter(({ activity }) => activity)).toHaveLength(1);
    b.write([], { title: "Export complete" });
    expect(b.dots()).toHaveLength(0);
    expect(a.source.lines).not.toHaveBeenCalled();
    a.write([], { title: "Export complete" });
    expect(a.dots()).toHaveLength(1);
    expect(a.current()).toBeNull();
    a.tracker.syncShell(folderState(null), a.source);
    a.tracker.reset();
    expect(exit).toHaveBeenCalledOnce();
    b.tracker.reset();
    expect(exit).toHaveBeenCalledTimes(2);
  });

  it("shares an OSC handler without mixing hints and contains a failing subscriber", () => {
    const broken = defineExtension({
      id: "broken", name: "Broken", match: { processes: ["broken"] }, osc: [91],
      onOsc() { throw new Error("invalid message"); },
      create: () => ({}),
    });
    const bad_match = defineExtension({
      id: "bad-match", name: "Bad match", match: { processes: [] }, osc: [91],
      matchesProcess() { throw new Error("bad name"); },
      onOsc() {},
      matchSignal() { throw new Error("bad signal"); },
      create: () => ({}),
    });
    const healthy = defineExtension<{ ready: boolean }>({
      id: "healthy", name: "Healthy", match: { processes: ["healthy"] }, osc: [91],
      onOsc(hints, _code, payload) { hints.ready = payload === "go"; },
      create(ctx) {
        return { onOutput(hints) { ctx.setRunning(!!hints?.ready); } };
      },
    });
    const p = pane("healthy", [broken, bad_match, healthy]);
    p.write([], { osc: [[91, "go"]] });
    expect(p.current()).toEqual({ extension_id: "healthy", name: "Healthy", kind: "running" });
    p.write([]);
    expect(p.current()).toBeNull();
    expect(p.source.lines).not.toHaveBeenCalled();
  });

  it("lets ordinary output through when a screen hook fails", () => {
    const exit = vi.fn();
    const extension = defineExtension({
      id: "example", name: "Example", match: { processes: ["example"] },
      screen: { region: "cursor", interval_ms: 50 },
      create() {
        return { onScreenChange() { throw new Error("bad screen"); }, onExit: exit };
      },
    });
    const p = pane("example", [extension]);
    p.write(["output"]);
    expect(exit).toHaveBeenCalledOnce();
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
  });
});
