// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TabActivityContext, TabActivityStore, useTabActivity } from "./TabActivityContext";

afterEach(cleanup);

describe("TabActivityStore", () => {
  it("keeps requests for input ahead of progress and reveals other pending panes in turn", () => {
    const store = new TabActivityStore();
    const build = Symbol(), first = Symbol(), second = Symbol();
    store.update("split", build, { kind: "cargo", percent: 22 });
    store.update("split", first, { kind: "attention", reason: "approval" });
    store.update("split", second, { kind: "attention", reason: "question" });
    store.update("split", build, { kind: "cargo", percent: 44 });
    expect(store.current("split")).toEqual({ kind: "attention", reason: "approval" });
    store.update("split", first, { kind: "codex" });
    expect(store.current("split")).toEqual({ kind: "attention", reason: "question" });
    store.update("split", second, null);
    expect(store.current("split")).toEqual({ kind: "cargo", percent: 44 });
  });

  it("prefers Cargo progress to Codex and shows the latest CPU sample after both stop", () => {
    const store = new TabActivityStore();
    const cpu = Symbol();
    const codex = Symbol();
    const build = Symbol();
    store.update("split", cpu, { kind: "htop", samples: [5] });
    store.update("split", build, { kind: "cargo", percent: 0 });
    store.update("split", codex, { kind: "codex" });
    const changed = vi.fn();
    const unsubscribe = store.subscribe("split", changed);
    store.update("split", cpu, { kind: "htop", samples: [5, 16] });
    expect(changed).not.toHaveBeenCalled();
    expect(store.current("split")).toEqual({ kind: "cargo", percent: 0 });
    store.update("split", build, null);
    expect(store.current("split")).toEqual({ kind: "codex" });
    store.update("split", codex, null);
    expect(store.current("split")).toEqual({ kind: "htop", samples: [5, 16] });
    expect(changed).toHaveBeenCalledTimes(2);
    unsubscribe();
  });

  it("notifies only the affected tab and discards all activity on close", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const changed = vi.fn();
    const unsubscribe = store.subscribe("one", changed);
    store.update("other", pane, { kind: "codex" });
    expect(changed).not.toHaveBeenCalled();
    store.update("one", pane, { kind: "codex" });
    store.update("one", Symbol(), { kind: "cargo", percent: 60 });
    changed.mockClear();
    store.retain(new Set(["other"]));
    expect(store.current("other")).toEqual({ kind: "codex" });
    expect(store.current("one")).toBeUndefined();
    expect(changed).toHaveBeenCalledOnce();
    unsubscribe();
    store.update("one", pane, { kind: "htop", samples: [2] });
    expect(changed).toHaveBeenCalledOnce();
  });
});

describe("useTabActivity", () => {
  it("reads and observes the new key when a row is reused, including a closed tab", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    store.update("one", pane, { kind: "codex" });
    store.update("two", pane, { kind: "cargo", percent: null });
    const { result, rerender } = renderHook((key: string | undefined) => useTabActivity(key), {
      initialProps: "one",
      wrapper: ({ children }) => <TabActivityContext value={store}>{children}</TabActivityContext>,
    });
    expect(result.current).toEqual({ kind: "codex" });
    rerender("two");
    expect(result.current).toEqual({ kind: "cargo", percent: null });
    act(() => store.update("two", pane, { kind: "cargo", percent: 80 }));
    expect(result.current).toEqual({ kind: "cargo", percent: 80 });
    rerender(undefined);
    act(() => store.update("two", pane, { kind: "cargo", percent: 95 }));
    expect(result.current).toBeUndefined();
  });
});
