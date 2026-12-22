// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ConnectionTarget, SessionSummary, SshConnectionTarget } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { sessionReference } from "./workspaceModel";
import { useWorkspaceConnections } from "./useWorkspaceConnections";

const local: ConnectionTarget = { kind: "local" };
const remote: ConnectionTarget = {
  kind: "ssh",
  host_id: "remote",
  destination: "remote",
};
const other: ConnectionTarget = {
  kind: "ssh",
  host_id: "other",
  destination: "other",
};

function session(target: ConnectionTarget, session_id: string): SessionSummary {
  return {
    target,
    session_id,
    name: session_id,
    status: "unknown",
    next_sequence: "0",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
  };
}

function setup(tabs: SessionSummary[], active = tabs[0], options: Partial<Parameters<typeof useWorkspaceConnections>[0]> = {}) {
  const initial: Parameters<typeof useWorkspaceConnections>[0] = {
    ready: true,
    closing: false,
    tabs,
    attached_tabs: [],
    startupStatus: () => "ready",
    restoreTab: vi.fn(),
    active_tab_key: active ? sessionKey(active) : null,
    activateTab: vi.fn(async () => undefined),
    refreshHost: vi.fn(async () => undefined),
    ...options,
  };
  const hook = renderHook(useWorkspaceConnections, {
    initialProps: initial,
    wrapper: StrictMode,
  });
  return { ...hook, initial };
}

function pending() {
  let resolve!: () => void;
  const promise = new Promise<void>((complete) => {
    resolve = complete;
  });
  return { resolve, promise };
}

afterEach(cleanup);

describe("workspace connection policy", () => {
  it("waits for hydration and attempts local restoration only once", () => {
    const tab = session(local, "local");
    const { initial, rerender } = setup([tab], tab, {
      ready: false,
      attached_tabs: [{ ...sessionReference(tab), resize_with_window: false }],
    });
    expect(initial.restoreTab).not.toHaveBeenCalled();
    rerender({ ...initial, ready: true });
    expect(initial.restoreTab).toHaveBeenCalledExactlyOnceWith(tab, false, true);
    rerender({
      ...initial,
      ready: true,
      tabs: [{ ...tab, status: "missing" }],
    });
    rerender({ ...initial, ready: true, tabs: [] });
    expect(initial.restoreTab).toHaveBeenCalledOnce();
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });

  it("restores a delayed attachment in the background after a selection change", () => {
    const tab = session(remote, "same");
    const next = session(local, "same");
    const { initial, rerender } = setup([tab, next], tab, {
      attached_tabs: [{ ...sessionReference(tab), resize_with_window: true }],
      startupStatus: () => "pending",
    });
    expect(initial.restoreTab).not.toHaveBeenCalled();
    const ready = { ...initial, active_tab_key: sessionKey(next), startupStatus: () => "ready" as const };
    rerender(ready);
    rerender({ ...ready, attached_tabs: [...initial.attached_tabs, { ...sessionReference(next), resize_with_window: false }] });
    expect(initial.restoreTab).toHaveBeenCalledExactlyOnceWith(tab, true, false);
    expect(initial.activateTab).not.toHaveBeenCalled();
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });

  it.each(["identity", "node", "endpoint", "method"])(
    "discards a delayed startup attachment if its %s changed during discovery", (change) => {
      const original: SshConnectionTarget = {
        kind: "ssh", host_id: "remote", destination: "remote", unavailable: "Checking",
        method_id: "unavailable", tailscale_node_id: "node",
        remote_info: { remote_id: "original", agent_version: "1" },
      };
      const expected = { ...original, method_id: "tailscale", unavailable: undefined, hostname: "remote.test" };
      const changed = change === "identity" ? { ...expected, remote_info: { remote_id: "other", agent_version: "1" } }
        : change === "node" ? { ...expected, tailscale_node_id: "other" }
        : change === "endpoint" ? { ...expected, hostname: "other.test" }
        : { ...expected, method_id: "other" };
      const tab = session(original, "shell");
      const { initial, rerender } = setup([tab], tab, {
        attached_tabs: [{ ...sessionReference(tab), resize_with_window: false }],
        startupRoutes: new Map([[original, null]]),
        startupStatus: vi.fn(() => "ready" as const),
      });
      const ready = { ...initial, startupRoutes: new Map([[original, expected]]) };
      rerender({ ...ready, tabs: [session(changed, "shell")] });
      rerender({ ...ready, tabs: [session(expected, "shell")] });
      expect(initial.startupStatus).not.toHaveBeenCalled();
      expect(initial.restoreTab).not.toHaveBeenCalled();
    },
  );

  it.each(["closed", "detached", "missing", "exited", "edited", "paused", "offline"])(
    "drops the pending startup request when the tab is %s", (change) => {
      const tab = session(remote, "remote");
      const { initial, rerender } = setup([tab], tab, {
        attached_tabs: [{ ...sessionReference(tab), resize_with_window: false }],
        startupStatus: () => "pending",
      });
      rerender({
        ...initial,
        tabs: change === "closed" ? []
          : change === "edited" ? [session({ ...remote, kind: "ssh", destination: "changed" }, "remote")]
          : change === "missing" || change === "exited" ? [{ ...tab, status: change }] : [tab],
        attached_tabs: change === "detached" ? [] : initial.attached_tabs,
        canConnect: () => change !== "paused",
        startupStatus: () => change === "offline" ? "offline" : "ready",
      });
      rerender({ ...initial, startupStatus: () => "ready" });
      expect(initial.restoreTab).not.toHaveBeenCalled();
      expect(initial.activateTab).not.toHaveBeenCalled();
    },
  );

  it("leaves an explicitly detached local selection offline", () => {
    const { initial } = setup([session(local, "detached")]);
    expect(initial.restoreTab).not.toHaveBeenCalled();
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });

  it("does not select a background local tab when the restored selection is remote", () => {
    const { initial } = setup([
      session(remote, "active"),
      session(local, "local"),
    ]);
    expect(initial.activateTab).not.toHaveBeenCalled();
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });

  it("does not create or attach anything in an empty workspace", () => {
    const { initial } = setup([]);
    expect(initial.activateTab).not.toHaveBeenCalled();
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });

  it("prefers the selected tab on the connected host after inspecting that host", async () => {
    const first = session(remote, "first");
    const selected = session(remote, "selected");
    const { result, initial } = setup([first, selected], selected);
    vi.mocked(initial.refreshHost).mockImplementationOnce(async (target) => {
      expect(target).toEqual(remote);
      expect(initial.activateTab).not.toHaveBeenCalled();
    });
    await act(async () => result.current(remote));
    expect(initial.activateTab).toHaveBeenCalledExactlyOnceWith(selected);
    expect(initial.refreshHost).toHaveBeenCalledExactlyOnceWith(remote);
  });

  it("does not substitute a sibling tab if the requested session closed before verification", async () => {
    const requested = session(remote, "closed");
    const { result, initial } = setup([session(remote, "sibling")]);
    await act(async () => result.current(remote, sessionKey(requested)));
    expect(initial.refreshHost).toHaveBeenCalledExactlyOnceWith(remote);
    expect(initial.activateTab).not.toHaveBeenCalled();
  });

  it("resumes the first open tab of the connected host when another host was selected", async () => {
    const active = session(other, "same-id");
    const first = session(remote, "same-id");
    const { result, initial } = setup([
      active,
      first,
      session(remote, "second"),
    ]);
    await act(async () => result.current(remote));
    expect(initial.activateTab).toHaveBeenCalledExactlyOnceWith(first);
  });

  it("does not reopen detached sessions or switch to a different host's tab", async () => {
    const { result, initial } = setup([session(other, "other")]);
    await act(async () => result.current(remote));
    expect(initial.refreshHost).toHaveBeenCalledExactlyOnceWith(remote);
    expect(initial.activateTab).not.toHaveBeenCalled();
  });

  it.each(["selection", "closed_tab", "closing_window", "unmount"])(
    "ignores late inspection after %s changes the connection intent",
    async (change) => {
      const selected = session(remote, "selected");
      const otherTab = session(other, "other");
      const { result, initial, rerender, unmount } = setup([
        selected,
        otherTab,
      ]);
      const inspection = pending();
      vi.mocked(initial.refreshHost).mockReturnValueOnce(inspection.promise);
      let connection!: Promise<void>;
      act(() => {
        connection = result.current(remote);
      });
      if (change === "unmount") unmount();
      else
        rerender({
          ...initial,
          active_tab_key:
            change === "selection"
              ? sessionKey(otherTab)
              : initial.active_tab_key,
          tabs: change === "closed_tab" ? [otherTab] : initial.tabs,
          closing: change === "closing_window",
        });
      await act(async () => {
        inspection.resolve();
        await connection;
      });
      expect(initial.activateTab).not.toHaveBeenCalled();
    },
  );

  it("uses updated tab metadata after inspection", async () => {
    const selected = session(remote, "selected");
    const { result, initial, rerender } = setup([selected]);
    const inspection = pending();
    vi.mocked(initial.refreshHost).mockReturnValueOnce(inspection.promise);
    let connection!: Promise<void>;
    act(() => {
      connection = result.current(remote);
    });
    const updated: SessionSummary = {
      ...selected,
      status: "running",
      next_sequence: "15",
    };
    rerender({ ...initial, tabs: [updated] });
    await act(async () => {
      inspection.resolve();
      await connection;
    });
    expect(initial.activateTab).toHaveBeenCalledExactlyOnceWith(updated);
  });

  it("does not resume an older host connection after a newer one completes", async () => {
    const selected = session(remote, "selected");
    const otherTab = session(other, "other");
    const { result, initial } = setup([selected, otherTab]);
    const inspection = pending();
    vi.mocked(initial.refreshHost).mockReturnValueOnce(inspection.promise);
    let older!: Promise<void>;
    act(() => {
      older = result.current(remote);
    });
    await act(async () => result.current(other));
    await act(async () => {
      inspection.resolve();
      await older;
    });
    expect(initial.activateTab).toHaveBeenCalledExactlyOnceWith(otherTab);
  });

  it("does not attach after the host is manually disconnected during inspection", async () => {
    const { result, initial, rerender } = setup([session(remote, "selected")]);
    let paused = false;
    rerender({ ...initial, canConnect: () => !paused });
    const inspection = pending();
    vi.mocked(initial.refreshHost).mockReturnValueOnce(inspection.promise);
    let connection!: Promise<void>;
    act(() => { connection = result.current(remote); });
    paused = true;
    await act(async () => { inspection.resolve(); await connection; });
    expect(initial.activateTab).not.toHaveBeenCalled();
    vi.mocked(initial.refreshHost).mockClear();
    await act(async () => result.current(remote));
    expect(initial.refreshHost).not.toHaveBeenCalled();
  });
});
