// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TabActivityContext, TabActivityStore, useTabActivity } from "./TabActivityContext";

afterEach(cleanup);

const assistant = { extension_id: "assistant", name: "Assistant" };
const running = { ...assistant, kind: "running" } as const;
const build = { extension_id: "build", name: "Build", kind: "progress" } as const;
const metric = { extension_id: "monitor", name: "Monitor", kind: "metric", metric: "Memory" } as const;

describe("TabActivityStore", () => {
  it("keeps requests for input ahead of progress and reveals other pending panes in turn", () => {
    const store = new TabActivityStore();
    const builder = Symbol(), first = Symbol(), second = Symbol();
    const approval = { ...assistant, kind: "attention", reason: "approval" } as const;
    const question = { ...assistant, kind: "attention", reason: "question" } as const;
    store.update("split", builder, { ...build, percent: 22 });
    store.update("split", first, approval);
    store.update("split", second, question);
    store.update("split", builder, { ...build, percent: 44 });
    expect(store.current("split")).toBe(approval);
    store.update("split", first, running);
    expect(store.current("split")).toBe(question);
    store.update("split", second, null);
    expect(store.current("split")).toEqual({ ...build, percent: 44 });
  });

  it("prioritizes progress over running and shows the latest metric after both stop", () => {
    const store = new TabActivityStore();
    const monitor = Symbol(), builder = Symbol(), worker = Symbol();
    store.update("split", monitor, { ...metric, samples: [5] });
    store.update("split", builder, { ...build, percent: 0 });
    store.update("split", worker, running);
    const changed = vi.fn();
    const unsubscribe = store.subscribe("split", changed);
    store.update("split", monitor, { ...metric, samples: [5, 16] });
    expect(changed).not.toHaveBeenCalled();
    expect(store.current("split")).toEqual({ ...build, percent: 0 });
    store.update("split", builder, null);
    expect(store.current("split")).toBe(running);
    store.update("split", worker, null);
    expect(store.current("split")).toEqual({ ...metric, samples: [5, 16] });
    expect(changed).toHaveBeenCalledTimes(2);
    unsubscribe();
  });

  it("notifies only the affected tab and discards all activity on close", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const changed = vi.fn();
    const unsubscribe = store.subscribe("one", changed);
    store.update("other", pane, running);
    expect(changed).not.toHaveBeenCalled();
    store.update("one", pane, running);
    store.update("one", Symbol(), { ...build, percent: 60 });
    changed.mockClear();
    store.retain(new Set(["other"]));
    expect(store.current("other")).toBe(running);
    expect(store.current("one")).toBeUndefined();
    expect(changed).toHaveBeenCalledOnce();
    unsubscribe();
    store.update("one", pane, { ...metric, samples: [2] });
    expect(changed).toHaveBeenCalledOnce();
  });
});

describe("useTabActivity", () => {
  it("reads and observes the new key when a row is reused, including a closed tab", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    store.update("one", pane, running);
    store.update("two", pane, { ...build, percent: null });
    const { result, rerender } = renderHook((key: string | undefined) => useTabActivity(key), {
      initialProps: "one",
      wrapper: ({ children }) => <TabActivityContext value={store}>{children}</TabActivityContext>,
    });
    expect(result.current).toBe(running);
    rerender("two");
    expect(result.current).toEqual({ ...build, percent: null });
    act(() => store.update("two", pane, { ...build, percent: 80 }));
    expect(result.current).toEqual({ ...build, percent: 80 });
    rerender(undefined);
    act(() => store.update("two", pane, { ...build, percent: 95 }));
    expect(result.current).toBeUndefined();
  });
});
