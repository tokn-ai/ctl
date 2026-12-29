// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { configurePortForward, listPortForwards, listRemoteListeners } from "../../lib/tauri";
import type { PortForwardStatus, SshConnectionTarget, WorkspacePortForward } from "../../lib/types";
import { emptyWorkspaceView } from "../workspace/workspaceModel";
import { LOCAL_TARGET, LOCAL_WSL_TARGET } from "../targets/targets";
import { usePortControls } from "./usePortControls";
import { usePortForwarding } from "./usePortForwarding";
import { usePortInspection } from "./usePortInspection";

vi.mock("../../lib/tauri", () => ({
  configurePortForward: vi.fn(), listPortForwards: vi.fn(), listRemoteListeners: vi.fn(),
}));

const target: SshConnectionTarget = { kind: "ssh", host_id: "dev", destination: "dev" };
const rule: WorkspacePortForward = {
  forward_id: "web", host_id: "dev", enabled: true, name: "Web", local_port: 8080,
  bind_address: "127.0.0.1", remote_host: "localhost", remote_port: 80,
};
const active: PortForwardStatus = { forward: rule, state: "active", message: null };

function fixture(scope: string | null = "sample", saved = rule) {
  const view = { ...emptyWorkspaceView(), targets: [target], port_forwards: [saved] };
  const workspace = {
    ...view, viewRef: { current: view }, ready: true, closing: false, isClosing: () => false,
    refreshHostDiscovery: vi.fn(async () => {}),
  };
  return renderHook(({ visible, connected, current }) => {
    const controller = usePortForwarding(true, [target], [current], vi.fn(), undefined, undefined, scope);
    const inspection = usePortInspection({ ...workspace, port_forwards: [current] }, controller, [target], () => connected, visible);
    return { controller, ...inspection };
  }, { initialProps: { visible: true, connected: true, current: saved } });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(configurePortForward).mockReset().mockResolvedValue(active);
  vi.mocked(listPortForwards).mockReset().mockResolvedValue([active]);
  vi.mocked(listRemoteListeners).mockReset().mockResolvedValue({ listeners: [{ bind_address: "::1", port: 80 }], warnings: [] });
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.useRealTimers();
});

describe("Port inspection", () => {
  it("restores, refreshes and controls WSL rules without SSH verification or listener discovery", async () => {
    const saved = { ...rule, host_id: "local-wsl" };
    const targets = [LOCAL_TARGET, LOCAL_WSL_TARGET];
    const view = { ...emptyWorkspaceView(), targets, port_forwards: [saved] };
    const workspace = {
      ...view, viewRef: { current: view }, ready: true, closing: false, isClosing: () => false,
      refreshHostDiscovery: vi.fn(), replaceView: vi.fn(),
    };
    const prepare = vi.fn();
    const connected = vi.fn();
    vi.mocked(listPortForwards).mockResolvedValue([{ ...active, forward: saved }]);
    vi.mocked(configurePortForward).mockResolvedValue({ ...active, forward: saved });
    const { result } = renderHook(() => {
      const controller = usePortForwarding(true, targets, [saved], vi.fn());
      return usePortControls(workspace, controller, prepare, connected, true);
    });
    await act(async () => {});
    expect(result.current.targets).toEqual([LOCAL_WSL_TARGET]);
    expect(configurePortForward).toHaveBeenCalledExactlyOnceWith(LOCAL_WSL_TARGET, saved, true);
    await act(async () => result.current.refreshHost(LOCAL_WSL_TARGET));
    expect(listPortForwards).toHaveBeenCalledWith(LOCAL_WSL_TARGET);
    expect(result.current.controller.statuses.get("web")?.state).toBe("active");
    await act(async () => { await result.current.change(LOCAL_WSL_TARGET, saved, true); });
    expect(configurePortForward).toHaveBeenCalledTimes(2);
    expect(prepare).not.toHaveBeenCalled();
    expect(connected).not.toHaveBeenCalled();
    expect(listRemoteListeners).not.toHaveBeenCalled();
    expect(workspace.refreshHostDiscovery).not.toHaveBeenCalled();
  });

  it("refreshes use while visible and recovers a failed local read without repeating remote discovery", async () => {
    const { result, rerender } = fixture();
    await act(async () => {});
    expect(result.current.lastUsedAt(rule)).toBeUndefined();
    expect(result.current.listenerFor(rule).state).toBe("listening");
    vi.mocked(listPortForwards).mockRejectedValueOnce(new Error("Unavailable"))
      .mockResolvedValue([{ ...active, last_used_at_ms: 1234 }]);
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(result.current.controller.hostErrors.has("dev")).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(result.current.controller.hostErrors.size).toBe(0);
    expect(result.current.lastUsedAt(rule)).toBe(1234);
    expect(listRemoteListeners).toHaveBeenCalledOnce();
    rerender({ visible: false, connected: true, current: rule });
    await act(async () => vi.advanceTimersByTimeAsync(60 * 60_000));
    expect(listRemoteListeners).toHaveBeenCalledTimes(2);
    expect(listPortForwards).toHaveBeenCalledTimes(3);
    expect(configurePortForward).toHaveBeenCalledOnce();
  });

  it("keeps the switch and last use independent of the remote service disappearing and returning", async () => {
    vi.mocked(listPortForwards).mockResolvedValue([{ ...active, last_used_at_ms: 1111 }]);
    const { result } = fixture();
    await act(async () => {});
    vi.mocked(listRemoteListeners).mockResolvedValueOnce({ listeners: [], warnings: [] });
    await act(async () => result.current.refreshHost(target));
    expect(result.current.listenerFor(rule).state).toBe("not_listed");
    expect(result.current.controller.statuses.get("web")?.state).toBe("active");
    await act(async () => result.current.refreshHost(target));
    expect(result.current.listenerFor(rule).state).toBe("listening");
    expect(result.current.lastUsedAt(rule)).toBe(1111);
    expect(configurePortForward).toHaveBeenCalledOnce();
    await act(async () => result.current.controller.pauseHost("dev"));
    expect(result.current.listenerFor(rule).state).toBe("unknown");
    await act(async () => vi.advanceTimersByTimeAsync(2 * 60 * 60_000));
    expect(listRemoteListeners).toHaveBeenCalledTimes(3);
    expect(listPortForwards).toHaveBeenCalledTimes(3);
  });

  it("retains the final use on stop across restart and rename, clears it for a new endpoint", async () => {
    const { result, unmount } = fixture();
    await act(async () => {});
    vi.mocked(configurePortForward).mockResolvedValueOnce({
      ...active, state: "waiting_for_authentication", last_used_at_ms: 500,
    });
    await act(async () => result.current.controller.setEnabled(target, rule, false));
    expect(result.current.lastUsedAt(rule)).toBe(500);
    unmount();
    vi.mocked(listPortForwards).mockResolvedValue([]);
    const disabled = { ...rule, enabled: false, name: "Renamed" };
    const isolated = fixture(null, disabled);
    await act(async () => {});
    expect(isolated.result.current.lastUsedAt(disabled)).toBeUndefined();
    isolated.unmount();
    const next = fixture("sample", disabled);
    await act(async () => {});
    expect(next.result.current.lastUsedAt(disabled)).toBe(500);
    const edited = { ...disabled, remote_port: 3000 };
    next.rerender({ visible: true, connected: true, current: edited });
    expect(next.result.current.lastUsedAt(edited)).toBeUndefined();
    expect(localStorage.length).toBe(0);
  });

  it("handles CLI usage, stale saved times and legacy omissions without storing CLI metadata", async () => {
    const cli = { ...rule, forward_id: "temporary" };
    vi.mocked(listPortForwards).mockResolvedValue([
      { ...active, last_used_at_ms: 555 }, { ...active, forward: cli, last_used_at_ms: 888 },
    ]);
    const { result } = fixture();
    await act(async () => {});
    expect(result.current.lastUsedAt(cli)).toBe(888);
    expect(localStorage.getItem("ctmux.desktop.port_last_use.sample")).toBe('{"web":555}');
    vi.mocked(listPortForwards).mockResolvedValueOnce([{ ...active, last_used_at_ms: 200 }]).mockResolvedValue([active]);
    await act(async () => result.current.refreshHost(target));
    expect(result.current.lastUsedAt(rule)).toBe(555);
    await act(async () => result.current.refreshHost(target));
    expect(result.current.lastUsedAt(rule)).toBe(555);
  });
});
