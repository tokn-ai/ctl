import { describe, expect, it } from "vitest";
import type { SessionSummary } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import {
  emptyWorkspaceView,
  restoreWorkspace,
  workspaceDocument,
  workspaceTabKey,
  type WorkspaceView,
} from "./workspaceModel";
import {
  captureClosedWorkspaceTab,
  captureClosedWorkspaceTabs,
  closeWorkspaceTabs,
  nextClosedTab,
  openWorkspaceSessionTab,
  openWorkspaceTaskTab,
  rememberClosedWorkspaceTab,
  reopenableTabs,
  setWorkspaceTabPinned,
  type ClosedWorkspaceTab,
} from "./workspaceTabs";

function session(session_id: string): SessionSummary {
  return {
    target: { kind: "local" },
    session_id,
    name: session_id,
    status: "running",
    terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    next_sequence: "0",
  };
}

function workspace(): WorkspaceView {
  const tabs = [session("first"), session("second"), session("third")];
  const task_tabs = [
    { kind: "task" as const, host_id: "local", task_id: "build" },
    { kind: "task" as const, host_id: "local", task_id: "watch" },
  ];
  return {
    ...emptyWorkspaceView(),
    sessions: [...tabs, session("created")],
    tabs,
    task_tabs,
    task_references: task_tabs.map((tab) => ({
      host_id: tab.host_id,
      task_id: tab.task_id,
      definition_id: null,
      applied_revision: null,
      is_default: false,
    })),
    tab_order: [
      sessionKey(tabs[0]), workspaceTabKey(task_tabs[0]), sessionKey(tabs[1]),
      workspaceTabKey(task_tabs[1]), sessionKey(tabs[2]),
    ],
    active_tab_key: sessionKey(tabs[1]),
  };
}

function closeWithHistory(view: WorkspaceView, ...keys: string[]): WorkspaceView {
  const entries = captureClosedWorkspaceTabs(view, new Map(keys.map((key) => [key, false])));
  return closeWorkspaceTabs(view, keys, undefined, entries);
}

describe("workspace session tab opening", () => {
  it("forgets a closed tab's attachment even if the same tab is reopened offline", () => {
    const view = workspace();
    const [first, second] = view.tabs;
    const keep = { host_id: "local", session_id: second.session_id, resize_with_window: true };
    view.attached_tabs = [
      { host_id: "local", session_id: first.session_id, resize_with_window: false },
      keep,
    ];
    const closed = closeWorkspaceTabs(view, [sessionKey(first)]);
    const reopened = openWorkspaceSessionTab(closed, first);
    const saved = workspaceDocument(reopened);
    expect(saved.attached_tabs).toEqual([keep]);
    expect(restoreWorkspace(saved).attached_tabs).toEqual([keep]);
  });

  it("inserts after the source across interleaved tasks and persists that order", () => {
    const before = workspace();
    const created = before.sessions[3];
    const next = openWorkspaceSessionTab(before, created, sessionKey(before.tabs[1]));

    expect(next.tabs.map((tab) => tab.session_id)).toEqual(["first", "second", "created", "third"]);
    expect(next.tab_order).toEqual([
      ...before.tab_order.slice(0, 3), sessionKey(created), ...before.tab_order.slice(3),
    ]);
    expect(next.active_tab_key).toBe(sessionKey(created));
    expect(next.task_tabs).toBe(before.task_tabs);
    expect(next.sessions).toBe(before.sessions);

    const saved = workspaceDocument(next);
    expect(saved.tabs.map(workspaceTabKey)).toEqual(next.tab_order);
    expect(restoreWorkspace(saved).tab_order).toEqual(next.tab_order);
    expect(before.tabs.map((tab) => tab.session_id)).toEqual(["first", "second", "third"]);
    expect(before.tab_order).toEqual(workspace().tab_order);
    expect(before.active_tab_key).toBe(sessionKey(before.tabs[1]));
  });

  it("selects a delayed shell when the last tab closed before it opened", () => {
    const before = workspace();
    const empty = closeWorkspaceTabs(before, before.tab_order);
    const created = before.sessions[3];
    const next = openWorkspaceSessionTab(empty, created, sessionKey(before.tabs[1]), "preserve");
    expect(next.tab_order).toEqual([sessionKey(created)]);
    expect(next.active_tab_key).toBe(sessionKey(created));
  });

  it("selects and updates an existing tab without moving it or surrounding tasks", () => {
    const before = workspace();
    const updated = { ...before.tabs[0], name: "renamed" };
    const next = openWorkspaceSessionTab(before, updated, sessionKey(before.tabs[1]));

    expect(next.tab_order).toEqual(before.tab_order);
    expect(next.tabs).toEqual([updated, ...before.tabs.slice(1)]);
    expect(next.active_tab_key).toBe(sessionKey(updated));
    expect(before.tabs[0].name).toBe("first");
  });

  it.each([undefined, "closed-session"])("appends safely when the anchor is %s", (after_tab_key) => {
    const before = workspace();
    const created = before.sessions[3];
    const next = openWorkspaceSessionTab(before, created, after_tab_key);

    expect(next.tabs).toEqual([...before.tabs, created]);
    expect(next.tab_order).toEqual([...before.tab_order, sessionKey(created)]);
  });

  it("discards a closed anchor from the unified order before placing the new tab", () => {
    const before = workspace();
    const anchor = sessionKey(before.tabs[1]);
    before.tabs = before.tabs.filter((tab) => sessionKey(tab) !== anchor);
    const created = before.sessions[3];
    const next = openWorkspaceSessionTab(before, created, anchor);

    expect(next.tab_order).toEqual([
      ...before.tab_order.filter((key) => key !== anchor), sessionKey(created),
    ]);
    expect(next.tabs).toEqual([...before.tabs, created]);
  });
});

describe("closed workspace tabs", () => {
  it("uses the menu tab only when the current selection closes and the menu tab survives", () => {
    const view = workspace();
    const [first, build, second, watch, third] = view.tab_order;
    view.pinned_tab_keys = [first, build];
    expect(closeWorkspaceTabs(view, [second, watch, third], first).active_tab_key).toBe(first);
    expect(closeWorkspaceTabs(view, [watch, third], first).active_tab_key).toBe(second);
    expect(closeWorkspaceTabs(view, [second, third], "gone").active_tab_key).toBe(watch);
  });

  it("restores adjacent tabs picked from the sidebar in the same order they closed", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    const one = closeWithHistory(before, build);
    const both = closeWithHistory(one, second);
    expect(both.closed_tabs.map((entry) => entry.tab_key)).toEqual([second, build]);
    expect(one.closed_tabs).toEqual([captureClosedWorkspaceTab(before, build)]);

    const task = openWorkspaceTaskTab(both, before.task_tabs[0]);
    expect(task.tab_order).toEqual([first, build, watch, third]);
    const restored = openWorkspaceSessionTab(task, before.tabs[1]);
    expect(restored.tab_order).toEqual(before.tab_order);
    expect(restored.closed_tabs).toEqual([]);
  });

  it("restores individual and group closes in any order from an empty strip", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    let empty = closeWithHistory(before, second);
    empty = closeWithHistory(empty, first, build);
    empty = closeWithHistory(empty, watch);
    empty = closeWithHistory(empty, third);
    expect(empty.tab_order).toEqual([]);
    for (const keys of [
      [third, watch, build, first, second],
      [second, first, build, watch, third],
      [watch, first, third, second, build],
    ]) {
      let view = empty;
      const visible = new Set<string>();
      for (const key of keys) {
        const choice = nextClosedTab(view, view.closed_tabs, key)!;
        view = choice.kind === "session"
          ? openWorkspaceSessionTab(view, choice.session, choice.entry.position)
          : openWorkspaceTaskTab(view, choice.entry.tab, choice.entry.position);
        visible.add(key);
        expect(view.tab_order).toEqual(before.tab_order.filter((item) => visible.has(item)));
      }
      expect(view.tabs).toEqual(before.tabs);
      expect(view.closed_tabs).toEqual([]);
    }
  });

  it("keeps a manual move and a new pin when another pinned tab closes", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    before.pinned_tab_keys = [first, build];
    const one = closeWithHistory(before, build);
    const pinned = setWorkspaceTabPinned(one, second, true);
    const moved = { ...pinned, tab_order: [second, first, third, watch] };
    const both = closeWithHistory(moved, first);

    const task = openWorkspaceTaskTab(both, before.task_tabs[0]);
    expect(task.tab_order).toEqual([second, build, third, watch]);
    const restored = openWorkspaceSessionTab(task, before.tabs[0]);
    expect(restored.tab_order).toEqual([second, first, build, third, watch]);
    expect(workspaceDocument(restored).pinned_tabs?.map(workspaceTabKey)).toEqual([second, first, build]);
  });

  it("ignores stale sessions and removed tasks when combining close positions", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    const one = closeWithHistory(before, first, build);
    one.sessions = one.sessions.slice(1);
    one.task_references = one.task_references.slice(1);
    const closed = closeWithHistory(one, second, watch);
    expect(reopenableTabs(closed, closed.closed_tabs).map(({ entry }) => entry.tab_key)).toEqual([watch, second]);
    expect(closed.closed_tabs[0].position.group_order).toEqual([second, watch, third]);
  });

  it("drops evicted tabs from the shared order across individual closes", () => {
    const tabs = Array.from({ length: 22 }, (_, i) => session(String(i)));
    const keys = tabs.map(sessionKey);
    let view: WorkspaceView = { ...emptyWorkspaceView(), tabs, sessions: tabs, tab_order: keys };
    for (const key of keys) view = closeWithHistory(view, key);
    const retained = keys.slice(2);
    expect(view.closed_tabs.map((entry) => entry.tab_key)).toEqual([...retained].reverse());
    expect(view.closed_tabs[0].position.group_order).toEqual(retained);
    for (const tab of tabs.slice(2)) view = openWorkspaceSessionTab(view, tab);
    expect(view.tab_order).toEqual(retained);
  });

  it("restores a group of tasks and shells in its original order after out-of-order writes", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    const closed = new Map([[third, false], [watch, false], [first, true], [build, false]]);
    const entries = captureClosedWorkspaceTabs(before, closed);
    expect(entries.map((entry) => entry.tab_key)).toEqual([first, build, watch, third]);
    expect(entries[0]).toMatchObject({ kind: "session", was_attached: true });
    let view = closeWorkspaceTabs(before, [...closed.keys()], second);
    const history = entries.reduce<ClosedWorkspaceTab[]>(rememberClosedWorkspaceTab, []);
    for (const choice of reopenableTabs(view, history)) {
      view = choice.kind === "session"
        ? openWorkspaceSessionTab(view, choice.session, choice.entry.position)
        : openWorkspaceTaskTab(view, choice.entry.tab, choice.entry.position);
    }
    expect(view.tab_order).toEqual(before.tab_order);
  });

  it("remembers only the remaining closed tabs when picking a session and task directly", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    before.pinned_tab_keys = [first, build];
    const keys = [first, build, second, watch];
    const entries = captureClosedWorkspaceTabs(before, new Map(keys.map((key) => [key, false])));
    const closed = closeWorkspaceTabs(before, keys, third, entries);
    const saved = workspaceDocument(closed);
    expect(saved).not.toHaveProperty("closed_tabs");
    expect(restoreWorkspace(saved).closed_tabs).toEqual([]);

    const task = openWorkspaceTaskTab(closed, before.task_tabs[0]);
    const shell = openWorkspaceSessionTab(task, before.tabs[0]);
    expect(shell.tab_order).toEqual([first, build, third]);
    expect(shell.tabs).toEqual([before.tabs[0], before.tabs[2]]);
    expect(workspaceDocument(shell).pinned_tabs?.map(workspaceTabKey)).toEqual([first, build]);
    expect(shell.closed_tabs.map((entry) => entry.tab_key)).toEqual([watch, second]);
    expect(nextClosedTab(shell, shell.closed_tabs)?.entry.tab_key).toBe(watch);
    expect(closed.closed_tabs).toHaveLength(4);
  });

  it("restores a middle task before the surviving shell when both neighbors are still closed", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    const keys = [first, build, second, watch];
    const entries = captureClosedWorkspaceTabs(before, new Map(keys.map((key) => [key, false])));
    expect(entries[0].position.group_order).toEqual(before.tab_order);
    for (const entry of entries) expect(entry.position.group_order).toBe(entries[0].position.group_order);
    const history = entries.reduce<ClosedWorkspaceTab[]>(rememberClosedWorkspaceTab, []);
    let view = closeWorkspaceTabs(before, keys, third);
    const visible = new Set([third]);
    for (const key of [build, watch, second, first]) {
      const choice = nextClosedTab(view, history, key)!;
      view = choice.kind === "session"
        ? openWorkspaceSessionTab(view, choice.session, choice.entry.position)
        : openWorkspaceTaskTab(view, choice.entry.tab, choice.entry.position);
      visible.add(key);
      expect(view.tab_order).toEqual(before.tab_order.filter((item) => visible.has(item)));
    }
    expect(restoreWorkspace(workspaceDocument(view)).tab_order).toEqual(before.tab_order);
  });

  it("reopens a shell next to the surviving left tab ahead of a newly opened tab", () => {
    const before = workspace();
    const [first, ...keys] = before.tab_order;
    const entries = captureClosedWorkspaceTabs(before, new Map(keys.map((key) => [key, false])));
    const created = before.sessions[3];
    const view = openWorkspaceSessionTab(closeWorkspaceTabs(before, keys, first), created);
    const second = before.tabs[1];
    const position = entries.find((entry) => entry.tab_key === sessionKey(second))!.position;
    expect(openWorkspaceSessionTab(view, second, position).tab_order)
      .toEqual([first, sessionKey(second), sessionKey(created)]);
  });

  it("skips already reopened tabs, missing sessions and tasks removed from the workspace", () => {
    const before = workspace();
    const history = before.tab_order.map((key) => captureClosedWorkspaceTab(before, key)!);
    const view = closeWorkspaceTabs(before, before.tab_order.slice(1));
    view.task_references = view.task_references.slice(1);
    view.sessions = view.sessions.map((item) => item.session_id === "second" ? { ...item, status: "missing" } : item);
    expect(nextClosedTab(view, history)?.entry).toBe(history[3]);
    expect(reopenableTabs(view, history).map(({ entry }) => entry)).toEqual(history.slice(3));
    for (const key of [...before.tab_order.slice(0, 3), "unknown", ""]) {
      expect(nextClosedTab(view, history, key)).toBeNull();
    }
    view.task_references = [];
    expect(nextClosedTab(view, history)?.entry).toBe(history[4]);
    expect(nextClosedTab(view, history.slice(0, 4))).toBeNull();
    view.sessions = view.sessions.map((item) => ({ ...item, status: "exited" }));
    expect(reopenableTabs(view, history)).toEqual([]);
    expect(nextClosedTab(view, history)).toBeNull();
  });

  it("reopens the selected host's session or task without consuming newer entries", () => {
    const before = workspace();
    const remote: SessionSummary = {
      ...before.tabs[0], target: { kind: "ssh", host_id: "dev", destination: "dev.example" },
    };
    const remote_task = { ...before.task_tabs[0], host_id: "dev" };
    before.sessions.push(remote);
    before.tabs.push(remote);
    before.task_references.push({ ...before.task_references[0], host_id: "dev" });
    before.task_tabs.push(remote_task);
    const keys = [sessionKey(remote), workspaceTabKey(remote_task), ...before.tab_order.slice(0, 2)];
    let history: ClosedWorkspaceTab[] = [];
    for (const key of keys) {
      history = rememberClosedWorkspaceTab(history, captureClosedWorkspaceTab(before, key, true)!);
    }
    const view = closeWorkspaceTabs(before, keys);
    const renamed = { ...remote, name: "updated" };
    view.sessions = view.sessions.map((item) => item === remote ? renamed : item);
    expect(reopenableTabs(view, history).map(({ entry }) => entry.tab_key)).toEqual([...keys].reverse());
    expect(nextClosedTab(view, history, sessionKey(remote))).toEqual({
      kind: "session", entry: history[3], session: renamed,
    });
    expect(nextClosedTab(view, history, workspaceTabKey(remote_task))).toEqual({
      kind: "task", entry: history[2],
    });
    view.sessions = view.sessions.filter((item) => item !== renamed);
    view.task_references = view.task_references.filter((ref) => ref.host_id === "local");
    expect(nextClosedTab(view, history, sessionKey(remote))).toBeNull();
    expect(nextClosedTab(view, history, workspaceTabKey(remote_task))).toBeNull();
    expect(nextClosedTab(view, history)?.entry).toBe(history[0]);
    expect(reopenableTabs(view, history).map(({ entry }) => entry)).toEqual(history.slice(0, 2));
  });

  it("selects a surviving neighbor in strip order across pinned shells and tasks", () => {
    const before = workspace();
    const [first, build, second, watch, third] = before.tab_order;
    before.pinned_tab_keys = [second, third];
    before.tab_order = [third, second, watch, first, build];
    const next = closeWorkspaceTabs(before, [second, watch]);
    expect(next.active_tab_key).toBe(first);
    expect(next.pinned_tab_keys).toEqual([third]);
    expect(next.tab_order).toEqual([third, first, build]);
    expect(next.sessions).toBe(before.sessions);
    expect(next.task_references).toBe(before.task_references);
    expect(closeWorkspaceTabs(next, ["gone"])).toBe(next);
    const task = closeWorkspaceTabs(next, [first]);
    expect(task.active_tab_key).toBe(build);
    expect(restoreWorkspace(workspaceDocument(task)).active_tab_key).toBe(build);
    expect(closeWorkspaceTabs(task, [third]).active_tab_key).toBe(build);
    const last = closeWorkspaceTabs(task, [build]);
    expect(last.active_tab_key).toBe(third);
    expect(closeWorkspaceTabs(last, [third]).active_tab_key).toBeNull();
  });

  it("reopens a pinned task in its group and leaves new shells outside the group", () => {
    const before = workspace();
    const shell = sessionKey(before.tabs[1]);
    const task = before.task_tabs[0];
    const key = workspaceTabKey(task);
    const pinned = setWorkspaceTabPinned(setWorkspaceTabPinned(before, key, true), shell, true);
    expect(pinned.tab_order.slice(0, 2)).toEqual([key, shell]);
    expect(pinned.active_tab_key).toBe(before.active_tab_key);
    expect(pinned.tabs).toBe(before.tabs);
    expect(setWorkspaceTabPinned(pinned, key, true)).toBe(pinned);
    expect(setWorkspaceTabPinned(pinned, "closed", true)).toBe(pinned);

    const position = captureClosedWorkspaceTab(pinned, key)!.position;
    const closed = {
      ...pinned, pinned_tab_keys: [shell], tab_order: pinned.tab_order.slice(1), task_tabs: pinned.task_tabs.slice(1),
    };
    const restored = openWorkspaceTaskTab(closed, task, position);
    expect(restored.tab_order).toEqual(pinned.tab_order);
    expect(workspaceDocument(restored).pinned_tabs).toEqual(workspaceDocument(pinned).pinned_tabs);

    const created = before.sessions[3];
    const next = openWorkspaceSessionTab(restored, created, key);
    expect(next.tab_order.slice(0, 3)).toEqual([key, shell, sessionKey(created)]);
    const unpinned = setWorkspaceTabPinned(next, key, false);
    expect(unpinned.tab_order.slice(0, 3)).toEqual([shell, key, sessionKey(created)]);
    expect(unpinned.active_tab_key).toBe(sessionKey(created));
  });

  it("records a shell by key with visible neighbors and its attachment preference", () => {
    const before = workspace();
    const tab_key = sessionKey(before.tabs[0]);
    before.tab_order = ["stale", ...before.tab_order];
    const entry = captureClosedWorkspaceTab(before, tab_key, true);

    expect(entry).toEqual({
      kind: "session",
      tab_key,
      position: { left_key: null, right_key: workspaceTabKey(before.task_tabs[0]), index: 0 },
      was_attached: true,
    });
    expect(captureClosedWorkspaceTab(before, tab_key)).toMatchObject({ was_attached: false });
    expect(captureClosedWorkspaceTab(before, "stale")).toBeNull();
  });

  it("restores the first shell before the next task and aligns the shell list with the strip", () => {
    const before = workspace();
    const [first, second, third] = before.tabs;
    const [build, watch] = before.task_tabs;
    before.tab_order = [
      sessionKey(first), workspaceTabKey(build), sessionKey(third),
      workspaceTabKey(watch), sessionKey(second),
    ];
    const entry = captureClosedWorkspaceTab(before, sessionKey(first))!;
    const current = { ...first, name: "current name" };
    const closed = {
      ...before,
      sessions: [current, ...before.sessions.slice(1)],
      tabs: [second, third],
      tab_order: before.tab_order.slice(1),
    };
    const restored = openWorkspaceSessionTab(closed, current, entry.position);

    expect(restored.tabs).toEqual([current, third, second]);
    expect(restored.tab_order).toEqual(before.tab_order);
    expect(restored.active_tab_key).toBe(sessionKey(first));
    const saved = workspaceDocument(restored);
    expect(saved.tabs.map(workspaceTabKey)).toEqual(before.tab_order);
    expect(restoreWorkspace(saved).tab_order).toEqual(before.tab_order);
  });

  it("uses the surviving left neighbor or falls back to the prior index", () => {
    const before = workspace();
    const [first, second, third] = before.tabs;
    const [build] = before.task_tabs;
    const entry = captureClosedWorkspaceTab(before, sessionKey(second))!;
    const closed = {
      ...before,
      tabs: [first, third],
      task_tabs: [build],
      tab_order: [sessionKey(first), workspaceTabKey(build), sessionKey(third)],
    };
    expect(openWorkspaceSessionTab(closed, second, entry.position).tab_order)
      .toEqual([sessionKey(first), workspaceTabKey(build), sessionKey(second), sessionKey(third)]);

    const without_neighbors = { ...closed, tabs: [first], task_tabs: [], tab_order: [sessionKey(first)] };
    expect(openWorkspaceSessionTab(without_neighbors, second, entry.position).tab_order)
      .toEqual([sessionKey(first), sessionKey(second)]);
  });

  it("reopens a task in the mixed order without changing shell tabs or opening a second copy", () => {
    const before = workspace();
    const [build, watch] = before.task_tabs;
    const key = workspaceTabKey(build);
    const entry = captureClosedWorkspaceTab(before, key)!;
    const closed = {
      ...before,
      task_tabs: [watch],
      tab_order: before.tab_order.filter((tab_key) => tab_key !== key),
    };
    const reopened = openWorkspaceTaskTab(closed, build, entry.position);

    expect(entry).toEqual({
      kind: "task",
      tab_key: key,
      tab: build,
      position: { left_key: sessionKey(before.tabs[0]), right_key: sessionKey(before.tabs[1]), index: 1 },
    });
    expect(reopened.tabs).toBe(before.tabs);
    expect(reopened.tab_order).toEqual(before.tab_order);
    expect(reopened.active_tab_key).toBe(key);
    expect(workspaceDocument(reopened).active_tab).toEqual(build);
    expect(openWorkspaceTaskTab(reopened, build, { left_key: null, right_key: null, index: 0 })).toBe(reopened);
  });

  it("keeps a bounded newest-first stack and replaces an older close of the same tab", () => {
    let history: ClosedWorkspaceTab[] = [];
    for (let index = 0; index < 24; index++) {
      history = rememberClosedWorkspaceTab(history, {
        kind: "session",
        tab_key: sessionKey(session(String(index))),
        was_attached: false,
        position: { left_key: null, right_key: null, index },
      });
    }
    expect(history).toHaveLength(20);
    expect(history.map((entry) => entry.position.index)).toEqual(Array.from({ length: 20 }, (_, index) => 23 - index));
    const last = history[19];
    const entry: ClosedWorkspaceTab = { ...last, kind: "session", was_attached: true };
    const next = rememberClosedWorkspaceTab(history, entry);
    expect(next[0]).toBe(entry);
    expect(next.filter((tab) => tab.tab_key === last.tab_key)).toHaveLength(1);
    expect(next).toHaveLength(20);
    expect(history[19]).toBe(last);
  });
});
