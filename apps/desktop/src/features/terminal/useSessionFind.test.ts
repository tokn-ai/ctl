// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { SessionView } from "../../lib/types";
import { useSessionFind } from "./useSessionFind";

afterEach(cleanup);

function options(session_key: string, open = ["left", "right"], view_id = "view", terminal_id = "root") {
  const view: SessionView = {
    session_id: "left", session_name: "Shell", view_id, revision: "1",
    layout: { kind: "terminal", terminal_id },
    canvas_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    zoomed_terminal_id: null, terminals: [],
    panes: [{ terminal_id, columns: 80, rows: 24, left: 0, top: 0 }],
  };
  return { session_key, terminal_id: "root", open_session_keys: new Set(open), views: new Map([["left", { view }]]) };
}

describe("open terminal searches", () => {
  it("isolates searches by session even when both roots have the same terminal ID", () => {
    const { result, rerender } = renderHook(useSessionFind, { initialProps: options("left") });
    act(() => result.current.open());
    const left = result.current.draft;
    expect(left).toBeTruthy();
    rerender(options("right"));
    expect(result.current.draft).toBeNull();
    act(() => result.current.open());
    expect(result.current.draft).not.toBe(left);
    act(() => result.current.close());
    rerender(options("left"));
    expect(result.current.draft).toBe(left);
  });

  it.each([
    ["close", options("right", ["right"])],
    ["view replacement", options("right", undefined, "replacement")],
    ["pane removal", options("right", undefined, "view", "replacement")],
  ] as const)("discards hidden searches on %s even if the old IDs return", (_, changed) => {
    const { result, rerender } = renderHook(useSessionFind, { initialProps: options("left") });
    act(() => result.current.open());
    rerender(changed);
    rerender(options("left"));
    expect(result.current.draft).toBeNull();
  });
});
