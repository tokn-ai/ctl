// @vitest-environment jsdom
import { message } from "../i18n/messages";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PortForwardStatus,
  SshConnectionTarget,
  WorkspacePortForward,
} from "../../lib/types";
import { configurePortForward, listPortForwards } from "../../lib/tauri";
import { usePortForwarding } from "./usePortForwarding";
import type { PropsWithChildren } from "react";
import { NotificationProvider } from "../notifications/NotificationContext";
import { NotificationStore } from "../notifications/NotificationStore";

vi.mock("../../lib/tauri", () => ({
  configurePortForward: vi.fn(),
  listPortForwards: vi.fn(),
}));

const target: SshConnectionTarget = {
  kind: "ssh",
  host_id: "remote",
  destination: "example",
};
const forward: WorkspacePortForward = {
  forward_id: "database",
  host_id: "remote",
  name: "Database",
  bind_address: "127.0.0.1",
  local_port: 5432,
  remote_host: "127.0.0.1",
  remote_port: 5432,
  enabled: true,
};
const active: PortForwardStatus = {
  forward,
  state: "active",
  message: null,
};
const stopped: PortForwardStatus = { ...active, state: "waiting_for_authentication" };

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(configurePortForward).mockImplementation(async (_target, forward, enabled) =>
    ({ ...(enabled ? active : stopped), forward }));
  vi.mocked(listPortForwards).mockResolvedValue([active]);
});
afterEach(cleanup);

function notificationWrapper(store: NotificationStore) {
  return ({ children }: PropsWithChildren) => <NotificationProvider store={store}>{children}</NotificationProvider>;
}

describe("port-forward feedback ownership", () => {
  it.each(["paused", "removed", "changed identity"])(
    "drops a %s pending forward without starting a second restoration", async (change) => {
      const original: SshConnectionTarget = { ...target, unavailable: "Checking", tailscale_node_id: "node" };
      const expected = { ...target, tailscale_node_id: "node", hostname: "remote.test" };
      const routes = new Map<SshConnectionTarget, SshConnectionTarget | null>([[original, null]]);
      const update = vi.fn();
      const { result, rerender } = renderHook(({ current, rules, routes }) =>
        usePortForwarding(true, [current], rules, update, routes), {
        initialProps: { current: original, rules: [forward], routes },
      });
      await act(async () => result.current.refreshAll());
      if (change === "paused") {
        await act(async () => result.current.pauseHost("remote"));
        result.current.resumeHost("remote");
      }
      if (change === "removed") rerender({ current: original, rules: [], routes });
      const ready = new Map([[original, expected]]);
      const current = change === "changed identity"
        ? { ...expected, remote_info: { remote_id: "other", agent_version: "1" } } : expected;
      rerender({ current, rules: [forward], routes: ready });
      rerender({ current: expected, rules: [forward], routes: ready });
      await act(async () => {});
      expect(configurePortForward).not.toHaveBeenCalled();
      expect(listPortForwards).not.toHaveBeenCalled();
    },
  );

  it("routes a standalone operation to notifications and lets the dialog own inline failures", async () => {
    const store = new NotificationStore();
    vi.mocked(configurePortForward).mockRejectedValue(new Error("Forward unavailable"));
    const { result } = renderHook(() => usePortForwarding(false, [target], [forward], vi.fn()), { wrapper: notificationWrapper(store) });
    await act(async () => { await expect(result.current.setEnabled(target, forward, true)).rejects.toThrow("Forward unavailable"); });
    expect(store.snapshot().entries).toMatchObject([{ title: message("ports.start_failed"), occurrence_count: 1 }]);
    expect(result.current.hostErrors.size).toBe(0);
    store.clear();
    await act(async () => { await expect(result.current.setEnabled(target, forward, true, { feedback: "inline" })).rejects.toThrow("Forward unavailable"); });
    expect(store.snapshot().entries).toHaveLength(0);
    expect(result.current.hostErrors.size).toBe(0);
  });

  it("notifies one failed startup restore and keeps subsequent manual checks local", async () => {
    const store = new NotificationStore();
    vi.mocked(configurePortForward).mockRejectedValue(new Error("Unsupported forwarding"));
    vi.mocked(listPortForwards).mockResolvedValue([]);
    const { result } = renderHook(() => usePortForwarding(true, [target], [forward], vi.fn()), { wrapper: notificationWrapper(store) });
    await waitFor(() => expect(store.snapshot().entries).toHaveLength(1));
    expect(result.current.hostErrors.size).toBe(0);
    expect(result.current.statuses.get(forward.forward_id)?.message).toBe("Unsupported forwarding");
    await act(async () => { await result.current.refreshAll(); await result.current.refreshHost(target); });
    expect(configurePortForward).toHaveBeenCalledOnce();
    expect(store.snapshot().entries).toMatchObject([{ title: message("ports.restore_failed"), occurrence_count: 1 }]);
    expect(result.current.statuses.has(forward.forward_id)).toBe(false);
  });

  it("reports a daemon-confirmed restore error while preserving its row state", async () => {
    const store = new NotificationStore();
    const failed: PortForwardStatus = { ...active, state: "error", message: "Port already used" };
    vi.mocked(configurePortForward).mockResolvedValue(failed);
    vi.mocked(listPortForwards).mockResolvedValue([failed]);
    const { result } = renderHook(() => usePortForwarding(true, [target], [forward], vi.fn()), { wrapper: notificationWrapper(store) });
    await waitFor(() => expect(store.snapshot().entries).toHaveLength(1));
    expect(result.current.statuses.get(forward.forward_id)?.state).toBe("error");
    expect(result.current.hostErrors.size).toBe(0);
  });
});

describe("port forwarding controller", () => {
  it("observes one host or all hosts without changing enabled rules and restores them only on request", async () => {
    const other = { ...target, host_id: "other", destination: "other.example" };
    const disabled = { ...forward, host_id: "other", forward_id: "other-rule", enabled: false };
    const update = vi.fn();
    vi.mocked(listPortForwards).mockResolvedValue([]);
    const { result } = renderHook(() => usePortForwarding(false, [target, other], [forward, disabled], update));
    expect(result.current.checkedHosts.size).toBe(0);
    await act(async () => result.current.refreshHost(target));
    expect(listPortForwards).toHaveBeenCalledExactlyOnceWith(target);
    expect(result.current.checkedHosts).toEqual(new Set(["remote"]));
    expect(result.current.statuses.size).toBe(0);
    await act(async () => result.current.refreshAll());
    expect(result.current.checkedHosts).toEqual(new Set(["remote", "other"]));
    expect(configurePortForward).not.toHaveBeenCalled();
    await act(async () => result.current.restoreAll());
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(target, forward, true);
    expect(update).not.toHaveBeenCalled();
  });

  it("selects a verified route without enabling other forwards and scopes observations to that route", async () => {
    const verified = { ...target, remote_info: { remote_id: "same", agent_version: "1" } };
    const { result, rerender } = renderHook(({ current }) =>
      usePortForwarding(false, [current], [forward], vi.fn()), { initialProps: { current: target } });
    await act(async () => result.current.selectTarget(verified));
    await act(async () => result.current.refreshHost(target));
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(vi.mocked(listPortForwards).mock.calls).toEqual([[verified], [verified]]);
    expect(result.current.statuses.get("database")?.state).toBe("active");
    rerender({ current: { ...verified, remote_info: { remote_id: "other", agent_version: "1" } } });
    expect(result.current.checkedHosts.size).toBe(0);
    expect(result.current.statuses.size).toBe(0);
  });

  it("keeps a failed host check distinct from a checked host with no records", async () => {
    const { result } = renderHook(() => usePortForwarding(false, [target], [forward], vi.fn()));
    await act(async () => result.current.refreshHost(target));
    expect(result.current.checkedHosts.has("remote")).toBe(true);
    vi.mocked(listPortForwards).mockRejectedValueOnce(new Error("Helper unavailable")).mockResolvedValue([]);
    await act(async () => result.current.refreshHost(target));
    expect(result.current.hostErrors.get("remote")).toBe("Helper unavailable");
    expect(result.current.checkedHosts.has("remote")).toBe(false);
    expect(result.current.statuses.size).toBe(0);
    await act(async () => result.current.refreshHost(target));
    expect(result.current.hostErrors.size).toBe(0);
    expect(result.current.checkedHosts.has("remote")).toBe(true);
    expect(result.current.statuses.size).toBe(0);
    expect(configurePortForward).not.toHaveBeenCalled();
  });

  it("restores subsequent rules when one configure rejects and keeps row errors separate from host failures", async () => {
    const other = { ...forward, forward_id: "other-rule", local_port: 7777, name: "API" };
    const store = new NotificationStore();
    vi.mocked(configurePortForward).mockRejectedValueOnce(new Error("Invalid port"));
    vi.mocked(listPortForwards).mockResolvedValue([{ ...active, forward: other }]);
    const { result } = renderHook(() => usePortForwarding(true, [target], [forward, other], vi.fn()),
      { wrapper: notificationWrapper(store) });
    await waitFor(() => expect(result.current.checkedHosts.has("remote")).toBe(true));
    expect(vi.mocked(configurePortForward).mock.calls).toEqual([[target, forward, true], [target, other, true]]);
    expect(result.current.statuses.get("database")).toMatchObject({ state: "error", message: "Invalid port" });
    expect(result.current.statuses.get("other-rule")?.state).toBe("active");
    expect(result.current.hostErrors.size).toBe(0);
    expect(store.snapshot().entries).toHaveLength(1);
  });

  it.each(["error", "waiting_for_authentication"] as const)(
    "keeps a just-created %s rule enabled until stop, with retry independent of saved state", async (state) => {
      const saved = { ...forward, enabled: false };
      vi.mocked(configurePortForward).mockResolvedValueOnce({ ...active, state, message: "Unavailable" });
      const workspace = { current: { port_forwards: [] as WorkspacePortForward[] } };
      const { result, rerender } = renderHook(() => usePortForwarding(false, [target], workspace.current.port_forwards,
        (update) => { workspace.current.port_forwards = update(workspace.current.port_forwards); }, undefined, workspace));
      await act(async () => {
        workspace.current.port_forwards = [saved];
        await result.current.setEnabled(target, saved, true);
      });
      rerender();
      expect(workspace.current.port_forwards).toEqual([forward]);
      expect(result.current.statuses.get("database")?.state).toBe(state);
      await act(async () => result.current.setEnabled(target, forward, true));
      expect(result.current.statuses.get("database")?.state).toBe("active");
      await act(async () => result.current.setEnabled(target, forward, false));
      expect(workspace.current.port_forwards).toEqual([saved]);
      expect(result.current.statuses.size).toBe(0);
    },
  );

  it.each([active, { ...active, state: "error" as const, message: "Stop failed" }, { ...stopped, message: "Still waiting" }])(
    "refuses to forget a rule when stop returns $state with $message", async (status) => {
      const update = vi.fn();
      const { result } = renderHook(() => usePortForwarding(false, [target], [forward], update));
      await act(async () => result.current.refreshAll());
      vi.mocked(configurePortForward).mockResolvedValueOnce(status);
      await act(async () => { await expect(result.current.setEnabled(target, forward, false)).rejects.toThrow(); });
      expect(result.current.statuses.get("database")?.state).toBe("active");
      expect(update).not.toHaveBeenCalled();
      expect(result.current.pending.size).toBe(0);
    },
  );

  it("rejects overlapping changes to the same ID and protects a replacement rule from a late stop", async () => {
    const disabling = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(disabling.promise);
    const update = vi.fn();
    const { result, rerender } = renderHook(({ current }) =>
      usePortForwarding(false, [target], [current], update), { initialProps: { current: forward } });
    let stop!: Promise<void>;
    act(() => { stop = result.current.setEnabled(target, forward, false); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    expect(result.current.pending.get("database")).toBe("stop");
    await act(async () => { await expect(result.current.setEnabled(target, forward, true)).rejects.toThrow(); });
    expect(result.current.pending.get("database")).toBe("stop");
    rerender({ current: { ...forward, local_port: 9876 } });
    await act(async () => {
      disabling.resolve(stopped);
      await expect(stop).rejects.toThrow();
    });
    expect(update).not.toHaveBeenCalled();
    expect(configurePortForward).toHaveBeenCalledOnce();
    expect(result.current.pending.size).toBe(0);
  });

  it("rejects a queued stop when a disconnect invalidates the request before dispatch", async () => {
    const listing = deferred<PortForwardStatus[]>();
    vi.mocked(listPortForwards).mockReturnValueOnce(listing.promise);
    const update = vi.fn();
    const { result } = renderHook(() => usePortForwarding(false, [target], [forward], update));
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refreshHost(target); });
    await waitFor(() => expect(listPortForwards).toHaveBeenCalledOnce());
    await act(async () => {
      const stop = result.current.setEnabled(target, forward, false);
      const pausing = result.current.pauseHost("remote");
      listing.resolve([active]);
      await Promise.all([expect(stop).rejects.toThrow(), pausing, refresh]);
    });
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(update).not.toHaveBeenCalled();
    expect(result.current.pending.size).toBe(0);
  });

  it("does not restart a stopped listener when restoration was queued behind stop", async () => {
    const workspace = { current: { port_forwards: [forward] } };
    vi.mocked(listPortForwards).mockResolvedValue([]);
    const { result } = renderHook(() => usePortForwarding(false, [target], [forward],
      (update) => { workspace.current.port_forwards = update(workspace.current.port_forwards); }, undefined, workspace));
    await act(async () => {
      const stop = result.current.setEnabled(target, forward, false);
      const restore = result.current.restoreAll();
      await Promise.all([stop, restore]);
    });
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(target, forward, false);
    expect(workspace.current.port_forwards[0].enabled).toBe(false);
    expect(result.current.statuses.size).toBe(0);
  });

  it("forgets the previous route and its CLI rows when a host ID returns", async () => {
    const { result, rerender } = renderHook(({ targets }) => usePortForwarding(false, targets, [], vi.fn()),
      { initialProps: { targets: [target] } });
    await act(async () => result.current.refreshAll());
    const row = result.current.runtime_forwards[0];
    rerender({ targets: [] });
    const next = { ...target, destination: "other.example" };
    rerender({ targets: [next] });
    expect(result.current.runtime_forwards).toEqual([]);
    expect(result.current.checkedHosts.size).toBe(0);
    await act(async () => { await expect(result.current.setEnabled(target, row, false)).rejects.toThrow(); });
    expect(configurePortForward).not.toHaveBeenCalled();
    await act(async () => result.current.refreshAll());
    expect(listPortForwards).toHaveBeenLastCalledWith(next);
  });

  it("discovers CLI forwards on refresh without saving or recreating them", async () => {
    const update = vi.fn();
    const { result } = renderHook(() => usePortForwarding(true, [target], [], update));
    await waitFor(() => expect(result.current.refreshing).toBe(false));
    expect(listPortForwards).not.toHaveBeenCalled();

    await act(async () => result.current.refreshAll());
    expect(result.current.runtime_forwards).toEqual([
      { ...forward, name: "CLI · 5432" },
    ]);
    expect(result.current.statuses.get("database")?.state).toBe("active");
    expect(update).not.toHaveBeenCalled();
    expect(configurePortForward).not.toHaveBeenCalled();

    vi.mocked(listPortForwards).mockResolvedValue([]);
    await act(async () => result.current.refreshAll());
    expect(result.current.runtime_forwards).toEqual([]);
    expect(result.current.statuses.has("database")).toBe(false);
    expect(configurePortForward).not.toHaveBeenCalled();
  });

  it("can stop a CLI forward without adding it to workspace persistence", async () => {
    const update = vi.fn();
    const { result } = renderHook(() => usePortForwarding(false, [target], [], update));
    await act(async () => result.current.refreshAll());
    const observed = result.current.runtime_forwards[0];
    await act(async () => result.current.setEnabled(target, observed, false));
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(target, observed, false);
    expect(result.current.runtime_forwards).toEqual([]);
    expect(result.current.statuses.has("database")).toBe(false);
    expect(update).not.toHaveBeenCalled();
  });

  it("restores enabled forwards and publishes their runtime status", async () => {
    const { result } = renderHook(() =>
      usePortForwarding(true, [target], [forward], vi.fn()),
    );

    await waitFor(() => expect(result.current.refreshing).toBe(false));
    await waitFor(() =>
      expect(result.current.statuses.get("database")?.state).toBe("active"),
    );
    expect(configurePortForward).toHaveBeenCalledWith(target, forward, true);
    expect(listPortForwards).toHaveBeenCalledWith(target);
    expect(result.current.lastRefreshedAt).not.toBeNull();
  });

  it("persists a successful state change without assigning a forward operation error to the host", async () => {
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward], update),
    );

    await act(async () => result.current.setEnabled(target, forward, false));
    expect(update).toHaveBeenCalledOnce();
    expect(update.mock.calls[0][0]([forward])[0].enabled).toBe(false);
    expect(result.current.statuses.has("database")).toBe(false);

    vi.mocked(configurePortForward).mockRejectedValueOnce(new Error("offline"));
    let failure: unknown;
    await act(async () => {
      try {
        await result.current.setEnabled(target, forward, true);
      } catch (error) {
        failure = error;
      }
    });
    expect(failure).toEqual(new Error("offline"));
    expect(result.current.hostErrors.has("remote")).toBe(false);
  });

  it("finishes an old in-flight configure before moving forwards, without continuing its stale batch", async () => {
    const oldConfigure = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(oldConfigure.promise);
    const alternate = { ...target, destination: "via-vpn", method_id: "vpn" };
    const other = { ...forward, forward_id: "web", local_port: 8080, remote_port: 80 };
    const statuses: PortForwardStatus[] = [active, { ...active, forward: other }];
    vi.mocked(listPortForwards).mockResolvedValue(statuses);
    const { result, rerender } = renderHook(({ current_target }) =>
      usePortForwarding(false, [current_target], [forward, other], vi.fn()),
    { initialProps: { current_target: target } });
    let oldRefresh!: Promise<void>;
    act(() => { oldRefresh = result.current.refreshTarget(target); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());

    rerender({ current_target: alternate });
    let newRefresh!: Promise<void>;
    act(() => { newRefresh = result.current.refreshTarget(alternate); });
    expect(configurePortForward).toHaveBeenCalledOnce();
    await act(async () => {
      oldConfigure.resolve(active);
      await Promise.all([oldRefresh, newRefresh]);
    });

    expect(vi.mocked(configurePortForward).mock.calls).toEqual([
      [target, forward, true],
      [target, forward, false],
      [alternate, forward, true],
      [alternate, other, true],
    ]);
    expect(listPortForwards).toHaveBeenCalledExactlyOnceWith(alternate);
    expect([...result.current.statuses.values()]).toEqual(statuses);
  });

  it.each(["success", "error"] as const)("suppresses a late old-method list %s after switching methods", async (outcome) => {
    const oldList = deferred<PortForwardStatus[]>();
    const newList = deferred<PortForwardStatus[]>();
    vi.mocked(listPortForwards)
      .mockReturnValueOnce(oldList.promise)
      .mockReturnValueOnce(newList.promise);
    const alternate = { ...target, destination: "via-vpn", method_id: "vpn" };
    const { result, rerender } = renderHook(({ current_target }) =>
      usePortForwarding(false, [current_target], [forward], vi.fn()),
    { initialProps: { current_target: target } });
    let oldRefresh!: Promise<void>;
    act(() => { oldRefresh = result.current.refreshTarget(target); });
    await waitFor(() => expect(listPortForwards).toHaveBeenCalledOnce());

    rerender({ current_target: alternate });
    let newRefresh!: Promise<void>;
    act(() => { newRefresh = result.current.refreshTarget(alternate); });
    await act(async () => {
      if (outcome === "error") oldList.reject(new Error("Old route unavailable"));
      else oldList.resolve([{ ...active, state: "waiting_for_authentication", message: "Old route" }]);
      await oldRefresh;
    });
    await waitFor(() => expect(listPortForwards).toHaveBeenCalledTimes(2));
    expect(result.current.statuses.size).toBe(0);
    expect(result.current.hostErrors.size).toBe(0);
    await act(async () => {
      newList.resolve([active]);
      await newRefresh;
    });
    expect(result.current.statuses.get(forward.forward_id)).toEqual(active);
    expect(result.current.hostErrors.size).toBe(0);
  });

  it("does not let an old-method enable persist or leave an active forward after a method switch", async () => {
    const oldConfigure = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(oldConfigure.promise);
    vi.mocked(listPortForwards).mockResolvedValue([]);
    const disabled = { ...forward, enabled: false };
    const alternate = { ...target, destination: "via-vpn", method_id: "vpn" };
    const update = vi.fn();
    const { result, rerender } = renderHook(({ current_target }) =>
      usePortForwarding(false, [current_target], [disabled], update),
    { initialProps: { current_target: target } });
    let enabling!: Promise<void>;
    act(() => { enabling = result.current.setEnabled(target, disabled, true); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    expect(result.current.busy.has(forward.forward_id)).toBe(true);
    expect(result.current.pending.get(forward.forward_id)).toBe("start");

    rerender({ current_target: alternate });
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refreshTarget(alternate); });
    await act(async () => {
      oldConfigure.resolve(active);
      await Promise.all([expect(enabling).rejects.toThrow(), refresh]);
    });

    expect(vi.mocked(configurePortForward).mock.calls).toEqual([
      [target, disabled, true],
      [target, disabled, false],
    ]);
    expect(listPortForwards).toHaveBeenCalledExactlyOnceWith(alternate);
    expect(update).not.toHaveBeenCalled();
    expect(result.current.statuses.size).toBe(0);
    expect(result.current.busy.size).toBe(0);
  });

  it("keeps distinct forward changes on the same method while serializing them", async () => {
    const firstConfigure = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(firstConfigure.promise);
    const other = { ...forward, forward_id: "web", local_port: 8080, remote_port: 80 };
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward, other], update));
    let first!: Promise<void>;
    let second!: Promise<void>;
    act(() => {
      first = result.current.setEnabled(target, forward, false);
      second = result.current.setEnabled(target, other, false);
    });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    await act(async () => {
      firstConfigure.resolve(stopped);
      await Promise.all([first, second]);
    });
    expect(vi.mocked(configurePortForward).mock.calls).toEqual([
      [target, forward, false], [target, other, false],
    ]);
    expect(update).toHaveBeenCalledTimes(2);
    expect(result.current.busy.size).toBe(0);
  });

  it("uses the selected method for a stale dialog toggle queued before the next render", async () => {
    const pendingList = deferred<PortForwardStatus[]>();
    vi.mocked(listPortForwards).mockReturnValueOnce(pendingList.promise);
    const alternate = { ...target, destination: "via-vpn", method_id: "vpn" };
    const disabled = { ...forward, enabled: false };
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [disabled], update));
    let refreshing!: Promise<void>;
    act(() => { refreshing = result.current.refreshTarget(alternate); });
    await waitFor(() => expect(listPortForwards).toHaveBeenCalledOnce());

    let enabling!: Promise<void>;
    act(() => { enabling = result.current.setEnabled(target, disabled, true); });
    expect(configurePortForward).not.toHaveBeenCalled();
    await act(async () => {
      pendingList.resolve([]);
      await Promise.all([refreshing, enabling]);
    });
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(alternate, disabled, true);
    expect(update).toHaveBeenCalledOnce();
    expect(update.mock.calls[0][0]([disabled])[0].enabled).toBe(true);
  });

  it("keeps a background refresh on the selected method while runtime props still show the previous one", async () => {
    const pendingConfigure = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(pendingConfigure.promise);
    const alternate = { ...target, destination: "via-vpn", method_id: "vpn" };
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward], vi.fn()));
    let selectedRefresh!: Promise<void>;
    act(() => { selectedRefresh = result.current.refreshTarget(alternate); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    let backgroundRefresh!: Promise<void>;
    act(() => { backgroundRefresh = result.current.refreshAll(); });
    await act(async () => {
      pendingConfigure.resolve(active);
      await Promise.all([selectedRefresh, backgroundRefresh]);
    });

    expect(vi.mocked(configurePortForward).mock.calls).toEqual([
      [alternate, forward, true],
    ]);
    expect(vi.mocked(listPortForwards).mock.calls).toEqual([[alternate]]);
    expect(result.current.statuses.get(forward.forward_id)).toEqual(active);
  });

  it("does not reconnect a removed host through a stale refresh or toggle", async () => {
    const { result, rerender } = renderHook(({ targets }) =>
      usePortForwarding(false, targets, [forward], vi.fn()),
    { initialProps: { targets: [target] } });
    rerender({ targets: [] });

    await act(async () => {
      await result.current.refreshTarget(target);
      await expect(result.current.setEnabled(target, forward, true))
        .rejects.toThrow("host is no longer in the workspace");
    });
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(listPortForwards).not.toHaveBeenCalled();
  });

  it("pauses active forwards without changing saved preferences and resumes them after connecting", async () => {
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward], update));
    await act(async () => result.current.refreshTarget(target));
    expect(result.current.statuses.get(forward.forward_id)?.state).toBe("active");

    await act(async () => result.current.pauseHost(target.host_id!));
    expect(result.current.statuses.get(forward.forward_id)).toMatchObject({
      state: "waiting_for_authentication",
      message: message("ports.paused"),
    });
    vi.mocked(configurePortForward).mockClear();
    vi.mocked(listPortForwards).mockClear();
    await act(async () => {
      await result.current.refreshAll();
      await result.current.refreshTarget(target);
    });
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(listPortForwards).not.toHaveBeenCalled();
    expect(update).not.toHaveBeenCalled();

    await act(async () => {
      result.current.resumeHost(target.host_id!);
      await result.current.refreshTarget(target);
    });
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(target, forward, true);
    expect(result.current.statuses.get(forward.forward_id)?.state).toBe("active");
    expect(update).not.toHaveBeenCalled();
  });

  it("does not restore a manually paused host when workspace startup finishes", async () => {
    const { result, rerender } = renderHook(({ ready }) =>
      usePortForwarding(ready, [target], [forward], vi.fn()),
    { initialProps: { ready: false } });
    await act(async () => result.current.pauseHost(target.host_id!));

    rerender({ ready: true });
    await waitFor(() => expect(result.current.refreshing).toBe(false));
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(listPortForwards).not.toHaveBeenCalled();
    expect(result.current.statuses.get(forward.forward_id)?.state).toBe("waiting_for_authentication");
  });

  it("invalidates pending enables and queued refreshes, waiting for cleanup before disconnect", async () => {
    const enabling = deferred<PortForwardStatus>();
    const cleanup = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward)
      .mockReturnValueOnce(enabling.promise)
      .mockReturnValueOnce(cleanup.promise);
    const disabled = { ...forward, enabled: false };
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [disabled], update));
    let enable!: Promise<void>;
    let refresh!: Promise<void>;
    act(() => {
      enable = result.current.setEnabled(target, disabled, true);
      refresh = result.current.refreshTarget(target);
    });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    const disconnected = vi.fn();
    let pause!: Promise<void>;
    act(() => { pause = result.current.pauseHost(target.host_id!).then(disconnected); });
    await act(async () => { enabling.resolve(active); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledTimes(2));
    expect(configurePortForward).toHaveBeenLastCalledWith(target, disabled, false);
    expect(disconnected).not.toHaveBeenCalled();

    await act(async () => {
      cleanup.resolve(stopped);
      await Promise.all([expect(enable).rejects.toThrow(), refresh, pause]);
    });
    expect(disconnected).toHaveBeenCalledOnce();
    expect(update).not.toHaveBeenCalled();
    expect(listPortForwards).not.toHaveBeenCalled();
    expect(result.current.busy.size).toBe(0);
    expect(result.current.statuses.size).toBe(0);
  });

  it("rejects enabling while paused but allows an explicit disable preference to be saved", async () => {
    const disabling = deferred<PortForwardStatus>();
    vi.mocked(configurePortForward).mockReturnValueOnce(disabling.promise);
    const update = vi.fn();
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward], update));
    await act(async () => result.current.pauseHost(target.host_id!));
    await act(async () => {
      await expect(result.current.setEnabled(target, forward, true))
        .rejects.toThrow("Connect this host before starting forwards.");
    });
    expect(configurePortForward).not.toHaveBeenCalled();
    expect(update).not.toHaveBeenCalled();

    let disable!: Promise<void>;
    act(() => { disable = result.current.setEnabled(target, forward, false); });
    await waitFor(() => expect(configurePortForward).toHaveBeenCalledOnce());
    let repeatedPause!: Promise<void>;
    act(() => { repeatedPause = result.current.pauseHost(target.host_id!); });
    await act(async () => {
      disabling.resolve(stopped);
      await Promise.all([disable, repeatedPause]);
    });
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(target, forward, false);
    expect(update).toHaveBeenCalledOnce();
    expect(update.mock.calls[0][0]([forward])[0].enabled).toBe(false);
  });

  it("discards a late active status response after the host is paused", async () => {
    const pendingList = deferred<PortForwardStatus[]>();
    vi.mocked(listPortForwards).mockReturnValueOnce(pendingList.promise);
    const { result } = renderHook(() =>
      usePortForwarding(false, [target], [forward], vi.fn()));
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refreshTarget(target); });
    await waitFor(() => expect(listPortForwards).toHaveBeenCalledOnce());
    let pause!: Promise<void>;
    act(() => { pause = result.current.pauseHost(target.host_id!); });
    await act(async () => {
      pendingList.resolve([active]);
      await Promise.all([refresh, pause]);
    });
    expect(result.current.statuses.get(forward.forward_id)?.state).toBe("waiting_for_authentication");
  });
});
