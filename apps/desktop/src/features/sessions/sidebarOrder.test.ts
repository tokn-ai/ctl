// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ConnectionTarget } from "../../lib/types";
import { LOCAL_TARGET, sessionKey, targetKey } from "../targets/targets";
import { orderedSidebarGroups, useSidebarOrder } from "./sidebarOrder";

const preference = "ctmux.desktop.sidebar_order";
type Group = ReturnType<typeof orderedSidebarGroups>[number];

function group(target: ConnectionTarget, ...ids: string[]): Group {
  return {
    target,
    sessions: ids.map((session_id) => ({
      target, session_id, name: session_id, status: "unknown", next_sequence: "0",
      terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    })),
  };
}

const local = group(LOCAL_TARGET, "one", "two");
const remote = group({ kind: "ssh", host_id: "build", destination: "builder" }, "one", "two");
const empty = group({ kind: "ssh", host_id: "test", destination: "tester" });
const hosts = ["local", "host:build", "host:test"];

function rows(order: ReturnType<typeof useSidebarOrder>["order"], groups = [local, remote, empty]) {
  return orderedSidebarGroups(groups, order).map(({ target, sessions }) =>
    [targetKey(target), ...sessions.map((session) => session.session_id)]);
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.removeItem(preference);
});

describe("sidebar order", () => {
  it("restores independent host and session moves by ID after renames and discovery changes", () => {
    const { result, unmount } = renderHook(useSidebarOrder);
    act(() => {
      result.current.move(null, hosts, "host:test", "local", "before");
      result.current.move("host:build", ["one", "two"], "one", "two", "after");
    });
    expect(rows(result.current.order)).toEqual([
      ["host:test"], ["local", "one", "two"], ["host:build", "two", "one"],
    ]);
    unmount();

    const renamed = group({ kind: "ssh", host_id: "build", destination: "alternate" }, "new", "one", "two");
    renamed.sessions[1].name = "Renamed";
    const added = group({ kind: "ssh", host_id: "extra", destination: "extra" });
    const restored = renderHook(useSidebarOrder).result.current.order;
    expect(rows(restored, [added, renamed, local, empty])).toEqual([
      ["host:test"], ["local", "one", "two"], ["host:build", "two", "one", "new"], ["host:extra"],
    ]);
    expect(renamed.sessions.map((session) => session.session_id)).toEqual(["new", "one", "two"]);
  });

  it("inserts beside the source on its host while keeping hidden and newly discovered siblings", () => {
    localStorage.setItem(preference, JSON.stringify({ "host:build": ["two", "offline"] }));
    const { result, unmount } = renderHook(useSidebarOrder);
    const updated = group(remote.target, "new", "one", "two", "three");
    const sessions = [...local.sessions, ...updated.sessions];
    act(() => result.current.insertAfter(sessions, updated.sessions[0], sessionKey(remote.sessions[1])));
    expect(rows(result.current.order, [local, updated])).toEqual([
      ["local", "one", "two"], ["host:build", "two", "new", "one", "three"],
    ]);
    unmount();
    const restored = renderHook(useSidebarOrder).result.current.order;
    expect(restored).toEqual({ "host:build": ["two", "new", "offline", "one", "three"] });
  });

  it("ignores a missing source or a matching session ID on another host", () => {
    const { result } = renderHook(useSidebarOrder);
    const created = group(remote.target, "new").sessions[0];
    const sessions = [...local.sessions, ...remote.sessions, created];
    act(() => {
      result.current.insertAfter(sessions, created, sessionKey(local.sessions[0]));
      result.current.insertAfter(sessions, created, sessionKey({ target: remote.target, session_id: "gone" }));
    });
    expect(localStorage.getItem(preference)).toBeNull();
  });

  it("does not drop hidden siblings when moving two visible ones", () => {
    const { result } = renderHook(useSidebarOrder);
    act(() => result.current.move(null, hosts, "host:test", "local", "before"));
    expect(rows(result.current.order, [remote, empty])).toEqual([["host:test"], ["host:build", "one", "two"]]);
    act(() => result.current.move(null, ["host:test", "host:build"], "host:build", "host:test", "before"));
    expect(rows(result.current.order)).toEqual([
      ["host:build", "one", "two"], ["local", "one", "two"], ["host:test"],
    ]);
  });

  it("leaves the original order and storage untouched on stale, same-row and same-slot drops", () => {
    const { result } = renderHook(useSidebarOrder);
    const original = result.current.order;
    act(() => {
      result.current.move(null, hosts, "missing", "local", "after");
      result.current.move(null, hosts, "local", "missing", "after");
      result.current.move(null, hosts, "local", "local", "after");
      result.current.move(null, hosts, "host:build", "host:test", "before");
    });
    expect(result.current.order).toBe(original);
    expect(localStorage.getItem(preference)).toBeNull();
  });

  it("keeps temporary SSH destinations and their sessions out of storage", () => {
    const temporary = group({ kind: "ssh", destination: "temporary" }, "a", "b");
    const { result } = renderHook(useSidebarOrder);
    act(() => {
      result.current.move(null, ["local", "ssh:temporary"], "local", "ssh:temporary", "after");
      result.current.move("ssh:temporary", ["a", "b"], "b", "a", "before");
    });
    expect(rows(result.current.order, [local, temporary])).toEqual([["ssh:temporary", "b", "a"], ["local", "one", "two"]]);
    expect(JSON.parse(localStorage.getItem(preference)!)).toEqual({ hosts: ["local"] });
  });

  it("ignores broken preferences, duplicate IDs and malformed lists", () => {
    localStorage.setItem(preference, "{");
    expect(renderHook(useSidebarOrder).result.current.order).toEqual({});
    localStorage.setItem(preference, JSON.stringify({
      hosts: ["host:test", null, "host:test", "host:", "ssh:temporary"],
      "host:build": ["two", "two", 1], local: "invalid", unknown: ["value"],
    }));
    expect(renderHook(useSidebarOrder).result.current.order).toEqual({ hosts: ["host:test"], "host:build": ["two"] });
  });

  it("keeps manual order in memory when the webview blocks storage", () => {
    const blocked = () => { throw new Error("Unavailable"); };
    vi.stubGlobal("localStorage", { getItem: blocked, setItem: blocked });
    const { result } = renderHook(useSidebarOrder);
    act(() => result.current.move("local", ["one", "two"], "two", "one", "before"));
    expect(rows(result.current.order)[0]).toEqual(["local", "two", "one"]);
  });
});
