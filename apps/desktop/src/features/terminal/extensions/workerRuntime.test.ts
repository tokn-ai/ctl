import { describe, expect, it, vi } from "vitest";
import { defineExtension } from "./api";
import codex from "./codex";
import type { Signals, WorkerRequest } from "./messages";
import { createWorkerRuntime, installWorker } from "./workerRuntime";

function write(pane_id: number, signals: Signals, probe = false): WorkerRequest {
  return { kind: "signals", pane_id, signals, probe };
}

function screen(pane_id: number, ...lines: string[]): WorkerRequest {
  return { kind: "screen", pane_id, lines };
}

const fixture = { id: "test", name: "Test" };

describe("activity extension worker", () => {
  it("creates a pane only after a positive probe and delivers later clears directly", () => {
    const create = vi.fn(codex.create);
    const handle = createWorkerRuntime({ ...codex, create });
    const clear: Signals = { osc: [[7501, "state=clear"]] };
    expect(handle(write(1, { title: "Working" }, true))).toEqual({ kind: "unmatched" });
    expect(handle(write(1, clear, true))).toEqual({ kind: "clear" });
    expect(create).not.toHaveBeenCalled();
    expect(handle(write(1, { osc: [[7501, "state=blocked:app=codex:kind=permission"]] }, true)))
      .toMatchObject({ activity: { kind: "attention", reason: "approval" }, screen: "skip" });
    expect(handle(write(1, clear))).toMatchObject({ activity: null, released: true });
    expect(handle(write(1, {}))).toStrictEqual({
      kind: "update", policy: "completion", screen: "skip", completed: false, released: false,
    });
    expect(create).toHaveBeenCalledTimes(1);
  });

  it("keeps the result latch private to each pane and resets it on close", () => {
    const handle = createWorkerRuntime(codex);
    const done: Signals = { osc: [[7501, "state=done:app=codex"], [7501, "state=idle:app=codex"]] };
    expect(handle(write(1, done))).toMatchObject({ completed: true });
    expect(handle(write(1, done))).toMatchObject({ completed: false });
    expect(handle(write(2, done))).toMatchObject({ completed: true });
    expect(handle({ kind: "close", pane_id: 1 })).toEqual({ kind: "closed" });
    expect(handle(write(1, done))).toMatchObject({ completed: true });
    expect(handle(write(2, done))).toMatchObject({ completed: false });
  });

  it("folds one write into private hints and consumes them only on the next immediate read", () => {
    const read = vi.fn();
    const output = vi.fn();
    const handle = createWorkerRuntime(defineExtension<{ title: string; text: string }>({
      ...fixture,
      onTitleChange(hints, title) { hints.title = title; },
      onOsc(hints, code, value) { hints.text = (hints.text ?? "") + code + value; },
      create: () => ({
        onOutput(hints) {
          output(hints);
          if (hints?.title === "now" || hints?.title === "skip") return hints.title;
        },
        onScreenChange: read,
      }),
    }));
    expect(handle(write(1, { title: "now", osc: [[9, "a"], [9, "b"]] }))).toMatchObject({ screen: "now" });
    expect(handle(write(2, { title: "later" }))).toMatchObject({ screen: "sample" });
    handle(screen(2, "other pane"));
    expect(handle(screen(1, "first"))).toMatchObject({ screen: "sample" });
    handle(screen(1, "later"));
    expect(output).toHaveBeenCalledTimes(2);
    expect(read.mock.calls).toEqual([
      [["other pane"], undefined], [["first"], { title: "now", text: "9a9b" }], [["later"], undefined],
    ]);
    handle(write(1, { title: "now" }));
    expect(handle(write(1, { title: "skip" }))).toMatchObject({ screen: "skip" });
    handle(write(1, {}));
    handle(screen(1, "resumed"));
    expect(read).toHaveBeenLastCalledWith(["resumed"], undefined);
  });

  it("allows initial screen replay, omits unchanged activity and exits exactly once", () => {
    const onExit = vi.fn();
    const handle = createWorkerRuntime(defineExtension({
      ...fixture,
      create: (ctx) => ({ onExit, onScreenChange() { ctx.setRunning(true); } }),
    }));
    expect(handle(screen(1))).toMatchObject({ activity: { kind: "running" }, policy: "output" });
    expect(handle(screen(1))).not.toHaveProperty("activity");
    handle({ kind: "close", pane_id: 1 });
    handle({ kind: "close", pane_id: 1 });
    expect(onExit).toHaveBeenCalledTimes(1);
    expect(handle(screen(1))).toMatchObject({ activity: { kind: "running" } });
  });

  it("contains a cleanup exception without resetting a sibling", () => {
    const handle = createWorkerRuntime({
      ...fixture,
      create(ctx) {
        return {
          onScreenChange() { ctx.setMetric("CPU", 25); },
          onExit() { throw new Error("cleanup failed"); },
        };
      },
    });
    handle(screen(1));
    handle(screen(2));
    expect(handle({ kind: "close", pane_id: 1 })).toEqual({ kind: "closed" });
    expect(handle(screen(2))).toMatchObject({ activity: { samples: [25, 25] } });
  });

  it("posts one reply per request and leaves hook failures to the worker error handler", () => {
    const postMessage = vi.fn();
    vi.stubGlobal("self", { postMessage });
    try {
      installWorker({ ...fixture, create() { throw new Error("failed hook"); } });
      self.onmessage!(new MessageEvent("message", { data: { kind: "close", pane_id: 1 } }));
      expect(() => self.onmessage!(new MessageEvent("message", { data: screen(1) }))).toThrow("failed hook");
      expect(postMessage.mock.calls).toEqual([[{ kind: "closed" }]]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
