// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { listRemoteListeners } from "../../lib/tauri";
import type { SshConnectionTarget, TcpListenerCatalog, WorkspacePortForward } from "../../lib/types";
import { useRemoteListeners } from "./useRemoteListeners";

vi.mock("../../lib/tauri", () => ({ listRemoteListeners: vi.fn() }));

const host: SshConnectionTarget = { kind: "ssh", host_id: "one", destination: "one.example" };
const other = { ...host, host_id: "two", destination: "two.example" };
const rule: WorkspacePortForward = {
  forward_id: "web", host_id: "one", name: "Web", enabled: true,
  bind_address: "127.0.0.1", local_port: 8080, remote_host: "localhost", remote_port: 80,
};
const listed = { listeners: [{ bind_address: "::1", port: 80 }], warnings: [] };
const empty = { listeners: [], warnings: [] };
const hour = 60 * 60 * 1_000;

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(listRemoteListeners).mockReset().mockResolvedValue(listed);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("passive listener refresh", () => {
  it("shares the hourly list across rows and preserves the schedule through effect replay and rerenders", async () => {
    const { result, rerender, unmount } = renderHook(() => useRemoteListeners([{ ...host }, host]), { wrapper: StrictMode });
    await act(async () => {});
    expect(listRemoteListeners).toHaveBeenCalledExactlyOnceWith(host, true);
    expect(result.current.listenerFor(rule)).toEqual({ state: "listening", checked_at_ms: Date.now() });
    expect(result.current.listenerFor({ ...rule, remote_port: 443 }).state).toBe("not_listed");
    await act(async () => vi.advanceTimersByTimeAsync(hour - 1));
    rerender();
    expect(listRemoteListeners).toHaveBeenCalledOnce();
    vi.mocked(listRemoteListeners).mockResolvedValueOnce(empty);
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(result.current.listenerFor(rule)).toEqual({ state: "not_listed", checked_at_ms: Date.now() });
    await act(async () => vi.advanceTimersByTimeAsync(hour));
    expect(result.current.listenerFor(rule).state).toBe("listening");
    expect(listRemoteListeners).toHaveBeenCalledTimes(3);
    unmount();
    await vi.advanceTimersByTimeAsync(hour);
    expect(listRemoteListeners).toHaveBeenCalledTimes(3);
  });

  it("deduplicates explicit refresh, limits it to the selected host and keeps failed reads unknown", async () => {
    const { result } = renderHook(() => useRemoteListeners([host, other]));
    await act(async () => vi.advanceTimersByTimeAsync(hour - 1));
    vi.mocked(listRemoteListeners).mockClear().mockRejectedValueOnce(new Error("Disconnected"));
    await act(async () => Promise.all([result.current.refreshListeners(host), result.current.refreshListeners(host)]));
    expect(listRemoteListeners).toHaveBeenCalledExactlyOnceWith(host, true);
    expect(result.current.listenerFor(rule)).toEqual({ state: "unknown" });
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(listRemoteListeners).toHaveBeenCalledTimes(2);
    expect(listRemoteListeners).toHaveBeenLastCalledWith(other, true);
    await act(async () => result.current.refreshListeners());
    expect(listRemoteListeners).toHaveBeenCalledTimes(4);
    expect(result.current.listenerFor(rule).state).toBe("listening");
  });

  it("does not query unavailable, unsupported or disconnected hosts, even on manual refresh", async () => {
    const { result, rerender } = renderHook(useRemoteListeners, { initialProps: [host] as SshConnectionTarget[] });
    await act(async () => {});
    rerender([{ ...host, unavailable: "Missing" }, { ...other, remote_platform: "windows" }]);
    expect(result.current.listenerFor(rule).state).toBe("unknown");
    await act(async () => result.current.refreshListeners());
    rerender([]);
    await act(async () => result.current.refreshListeners(host));
    await act(async () => vi.advanceTimersByTimeAsync(hour));
    expect(listRemoteListeners).toHaveBeenCalledOnce();
  });

  it.each([
    { ...host, destination: "changed.example" },
    { ...host, remote_info: { remote_id: "changed", agent_version: "1" } },
    { ...host, tailscale_node_id: "changed" },
  ])("rejects a late result for a changed SSH route or identity", async (replacement) => {
    const { result, rerender } = renderHook(useRemoteListeners, { initialProps: [host] });
    await act(async () => {});
    let finish!: (result: TcpListenerCatalog) => void;
    const pending = new Promise<TcpListenerCatalog>((resolve) => { finish = resolve; });
    vi.mocked(listRemoteListeners).mockReturnValueOnce(pending).mockResolvedValueOnce(empty);
    await act(async () => { void result.current.refreshListeners(host); });
    rerender([replacement]);
    expect(result.current.listenerFor(rule).state).toBe("unknown");
    await act(async () => {});
    expect(listRemoteListeners).toHaveBeenLastCalledWith(replacement, true);
    expect(result.current.listenerFor(rule).state).toBe("not_listed");
    await act(async () => finish(listed));
    expect(result.current.listenerFor(rule).state).toBe("not_listed");
    await act(async () => vi.advanceTimersByTimeAsync(hour));
    expect(listRemoteListeners).toHaveBeenCalledTimes(4);
  });
});
