// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { useUnseenTabOutput } from "./useUnseenTabOutput";

afterEach(cleanup);

function renderTabs(open: string[], visible: string | null) {
  return renderHook(({ open, visible }) => useUnseenTabOutput(new Set(open), visible), {
    initialProps: { open, visible },
  });
}

describe("useUnseenTabOutput", () => {
  it("lets a new turn retract only its own unread output, even for updates in a single frame", () => {
    const { result } = renderTabs(["split"], null);
    const mark = result.current.markUnseenOutput;
    const shell = Symbol();
    const worker = Symbol();
    const activity = { extension_id: "assistant", name: "Assistant", kind: "running" } as const;
    act(() => {
      mark("split", { pane: worker, unread: true });
      mark("split", { pane: shell, unread: true });
      mark("split", { pane: worker, activity, unread: false });
    });
    const unread = result.current.unseen_output_keys;
    expect(unread).toEqual(new Set(["split"]));
    act(() => {
      mark("split", { pane: shell, unread: true });
      mark("split", { pane: worker, unread: false });
    });
    expect(result.current.unseen_output_keys).toBe(unread);
    act(() => mark("split", { pane: shell, unread: false }));
    expect(result.current.unseen_output_keys.size).toBe(0);
  });

  it("ignores activity-only updates and keeps unscoped output independent of pane updates", () => {
    const { result } = renderTabs(["tab"], null);
    const mark = result.current.markUnseenOutput;
    const pane = Symbol();
    act(() => mark("tab", {
      pane, activity: { extension_id: "monitor", name: "Monitor", kind: "metric", metric: "Memory", samples: [8] },
    }));
    expect(result.current.unseen_output_keys.size).toBe(0);
    act(() => {
      mark("tab");
      mark("tab", { pane, unread: false });
      mark("tab", { pane, activity: null });
    });
    expect(result.current.unseen_output_keys).toEqual(new Set(["tab"]));
  });

  it("clears all panes of a viewed or closed tab and checks the latest keys for late output", () => {
    const { result, rerender } = renderTabs(["split", "other"], null);
    const mark = result.current.markUnseenOutput;
    const update = { pane: Symbol(), unread: true };
    act(() => {
      mark("split", update);
      mark("split", { pane: Symbol(), unread: true });
      mark("other", update);
    });
    rerender({ open: ["split", "other"], visible: "split" });
    expect(result.current.unseen_output_keys).toEqual(new Set(["other"]));
    rerender({ open: ["split", "new"], visible: "split" });
    expect(result.current.unseen_output_keys.size).toBe(0);
    act(() => {
      mark("split", update);
      mark("other", update);
      mark("new", update);
    });
    rerender({ open: ["split", "other", "new"], visible: null });
    expect(result.current.unseen_output_keys).toEqual(new Set(["new"]));
  });
});
