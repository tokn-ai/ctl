import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { folderState } from "../../lib/shellState";
import type { ActivityHints, ActivitySource } from "./activityReader";
import { PaneActivity } from "./paneActivity";
import type { PaneUpdate, TabActivity } from "./TabActivityContext";

function pane(name: string | null) {
  const shell = { ...folderState(null), foreground_process_name: name };
  const updates: PaneUpdate[] = [];
  let current: TabActivity | null = null;
  let hints: ActivityHints | undefined;
  let rows: string[] = [];
  const source: ActivitySource = {
    lines: vi.fn(() => rows),
    takeHints() {
      const result = hints;
      hints = undefined;
      return result;
    },
  };
  const tracker = new PaneActivity((update) => {
    if (update.activity !== undefined) current = update.activity;
    updates.push(update);
  });
  return {
    tracker, shell, source, updates,
    current: () => current,
    dots: () => updates.filter((update) => update.unread),
    write(lines: string[], signals?: ActivityHints, live = true) {
      rows = lines;
      hints = signals;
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
    expect(p.current()).toEqual({ kind: "htop", samples: [70] });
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
    expect(p.current()).toEqual({ kind: "htop", samples: Array.from({ length: 16 }, (_, i) => i + 3) });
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
    p.write([], { progress: "indeterminate" });
    expect(p.current()).toEqual({ kind: "cargo", percent: null });
    p.write([], { progress: 75 });
    p.write(["Building [==> ] 1/2"]);
    expect(p.current()).toEqual({ kind: "cargo", percent: 75 });
    expect(p.dots()).toEqual([]);
    p.write([], { progress: "done" });
    p.write(["Building [==> ] 1/2"]);
    p.write([], { progress: "done" });
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
  });

  it("can seed Cargo progress from replay and use the final screen of a burst", () => {
    const p = pane("cargo");
    p.write(["Compiling sample"], undefined, false);
    expect(p.current()).toEqual({ kind: "cargo", percent: null });
    p.write(["Building [=> ] 1/2"]);
    p.write(["Building [==>] 2/3"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toEqual({ kind: "cargo", percent: 66 });
    expect(p.dots()).toEqual([]);
    p.write(["Finished dev profile"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
  });

  it("recognizes explicit Codex status before process metadata and ignores redraws while idle", () => {
    const p = pane(null);
    p.write([], { codex: "done" }, false);
    p.write([], { codex: "done" });
    p.write([], { codex: "working" });
    p.write(["? for shortcuts"]);
    expect(p.current()).toEqual({ kind: "codex" });
    p.write([], { codex: "approval" });
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    expect(p.dots()).toEqual([]);
    p.write([], { codex: "working" });
    p.write([], { codex: "done" });
    p.write([], { codex: "done" });
    p.write([], { codex: "idle" });
    p.write([], { codex: "done" });
    vi.mocked(p.source.lines).mockClear();
    p.write(["• Working (1s • esc to interrupt)"]);
    expect(p.current()).toBeNull();
    expect(p.dots()).toHaveLength(1);
    expect(p.source.lines).not.toHaveBeenCalled();
    p.write([], { codex: "working" });
    expect(p.updates[p.updates.length - 1].unread).toBe(false);
    p.write([], { codex: "idle", completed: true });
    expect(p.dots()).toHaveLength(2);
    p.write([], { codex: "clear" });
    p.write(["plain shell output"]);
    expect(p.dots()).toHaveLength(3);
  });

  it.each(["working", "other"] as const)("lets an unanswered question override %s until a plain redraw removes it", (codex) => {
    const p = pane("codex");
    const running = "• Working (10s • esc to interrupt)";
    const queue = [running, "• Queued follow-up inputs", "? 1 question", "shift+← to answer", "› Ask Codex"];
    p.write([running], { codex });
    p.write(queue);
    vi.advanceTimersByTime(150);
    expect(p.current()).toEqual({ kind: "attention", reason: "question" });
    const count = p.updates.length;
    p.write(queue, { codex });
    p.write(queue, { title: "[ ! ] Action Required" });
    p.write(queue, { title: "⠹ Working" });
    vi.advanceTimersByTime(150);
    expect(p.updates).toHaveLength(count);
    p.write([running, "Enter to submit answer · esc to interrupt"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toEqual({ kind: "attention", reason: "question" });
    p.write([running, "› Ask Codex"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toEqual(codex === "working" ? { kind: "codex" } : { kind: "attention", reason: "other" });
    expect(p.dots()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("leaves ambiguous Codex output alone and waits for a real return to the prompt", () => {
    const p = pane("codex");
    p.write(["› Ask Codex", "? for shortcuts"]);
    p.write(["• Reading (5s • esc to interrupt)", "› Follow up", "? for shortcuts"]);
    vi.advanceTimersByTime(150);
    expect(p.current()).toEqual({ kind: "codex" });
    p.write(["› Follow up"]);
    vi.advanceTimersByTime(60000);
    expect(p.current()).toEqual({ kind: "codex" });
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
    expect(p.current()).toEqual({ kind: "attention", reason: "other" });
    p.write([], { title: "Working" });
    p.write(["› Ask Codex", "? for shortcuts"], undefined, false);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("keeps one marker across replay, idle redraws and repeated requests, then resumes normally", () => {
    const p = pane("codex");
    p.write([], { codex: "question" }, false);
    const before = p.updates.length;
    p.write([], { codex: "question" });
    p.write(["› Ask Codex", "? for shortcuts"], { title: "Ready" });
    expect(p.current()).toEqual({ kind: "attention", reason: "question" });
    expect(p.updates).toHaveLength(before);
    p.write([], { codex: "approval" });
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    p.write([], { codex: "other" });
    expect(p.current()).toEqual({ kind: "attention", reason: "other" });
    p.write([], { codex: "working" });
    expect(p.current()).toEqual({ kind: "codex" });
    expect(p.dots()).toEqual([]);
    p.write([], { codex: "done" });
    expect(p.dots()).toHaveLength(1);
    expect(p.current()).toBeNull();
  });

  it("restores the current turn after a startup dialog without consuming a new dialog", () => {
    const p = pane("codex");
    p.write([], { codex: "working", dialogs: new Map([["startup/trust", "approval"]]) });
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    p.write([], { dialogs: new Map([["startup/trust", "clear"], ["startup/update", "question"]]) });
    p.write([], { dialogs: new Map([["startup/trust", "clear"]]) });
    expect(p.current()).toEqual({ kind: "attention", reason: "question" });
    p.write([], { dialogs: new Map([["startup/update", "clear"]]) });
    expect(p.current()).toEqual({ kind: "codex" });
    p.write([], { dialogs: new Map([["startup/hooks", "approval"]]) });
    p.write([], { codex: "idle" });
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    p.write([], { dialogs: new Map([["startup/hooks", "clear"]]) });
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("clears attention on shell exit or detach and cancels older samples", () => {
    const p = pane("codex");
    p.write(["• Reading (5s • esc to interrupt)"]);
    p.write(["› Ask Codex", "? for shortcuts"]);
    p.write([], { codex: "question" });
    expect(vi.getTimerCount()).toBe(0);
    p.tracker.syncShell(folderState(null), p.source);
    expect(p.current()).toBeNull();
    p.write([], { codex: "approval" });
    p.tracker.reset();
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });

  it("recognizes an approval after attach and does not count prompt dismissal as completion", () => {
    const p = pane("codex");
    p.write(["› 1. Yes, proceed (y)", "  2. Yes, and don’t ask again for commands that start with"], undefined, false);
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    p.write(["A partial redraw"]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toEqual({ kind: "attention", reason: "approval" });
    p.write(["› Ask Codex", "? for shortcuts"]);
    vi.advanceTimersByTime(200);
    expect(p.current()).toBeNull();
    expect(p.dots()).toEqual([]);
  });
});
