import { describe, expect, it } from "vitest";
import { adjacentPane, balancedDividerPosition, layoutTopology, swapPanes, viewDividers } from "./viewLayout";
import type { ViewLayout } from "../../lib/types";

const leaf = (terminal_id: string): ViewLayout => ({ kind: "terminal", terminal_id });

describe("server view geometry", () => {
  const layout: ViewLayout = {
    kind: "split", axis: "horizontal", weights: [3, 2],
    children: [leaf("a"), { kind: "split", axis: "vertical", weights: [2, 1], children: [leaf("b"), leaf("c")] }],
  };
  const panes = [
    { terminal_id: "a", left: 0, top: 0, width: 50, height: 40, visible: true },
    { terminal_id: "b", left: 51, top: 0, width: 49, height: 20, visible: true },
    { terminal_id: "c", left: 51, top: 21, width: 49, height: 19, visible: true },
  ];

  it("centers dividers in server-allocated gaps for nested splits", () => {
    expect(viewDividers(layout, panes)).toEqual([
      { path: "root.1.0", split_path: [1], boundary: 0, vertical: false, left: 51, top: 20.5, length: 49, before: 20, after: 19 },
      { path: "root.0", split_path: [], boundary: 0, vertical: true, left: 50.5, top: 0, length: 40, before: 50, after: 49 },
    ]);
  });

  it("keeps divider paths and swap targets in the grid when an overlay covers them", () => {
    const layered: ViewLayout = { kind: "layers", tiled: layout, detached: ["e"],
      floating: [{ terminal_id: "d", bounds: { left: 0, top: 0, width: 100, height: 100 } }] };
    const covered = [...panes, { ...panes[0], terminal_id: "d", width: 100 }];
    expect(viewDividers(layered, covered)).toEqual(viewDividers(layout, panes));
    expect(swapPanes(layered, "a", "c")).toEqual({ ...layered, tiled: swapPanes(layout, "a", "c") });
    expect(viewDividers({ ...layered, tiled: null }, covered)).toEqual([]);
  });

  it("balances a nested pair within its own span and counts its inner gap toward the parent", () => {
    const nested: ViewLayout = {
      kind: "split", axis: "horizontal", children: [
        leaf("a"), { kind: "split", axis: "horizontal", children: [leaf("b"), leaf("c")] },
      ],
    };
    const [inner, outer] = viewDividers(nested, [
      { ...panes[0], width: 30 },
      { ...panes[0], terminal_id: "b", left: 31, width: 20 },
      { ...panes[0], terminal_id: "c", left: 52, width: 48 },
    ]);
    expect(balancedDividerPosition(inner)).toBe(65);
    expect(balancedDividerPosition(outer)).toBe(50);
  });

  it("navigates and swaps panes across nested splits", () => {
    expect(adjacentPane(panes, "b", "down")).toBe("c");
    expect(adjacentPane(panes, "c", "left")).toBe("a");
    expect(swapPanes(layout, "a", "c")).toEqual({
      kind: "split", axis: "horizontal", weights: [3, 2],
      children: [leaf("c"), { kind: "split", axis: "vertical", weights: [2, 1], children: [leaf("b"), leaf("a")] }],
    });
  });

  it("crosses the closest shared edge even when a farther pane is perfectly aligned", () => {
    const row = [...panes, { ...panes[0], terminal_id: "d", left: 101 }];
    expect(adjacentPane(row, "a", "right")).toBe("b");
    expect(adjacentPane(row, "d", "left")).toBe("b");
    expect(adjacentPane(row, "b", "right")).toBe("d");
    expect(adjacentPane(row, "a", "down")).toBeUndefined();
    expect(adjacentPane(row, "d", "up")).toBeUndefined();
    const column = row.map(({ left, top, width, height, ...pane }) =>
      ({ ...pane, left: top, top: left, width: height, height: width }));
    expect(adjacentPane(column, "a", "down")).toBe("b");
    expect(adjacentPane(column, "d", "up")).toBe("b");
    expect(adjacentPane(column, "a", "left")).toBeUndefined();
    expect(adjacentPane(column, "d", "right")).toBeUndefined();
  });

  it("prefers a longer shared edge, then the closest center, then the top or left pane", () => {
    const [origin, upper, lower] = panes;
    const same = { ...lower, top: 21, height: 20 };
    const tall = { ...origin, height: 41 };
    expect(adjacentPane([same, upper, tall], "a", "right")).toBe("b");
    expect(adjacentPane([upper, tall, same], "a", "right")).toBe("b");
    expect(adjacentPane([upper, { ...tall, height: 42 }, same], "a", "right")).toBe("c");
    expect(adjacentPane([tall, { ...upper, height: 4 }, { ...lower, top: 5, height: 80 }], "a", "right")).toBe("c");
  });

  it("skips hidden panes and ignores corner contact", () => {
    const [origin, upper, lower] = panes;
    const hidden = { ...upper, visible: false };
    expect(adjacentPane([origin, hidden, lower], "a", "right")).toBe("c");
    expect(adjacentPane([origin, hidden, lower], "b", "left")).toBeUndefined();
    expect(adjacentPane([origin, { ...lower, top: 40 }], "a", "right")).toBeUndefined();
    expect(adjacentPane(panes, "missing", "left")).toBeUndefined();
  });

  it("keeps split identity stable across weight changes and distinguishes topology changes", () => {
    expect(layoutTopology({ ...layout, weights: [1, 4] })).toBe(layoutTopology(layout));
    expect(layoutTopology(swapPanes(layout, "a", "c"))).not.toBe(layoutTopology(layout));
    expect(viewDividers(layout, panes.filter((pane) => pane.terminal_id !== "b"))).toEqual([
      { path: "root.0", split_path: [], boundary: 0, vertical: true, left: 50.5, top: 0, length: 40, before: 50, after: 49 },
    ]);
  });
});
