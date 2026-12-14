import { describe, expect, it } from "vitest";
import type { SessionSummary, TaskTab } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import {
  emptyWorkspaceView, hostCatalogDocument, hostFromTarget, restoreWorkspace, workspaceDocument, workspaceTabKey,
} from "../workspace/workspaceModel";
import {
  adjacentTabKey,
  openTerminalTab,
  reconcileTerminalTabs,
  renderedTabOrder,
  reorderTab,
  syncTabTerminalSize,
  tabCloseTargets,
  tabMovePlacement,
} from "./tabState";

function session(id: string): SessionSummary {
  return {
    target: { kind: "local" },
    session_id: id,
    name: id,
    status: "running",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
    next_sequence: "0",
  };
}

describe("terminal tab state", () => {
  it("skips quiet tabs and wraps to a pinned tab regardless of output arrival order", () => {
    const task = "task:local:build";
    const order = renderedTabOrder(["first", "shell", task, "remote"], ["first", "shell", "remote", task], [task]);
    const unseen = new Set([task, "closed", "remote"]);
    expect(adjacentTabKey(order, "first", 1, unseen)).toBe("remote");
    expect(adjacentTabKey(order, "remote", 1, unseen)).toBe(task);
    expect(adjacentTabKey(order, "first", -1, unseen)).toBe(task);
    expect(adjacentTabKey(order, null, 1, unseen)).toBe(task);
    expect(adjacentTabKey(order, "closed", -1, unseen)).toBe("remote");
    expect(adjacentTabKey(order, "first", 1, new Set(["closed"]))).toBeNull();
    expect(adjacentTabKey(order, task, 1, new Set())).toBeNull();
  });

  it("cycles through the visible order including pinned tasks and starts at an edge without a selection", () => {
    const task = "task:local:build";
    const order = renderedTabOrder(["shell", task, "remote"], ["shell", "remote", task], [task]);
    expect(adjacentTabKey(order, "remote", 1)).toBe(task);
    expect(adjacentTabKey(order, task, -1)).toBe("remote");
    expect(adjacentTabKey(order, task, 1)).toBe("shell");
    expect(adjacentTabKey(order, null, 1)).toBe(task);
    expect(adjacentTabKey(order, "removed", -1)).toBe("remote");
    expect(adjacentTabKey([], null, 1)).toBeNull();
  });

  it("inserts a new session after its source without mutating the existing tabs", () => {
    const tabs = [session("first"), session("second"), session("third")];
    const created = session("created");

    expect(openTerminalTab(tabs, created, sessionKey(tabs[1]))).toEqual([
      tabs[0], tabs[1], created, tabs[2],
    ]);
    expect(tabs.map((tab) => tab.session_id)).toEqual(["first", "second", "third"]);
  });

  it("appends when the source tab was closed or no insertion anchor was supplied", () => {
    const tabs = [session("first"), session("second")];
    const created = session("created");

    expect(openTerminalTab(tabs, created, sessionKey(session("closed")))).toEqual([...tabs, created]);
    expect(openTerminalTab(tabs, created)).toEqual([...tabs, created]);
  });

  it("updates an already-open session without moving it to the supplied anchor", () => {
    const tabs = [session("first"), session("second"), session("third")];
    const updated = { ...tabs[0], name: "renamed" };

    expect(openTerminalTab(tabs, updated, sessionKey(tabs[1]))).toEqual([
      updated, tabs[1], tabs[2],
    ]);
    expect(tabs[0].name).toBe("first");
  });

  it("opens a session once and preserves tab order", () => {
    const first = session("first");
    const second = session("second");
    const tabs = openTerminalTab(openTerminalTab([], first), second);

    expect(openTerminalTab(tabs, first).map((tab) => tab.session_id)).toEqual([
      "first",
      "second",
    ]);
  });

  it("opens equal daemon session ids from different targets as separate tabs", () => {
    const local = session("same");
    const remote = {
      ...session("same"),
      target: { kind: "ssh", destination: "ctmux-docker" } as const,
    };

    expect(openTerminalTab(openTerminalTab([], local), remote)).toEqual([
      local,
      remote,
    ]);
  });

  it("keeps only listed tabs except the active transition", () => {
    const tabs = [session("first"), session("second")];
    const listed = [{ ...session("second"), name: "updated" }];

    expect(reconcileTerminalTabs(tabs, listed, sessionKey(tabs[0]))).toEqual([
      tabs[0],
      listed[0],
    ]);
    expect(reconcileTerminalTabs(tabs, listed, null)).toEqual([listed[0]]);
  });

  it("keeps tab geometry synchronized with the active attachment", () => {
    const tabs = [session("first"), session("second")];
    const terminalSize = {
      columns: 107,
      rows: 34,
      pixel_width: null,
      pixel_height: null,
    };

    expect(syncTabTerminalSize(tabs, sessionKey(tabs[1]), terminalSize)).toEqual([
      tabs[0],
      { ...tabs[1], terminal_size: terminalSize },
    ]);
  });
});

describe("workspace tab ordering", () => {
  it("targets other tabs or the tabs to the right in mixed strip order, keeping pins", () => {
    const task = "task:local:build";
    const pinned = ["pinned", "task:local:watch"];
    const order = [...pinned, "first", task, "last"];
    expect(tabCloseTargets(order, task, pinned, "others")).toEqual(["first", "last"]);
    expect(tabCloseTargets(order, task, pinned, "right")).toEqual(["last"]);
    expect(tabCloseTargets(order, "pinned", pinned, "right")).toEqual(["first", task, "last"]);
    expect(tabCloseTargets(order, "first", pinned, "others")).toEqual([task, "last"]);
    expect(tabCloseTargets(order, "last", pinned, "right")).toEqual([]);
  });

  it.each(["others", "right"] as const)("closes nothing for a missing anchor or all pinned tabs (%s)", (scope) => {
    const order = ["first", "last"];
    expect(tabCloseTargets(order, "missing", [], scope)).toEqual([]);
    expect(tabCloseTargets(order, "first", order, scope)).toEqual([]);
    expect(tabCloseTargets(["only"], "only", [], scope)).toEqual([]);
  });

  it("moves an open tab before or after a stable anchor without changing other tabs", () => {
    const order = ["first", "second", "third", "fourth"];
    expect(reorderTab(order, "first", { anchor_key: "third", side: "after" }))
      .toEqual(["second", "third", "first", "fourth"]);
    expect(reorderTab(order, "fourth", { anchor_key: "second", side: "before" }))
      .toEqual(["first", "fourth", "second", "third"]);
    expect(order).toEqual(["first", "second", "third", "fourth"]);
  });

  it("finds a neighboring placement without wrapping at either end", () => {
    const order = ["first", "second", "third"];
    expect(tabMovePlacement(order, "second", -1)).toEqual({ anchor_key: "first", side: "before" });
    expect(tabMovePlacement(order, "second", 1)).toEqual({ anchor_key: "third", side: "after" });
    expect(tabMovePlacement(order, "first", -1)).toBeNull();
    expect(tabMovePlacement(order, "third", 1)).toBeNull();
    expect(tabMovePlacement(order, "closed", 1)).toBeNull();
  });

  it("returns the original order for stale or unchanged placements", () => {
    const order = ["first", "second", "third"];
    expect(reorderTab(order, "closed", { anchor_key: "first", side: "before" })).toBe(order);
    expect(reorderTab(order, "first", { anchor_key: "closed", side: "before" })).toBe(order);
    expect(reorderTab(order, "first", { anchor_key: "first", side: "after" })).toBe(order);
    expect(reorderTab(order, "first", { anchor_key: "second", side: "before" })).toBe(order);
    expect(reorderTab(order, "third", { anchor_key: "second", side: "after" })).toBe(order);
  });

  it("uses only visible tabs and preserves the strip's fallback order", () => {
    const order = ["task", "closed", "task", "first"];
    const visible = renderedTabOrder(order, ["first", "second", "task", "unplaced-task"]);
    expect(visible).toEqual(["task", "first", "second", "unplaced-task"]);
    expect(renderedTabOrder(visible, ["first", "second", "task", "unplaced-task"])).toBe(visible);
    expect(tabMovePlacement(visible, "task", 1)).toEqual({ anchor_key: "first", side: "after" });
  });

  it("persists interleaved tasks and same-ID sessions without changing the active tab", () => {
    const local = session("same");
    const remote = {
      ...session("same"),
      target: { kind: "ssh", host_id: "builder", destination: "build.example" } as const,
    };
    const task: TaskTab = { kind: "task", host_id: "local", task_id: "checks" };
    const active_key = workspaceTabKey(task);
    const order = [sessionKey(local), active_key, sessionKey(remote)];
    const tab_order = reorderTab(order, sessionKey(local), { anchor_key: sessionKey(remote), side: "after" });
    const view = {
      ...emptyWorkspaceView(),
      hosts: [hostFromTarget(local.target), hostFromTarget(remote.target)],
      targets: [local.target, remote.target],
      sessions: [local, remote],
      tabs: [local, remote],
      task_references: [{ host_id: task.host_id, task_id: task.task_id, definition_id: null, applied_revision: null, is_default: false }],
      task_tabs: [task],
      tab_order,
      active_tab_key: active_key,
    };
    const document = workspaceDocument(view);
    expect(document.schema_version).toBe(10);
    expect(document.tabs.map(workspaceTabKey)).toEqual([active_key, sessionKey(remote), sessionKey(local)]);
    expect(document.active_tab).toEqual(task);
    const restored = restoreWorkspace(document, hostCatalogDocument(view));
    expect(restored.tab_order).toEqual(tab_order);
    expect(restored.active_tab_key).toBe(active_key);
  });
});
