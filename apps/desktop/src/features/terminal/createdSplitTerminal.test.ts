import { expect, it } from "vitest";
import type { SessionView, ViewLayout } from "../../lib/types";
import { createdSplitTerminal } from "./createdSplitTerminal";

const leaf = (terminal_id: string): ViewLayout => ({ kind: "terminal", terminal_id });
const size = { columns: 80, rows: 24, pixel_width: null, pixel_height: null };
function view(revision: string, ids: string[], right: ViewLayout): SessionView {
  return {
    session_id: "session", session_name: "Shell", view_id: "view", revision,
    canvas_size: size, zoomed_terminal_id: null,
    layout: { kind: "split", axis: "horizontal", children: [leaf("a"), right] },
    panes: ids.map((terminal_id) => ({ terminal_id, left: 0, top: 0, columns: 39, rows: 12 })),
    terminals: [...ids].reverse().map((terminal_id) => ({
      terminal_id, name: terminal_id, terminal_size: size, next_sequence: "0",
    })),
  };
}

const before = view("9007199254740992", ["a", "b"], leaf("b"));
const after = view("9007199254740993", ["a", "c", "b"], {
  kind: "split", axis: "vertical", children: [leaf("b"), leaf("c")],
});

it("finds the new nested sibling after a zoomed split regardless of array order", () => {
  expect(createdSplitTerminal({ ...before, zoomed_terminal_id: "b" }, after, "b", "vertical")).toBe("c");
});

it("requires the requested source, direction and sibling order", () => {
  expect(createdSplitTerminal(before, after, "a", "vertical")).toBeUndefined();
  expect(createdSplitTerminal(before, after, "b", "horizontal")).toBeUndefined();
  const reversed = view(after.revision, ["a", "b", "c"], {
    kind: "split", axis: "vertical", children: [leaf("c"), leaf("b")],
  });
  expect(createdSplitTerminal(before, reversed, "b", "vertical")).toBeUndefined();
});

it.each([
  { session_id: "other" }, { view_id: "other" }, { zoomed_terminal_id: "b" },
  { revision: before.revision }, { revision: "9007199254740994" },
  { panes: before.panes }, { terminals: before.terminals },
  { panes: [...after.panes, { ...after.panes[0], terminal_id: "d" }] },
  { panes: after.panes.map((pane) => pane.terminal_id === "a" ? { ...pane, terminal_id: "d" } : pane) },
])("ignores an ambiguous or stale split reply %o", (change) => {
  expect(createdSplitTerminal(before, { ...after, ...change }, "b", "vertical")).toBeUndefined();
});
