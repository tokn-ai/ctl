import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import type { ProgramStatusRecord } from "../../lib/types";
import { folderState } from "../../lib/shellState";
import { ActivityReader, type ActivitySource } from "./activityReader";
import { defineExtension, type ActivityManifest } from "./extensions/api";
import { ActivityWorkerPool } from "./extensions/workerPool";
import { createActivityWorker, testWorker } from "./extensions/testWorker";
import type { WorkerRequest } from "./extensions/messages";
import { PaneActivity } from "./paneActivity";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

interface Signals {
  title?: string;
  osc?: [number, string][];
}

function codex(...messages: string[]): Signals {
  return { osc: messages.map((message) => [7501, "app=codex:state=" + message]) };
}

function pane(name: string | null, registered?: readonly ActivityManifest[], workers = new ActivityWorkerPool(createActivityWorker)) {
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
  }, registered, workers);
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
      tracker.observe(this.shell, source, live);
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

  it("skips unchanged plain screens only for opted-in extensions and resets on a signal or replay boundary", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    const lines = ["› Ask Codex", "? for shortcuts"];
    p.write(lines);
    const worker = workers[0];
    worker.reply();
    p.write([...lines]);
    vi.advanceTimersByTime(150);
    expect(worker.requests).toHaveLength(0);
    p.write(lines, { title: "Working" });
    worker.reply();
    expect(worker.requests[0]).toMatchObject({ kind: "screen", lines });
    worker.reply();
    expect(p.current()).toMatchObject({ kind: "running" });
    // A plain redraw doesn't clear the last title.
    p.write(lines);
    vi.advanceTimersByTime(150);
    expect(worker.requests).toHaveLength(0);
    expect(p.current()).toMatchObject({ kind: "running" });
    expect(p.dots()).toHaveLength(0);
    p.write(lines, { title: "Ready" });
    worker.reply();
    worker.reply();
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    p.write(lines, undefined, false);
    worker.reply();
    p.write(lines);
    vi.advanceTimersByTime(150);
    worker.reply();
    expect(p.dots()).toHaveLength(1);

    const htop = pane("htop");
    htop.write(["Avg[12%]"]);
    htop.write(["Avg[12%]"]);
    vi.advanceTimersByTime(1000);
    expect(htop.current()).toMatchObject({ samples: [12, 12] });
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

  it("keeps a signal-selected worker across a shell metadata refresh until the foreground changes", () => {
    const p = pane(null);
    p.write([], codex("working"));
    p.tracker.syncShell({ ...p.shell, revision: "2", cwd: "/project" }, p.source);
    p.write(["› Ask Codex", "? for shortcuts"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toMatchObject({ kind: "running" });
    expect(p.dots()).toHaveLength(0);
    p.tracker.syncShell({ ...p.shell, foreground_process_name: "vim" }, p.source);
    expect(p.current()).toBeNull();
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
    const manifest = {
      id: "export", name: "Exporter", match: { processes: ["export-tool"] }, osc: [123], title: true,
    };
    const exporter = defineExtension<{ percent: number; finished: boolean }>({
      ...manifest,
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
    const factory = vi.fn(() => testWorker(exporter));
    const pool = new ActivityWorkerPool(factory);
    const a = pane("export-tool", [manifest], pool);
    const b = pane("export-tool", [manifest], pool);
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
    expect(factory).toHaveBeenCalledOnce();
  });

  it("only sends subscribed codes to the matched worker", () => {
    const send = vi.fn();
    const pool = new ActivityWorkerPool((id) => {
      const worker = createActivityWorker(id);
      const post = worker.postMessage.bind(worker);
      worker.postMessage = (request: WorkerRequest) => { send(id, request); post(request); };
      return worker;
    });
    const p = pane("cargo", undefined, pool);
    p.write([], { title: "private", osc: [[7501, "unrelated"], [9, "4;1;70"]] });
    expect(send.mock.calls.filter(([, message]) => message.kind === "signals")
      .map(([id, message]) => [id, message.signals])).toEqual([
      ["codex", { osc: [[7501, "unrelated"]] }],
      ["cargo", { osc: [[9, "4;1;70"]] }],
    ]);
    expect(p.current()).toMatchObject({ kind: "progress", percent: 70 });
    expect(p.source.lines).not.toHaveBeenCalled();
    p.tracker.reset();
  });

  it("filters shared OSC codes before enforcing the per-subscriber limit", () => {
    const { workers, pool } = delayedWorkers();
    const cargo = pane("cargo", undefined, pool);
    const codex = pane("codex", undefined, pool);
    const noise: [number, string][] = Array.from({ length: 40 }, () => [9, "notification"]);
    const progress: [number, string][] = Array.from({ length: 40 }, () => [9, "4;1;85"]);
    cargo.write([], { osc: [...noise, [9, "4;1;27"]] });
    codex.write([], { osc: [...progress, [9, "alert"]] });
    expect(workers[0].requests[0]).toMatchObject({ signals: { osc: [[9, "4;1;27"]] } });
    expect(workers[1].requests[0]).toMatchObject({ signals: { osc: [[9, "alert"]] } });
    workers[0].reply();
    expect(cargo.current()).toMatchObject({ percent: 27 });
    cargo.write([], { osc: noise });
    expect(workers[0].requests).toHaveLength(0);
    expect(cargo.dots()).toHaveLength(0);
  });

  it.each(["unrelated", "state=clear"])("preserves progress beside a stale probe (%s) and unrelated overflow", (probe) => {
    const cargo = pane("cargo");
    cargo.write([], { osc: [[9, "4;1;75"]] });
    const noise: [number, string][] = Array.from({ length: 40 }, () => [9, "notification"]);
    cargo.write([], { osc: [[7501, probe], ...noise, [9, "4;0"]] });
    expect(cargo.current()).toBeNull();
    expect(cargo.dots()).toHaveLength(1);
    expect(cargo.source.lines).not.toHaveBeenCalled();
    expect(cargo.updates[cargo.updates.length - 1]).toMatchObject({ activity: null, unread: true });
  });

  it("lets ordinary output through when a screen hook fails", () => {
    const manifest = {
      id: "example", name: "Example", match: { processes: ["example"] },
      screen: { region: "cursor" as const, interval_ms: 150 },
    };
    const extension = defineExtension({
      ...manifest,
      create() {
        return { onScreenChange() { throw new Error("bad screen"); } };
      },
    });
    const pool = new ActivityWorkerPool(() => testWorker(extension));
    const p = pane("example", [manifest], pool);
    p.write(["output"]);
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
  });
});

/** Run real hooks, but hold each delivery so terminal writes and exits can race it. */
function delayedWorkers() {
  const workers: {
    id: string;
    worker: Worker;
    requests: WorkerRequest[];
    reply(): void;
  }[] = [];
  const pool = new ActivityWorkerPool((id) => {
    const worker = createActivityWorker(id);
    const deliver = worker.postMessage.bind(worker);
    const requests: WorkerRequest[] = [];
    worker.postMessage = (request: WorkerRequest) => { requests.push(request); };
    worker.terminate = vi.fn();
    workers.push({ id, worker, requests, reply: () => deliver(requests.shift()!) });
    return worker;
  });
  return { workers, pool };
}

describe("worker scheduling and recovery", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it("coalesces a busy pane and shares one worker fairly across panes", () => {
    const { workers, pool } = delayedWorkers();
    const a = pane("htop", undefined, pool);
    const b = pane("htop", undefined, pool);
    a.write(["Avg[5%]"]);
    b.write(["Avg[17%]"]);
    const worker = workers[0];
    expect(workers).toHaveLength(1);
    expect(worker.requests).toHaveLength(1);
    const unrelated: [number, string][] = Array.from({ length: 40 }, () => [9, "4;3"]);
    for (let i = 0; i <= 85; i++) a.write(["Avg[" + i + "%]"], { title: "title", osc: unrelated });
    expect(a.source.lines).toHaveBeenCalledOnce();
    worker.reply();
    worker.reply();
    vi.advanceTimersByTime(1000);
    worker.reply();
    expect(a.current()).toMatchObject({ kind: "metric", samples: [5, 85] });
    expect(b.current()).toMatchObject({ kind: "metric", samples: [17] });
    expect(a.dots()).toHaveLength(0);
    a.tracker.reset();
    worker.reply();
    expect(worker.worker.terminate).not.toHaveBeenCalled();
    b.tracker.reset();
    worker.reply();
    expect(worker.worker.terminate).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps lifecycle messages in order and never marks a replay as new", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    p.write([], codex("done"), false);
    p.write([], codex("done"));
    p.write([], codex("working"));
    p.write([], codex("blocked:kind=question"));
    p.write([], codex("done"));
    const worker = workers[0];
    expect(worker.requests).toHaveLength(1);
    worker.reply(); // replay must be separate from live writes
    expect(worker.requests[0]).toMatchObject({
      kind: "batch", writes: [codex("done"), codex("working"), codex("blocked:kind=question"), codex("done")],
    });
    worker.reply(); // stops at working to service the requested screen read
    expect(p.dots()).toHaveLength(0);
    expect(worker.requests[0].kind).toBe("screen");
    worker.reply(); // the immediate screen requested by the working status
    expect(p.current()).toMatchObject({ kind: "running" });
    worker.reply();
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    worker.reply();
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("batches only rapid progress and flushes completion immediately in order", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("cargo", undefined, pool);
    const progress = (n: number): Signals => ({ osc: [[9, "4;1;" + n]] });
    const done: Signals = { osc: [[9, "4;0"]] };
    p.write([], progress(1));
    const worker = workers[0];
    worker.reply();
    expect(p.current()).toMatchObject({ percent: 1 });
    vi.advanceTimersByTime(200);
    p.write([], progress(10));
    worker.reply(); // sparse updates stay immediate
    p.write([], progress(20));
    p.write(["redraw"]);
    vi.advanceTimersByTime(50);
    p.write([], progress(30));
    vi.advanceTimersByTime(49);
    expect(worker.requests).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(worker.requests[0]).toMatchObject({ kind: "batch", writes: [progress(20), progress(30)] });
    // Start another burst before this worker has replied.
    p.write([], progress(40));
    worker.reply();
    expect(worker.requests).toHaveLength(0);
    p.write([], progress(50));
    p.write([], done);
    expect(worker.requests[0]).toMatchObject({ kind: "batch", writes: [progress(40), progress(50), done] });
    worker.reply();
    expect(p.updates.flatMap(({ activity }) => activity?.kind === "progress" ? [activity.percent] : []))
      .toEqual([1, 10, 20, 30, 40, 50]);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("flushes before an activation probe and cancels buffered progress on detach", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("cargo", undefined, pool);
    p.write([], { osc: [[9, "4;1;5"]] });
    const cargo = workers[0];
    cargo.reply();
    p.write([], { osc: [[9, "4;1;15"]] });
    expect(cargo.requests).toHaveLength(0);
    p.write([], codex("blocked:kind=permission"));
    expect(cargo.requests[0]).toMatchObject({ kind: "signals", signals: { osc: [[9, "4;1;15"]] } });
    cargo.reply();
    expect(workers[1].requests[0]).toMatchObject({ kind: "signals", probe: true });
    workers[1].reply();
    cargo.reply(); // close
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });

    const other = pane("cargo", undefined, pool);
    other.write([], { osc: [[9, "4;1;5"]] });
    const next = workers[2];
    next.reply();
    other.write([], { osc: [[9, "4;1;15"]] });
    other.tracker.reset();
    expect(next.requests).toMatchObject([{ kind: "close" }]);
    next.reply();
    vi.advanceTimersByTime(500);
    expect(next.requests).toHaveLength(0);
    expect(other.current()).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("ignores in-flight replies after a pane changes programs or detaches", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    p.write([], codex("blocked:kind=permission"));
    p.tracker.syncShell({ ...p.shell, foreground_process_name: "htop" }, p.source);
    workers[0].reply();
    workers[0].reply();
    expect(p.current()).toBeNull();
    p.tracker.reset();
    const before = p.updates.length;
    workers[1].reply();
    workers[1].reply();
    expect(p.updates).toHaveLength(before);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("allows a positive lifecycle match to override stale foreground metadata", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("cargo", undefined, pool);
    p.write([], { osc: [[9, "4;1;35"]] });
    workers[0].reply();
    p.write([], codex("blocked:kind=permission"));
    expect(p.current()).toMatchObject({ kind: "progress", percent: 35 });
    workers[1].reply();
    expect(p.current()).toMatchObject({ kind: "attention", reason: "approval" });
    workers[0].reply();
    expect(workers[0].worker.terminate).toHaveBeenCalledOnce();
  });

  it("returns queued progress to the foreground program after a batched release", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("cargo", undefined, pool);
    p.write([], codex("blocked:kind=permission"));
    p.write([], codex("blocked:kind=question"));
    p.write([], codex("clear"));
    const worker = workers[0];
    worker.reply();
    expect(worker.requests[0].kind).toBe("batch");
    p.write([], { osc: [[9, "4;1;50"]] });
    worker.reply();
    worker.reply(); // close
    expect(workers[1].id).toBe("cargo");
    workers[1].reply();
    expect(p.current()).toMatchObject({ kind: "progress", percent: 50 });
    expect(p.dots()).toHaveLength(0);
  });

  it("terminates a hung worker, restarts on demand, then pauses just the failing extension", () => {
    const { workers, pool } = delayedWorkers();
    const broken = pane("cargo", undefined, pool);
    const healthy = pane("htop", undefined, pool);
    broken.write(["Compiling demo"]);
    healthy.write(["Avg[33%]"]);
    workers[1].reply();
    vi.advanceTimersByTime(2000);
    expect(workers[0].worker.terminate).toHaveBeenCalledOnce();
    expect(broken.dots()).toHaveLength(1);
    broken.write(["Compiling demo"]);
    workers[2].reply();
    expect(broken.current()).toMatchObject({ kind: "progress" });
    workers[0].reply();
    broken.write(["Finished dev profile"]);
    vi.advanceTimersByTime(650);
    expect(workers[2].worker.terminate).toHaveBeenCalledOnce();
    expect(broken.current()).toBeNull();
    broken.write(["Compiling another"]);
    expect(workers).toHaveLength(3);
    expect(broken.dots()).toHaveLength(3);
    healthy.write(["Avg[10%]"]);
    workers[1].reply();
    expect(healthy.current()).toMatchObject({ samples: [33, 10] });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("recovers the ring on the next active screen after repeated worker timeouts without a false dot", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    const lines = [
      "• Checking tests (3h 09m 26s • esc to interrupt) · 1 background terminal running · /ps to view · /stop to close",
      "", "", "› Ask Codex to do anything", "", "GPT-6.3-Astra persistent · project", "← for agents · ? for shortcuts",
    ];
    for (let i = 0; i < 2; ++i) {
      p.write(lines);
      vi.advanceTimersByTime(2000);
    }
    p.write(lines);
    expect(workers).toHaveLength(2);
    expect(p.dots()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(5000);
    expect(workers).toHaveLength(2);
    p.write(lines);
    workers[2].reply();
    expect(p.current()).toMatchObject({ kind: "running" });
    expect(p.dots()).toHaveLength(0);
    p.write(["› Ask Codex to do anything", "GPT-6.3-Astra persistent · project"]);
    vi.advanceTimersByTime(150);
    workers[2].reply();
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
  });

  it("does not run hooks on the main thread if workers are unavailable", () => {
    const factory = vi.fn(() => { throw new Error("worker unavailable"); });
    const pool = new ActivityWorkerPool(factory);
    const p = pane("htop", undefined, pool);
    p.write(["Avg[56%]"], undefined, false);
    p.write(["Avg[67%]"]);
    p.write(["Avg[78%]"]);
    expect(factory).toHaveBeenCalledTimes(2);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps a confirmed signal match through a worker crash until release", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane(null, undefined, pool);
    p.write([], codex("working"));
    workers[0].reply();
    workers[0].reply();
    expect(p.current()).toMatchObject({ kind: "running" });
    workers[0].worker.onerror?.(new Event("error") as ErrorEvent);
    p.write(["• Reading (5s • esc to interrupt)"]);
    expect(p.dots()).toHaveLength(0);
    workers[1].reply();
    expect(p.current()).toMatchObject({ kind: "running" });
    p.write([], codex("clear"));
    workers[1].reply();
    workers[1].reply(); // close
    expect(p.current()).toBeNull();
    p.write(["ordinary shell output"]);
    expect(p.dots()).toHaveLength(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("clears stale state after a worker crash and ignores its late answer", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    p.write([], codex("blocked:kind=permission"));
    workers[0].reply();
    p.write([], codex("done"));
    workers[0].worker.onerror?.(new Event("error") as ErrorEvent);
    expect(p.current()).toBeNull();
    expect(workers[0].worker.terminate).toHaveBeenCalledOnce();
    p.write([], codex("blocked:kind=question"));
    workers[1].reply();
    const count = p.updates.length;
    workers[0].reply();
    expect(p.current()).toMatchObject({ kind: "attention", reason: "question" });
    expect(p.updates).toHaveLength(count);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("bounds each signal without treating a Codex overflow as a completed turn", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane("codex", undefined, pool);
    p.write([], { title: "x".repeat(300), osc: [[9, "a".repeat(513)]] });
    expect(workers[0].requests[0]).toMatchObject({ signals: { title: "x".repeat(256) } });
    expect(workers[0].requests[0]).not.toHaveProperty("signals.osc.0");
    p.write([], { osc: Array.from({ length: 33 }, () => [7501, "app=codex:state=working"]) });
    expect(p.dots()).toHaveLength(0);
    workers[0].reply();
    workers[0].reply();
    expect(workers[0].worker.terminate).toHaveBeenCalledOnce();
    expect(p.current()).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("falls back for the overloaded pane instead of growing the queue or blocking siblings", () => {
    const { workers, pool } = delayedWorkers();
    const a = pane("cargo", undefined, pool);
    const b = pane("cargo", undefined, pool);
    a.write([], { osc: [[9, "4;3"]] });
    b.write([], { osc: [[9, "4;1;50"]] });
    for (let i = 0; i < 50; i++) a.write([], { osc: [[9, "4;1;25"]] });
    const shared = workers[0];
    expect(shared.requests).toHaveLength(1);
    expect(a.dots().length).toBeGreaterThan(0);
    shared.reply();
    shared.reply();
    shared.reply();
    expect(a.current()).toBeNull();
    expect(b.current()).toMatchObject({ percent: 50 });
    expect(shared.requests).toHaveLength(0);
    vi.advanceTimersByTime(5000);
    a.write([], { osc: [[9, "4;1;75"]] });
    shared.reply();
    expect(a.current()).toMatchObject({ percent: 75 });
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("daemon and extension program status", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  function native(p: ReturnType<typeof pane>, records: ProgramStatusRecord[], completion_count = 0) {
    p.shell = { ...p.shell, program_status: { records, completion_count } };
    p.tracker.syncShell(p.shell, p.source);
  }

  it("uses generic reports, inherits app names and restores the most recent remaining record", () => {
    const p = pane(null, []);
    const root = { state: "working", progress: 0, app: "exporter" } as const;
    const task = { id: "upload", state: "working", progress: 90 } as const;
    native(p, [root, task]);
    expect(p.current()).toEqual({ source: "osc7501", name: "exporter", kind: "progress", percent: 90 });
    native(p, [root, { state: "blocked", kind: "auth", title: "Login", id: "a/b", message: "\u202eSign in\u200b" }, task]);
    expect(p.current()).toEqual({ source: "osc7501", name: "exporter", kind: "attention", reason: "auth", detail: "Login · Sign in" });
    native(p, [root]);
    expect(p.current()).toMatchObject({ kind: "progress", percent: 0 });
    const before = p.updates.length;
    native(p, [{ ...root }]);
    expect(p.updates).toHaveLength(before);
    native(p, []);
    expect(p.current()).toBeNull();
    expect(p.source.lines).not.toHaveBeenCalled();
    expect(p.dots()).toHaveLength(0);
  });

  it("supplements daemon work with a local queued question, then falls back to the native percentage", () => {
    const p = pane(null);
    const working = { app: "codex", state: "working", progress: 15 } as const;
    native(p, [working]);
    expect(p.current()).toEqual({ name: "Codex", kind: "progress", percent: 15, source: "osc7501" });
    p.write(["? 2 questions · 15s", "⇧← to answer", "› Ask"]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toMatchObject({ extension_id: "codex", kind: "attention", reason: "question" });
    native(p, [{ ...working, progress: 42 }]);
    expect(p.current()?.kind).toBe("attention");
    p.write([]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toMatchObject({ kind: "progress", percent: 42, source: "osc7501" });
    native(p, [working, { id: "startup/trust", kind: "permission", state: "blocked" }]);
    expect(p.current()).toMatchObject({ name: "Codex", kind: "attention", reason: "approval", source: "osc7501" });
    native(p, [{ app: "codex", state: "idle" }]);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("never reinterprets raw reports on a supporting daemon and uses the attachment completion baseline", () => {
    const p = pane(null);
    p.tracker.beginAttachment({ records: [], completion_count: 15 });
    p.write([], codex("working", "done"), false);
    native(p, [{ state: "done", app: "codex" }], 15);
    expect(p.dots()).toEqual([]);
    p.write([], codex("working"));
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
    native(p, [{ state: "idle", app: "codex" }], 16);
    native(p, [{ state: "idle", app: "codex" }], 16);
    expect(p.dots()).toHaveLength(1);
    p.tracker.reset();
    native(p, [{ state: "done", app: "codex" }], 27);
    expect(p.dots()).toHaveLength(1);
  });

  it.each([true, false])("keeps the completion dot through a clear (coalesced = %s)", (coalesced) => {
    const p = pane("codex");
    native(p, [{ app: "codex", state: "working" }]);
    if (!coalesced) native(p, [{ app: "codex", state: "done" }], 1);
    native(p, [], 1);
    p.write(["• Working (1s • esc to interrupt)"], codex("done", "clear"));
    vi.advanceTimersByTime(200);
    const unread = p.updates.filter((update) => update.unread !== undefined);
    expect(unread[unread.length - 1]?.unread).toBe(true);
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
  });

  it("uses local progress only when a native percentage is missing", () => {
    const p = pane("cargo");
    native(p, [{ state: "working", app: "cargo" }]);
    p.reader.recording = true;
    p.handlers.get(9)?.("4;1;54");
    p.tracker.observe(p.shell, p.source, true);
    expect(p.current()).toMatchObject({ extension_id: "cargo", kind: "progress", percent: 54 });
    native(p, [{ state: "working", app: "cargo", progress: 27 }]);
    expect(p.current()).toMatchObject({ source: "osc7501", kind: "progress", percent: 27 });
    p.handlers.get(9)?.("4;0");
    p.tracker.observe(p.shell, p.source, true);
    expect(p.current()).toMatchObject({ source: "osc7501", percent: 27 });
    expect(p.dots()).toHaveLength(0);
    native(p, [{ state: "done", app: "cargo" }], 1);
    expect(p.dots()).toHaveLength(1);
  });

  it("does not let a retained result silence later shell output", () => {
    const p = pane(null);
    native(p, [{ state: "working", app: "build" }]);
    native(p, [{ state: "error", app: "build" }], 1);
    expect(p.dots()).toHaveLength(1);
    p.tracker.observe(p.shell, p.source, true);
    expect(p.dots()).toHaveLength(2);
  });

  it("keeps native status through a failed worker, then clears both on detach", () => {
    const { workers, pool } = delayedWorkers();
    const p = pane(null, undefined, pool);
    native(p, [{ app: "codex", state: "working" }]);
    expect(workers).toHaveLength(1);
    workers[0].worker.onerror?.(new Event("error") as ErrorEvent);
    expect(p.current()).toMatchObject({ source: "osc7501", kind: "running" });
    p.tracker.reset();
    workers[0].reply();
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(0);
  });

  it("accepts structured extension reports without native support and validates them before publication", () => {
    const manifest = { id: "custom", name: "Custom", match: { processes: ["custom"] }, title: true };
    const worker = defineExtension<{ value: string }>({
      ...manifest,
      onTitleChange(hints, title) { hints.value = title; },
      create(ctx) {
        ctx.setUnreadPolicy("completion");
        return {
          onOutput(hints) {
            const value = hints?.value;
            if (value === "auth") ctx.reportStatus({ state: "blocked", kind: "auth", message: "Renew token" });
            else if (value === "done") ctx.reportStatus({ state: "done" });
            else if (value === "invalid") ctx.reportStatus({ state: "working", title: "line\nbreak" });
            else ctx.reportStatus({ state: "working", progress: Number(value) });
          },
        };
      },
    });
    const p = pane("custom", [manifest], new ActivityWorkerPool(() => testWorker(worker)));
    p.write([], { title: "29" });
    expect(p.current()).toEqual({ extension_id: "custom", name: "Custom", kind: "progress", percent: 29 });
    p.write([], { title: "101" });
    p.write([], { title: "invalid" });
    expect(p.current()).toMatchObject({ percent: 29 });
    p.write([], { title: "auth" });
    expect(p.current()).toMatchObject({ reason: "auth", detail: "Renew token" });
    p.write([], { title: "done" });
    p.write([], { title: "done" });
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.shell.program_status).toBeUndefined();
  });
});
