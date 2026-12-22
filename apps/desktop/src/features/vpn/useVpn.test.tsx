import { message } from "../i18n/messages";
// @vitest-environment jsdom
import { act, cleanup, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { VpnSidebar } from "../../components/vpn/VpnSidebar";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { VpnConnection, VpnConnectionInput, VpnConnectionsSnapshot, VpnSnapshot, VpnStatus } from "../../lib/types";
import { beginVpnEnrollment, cancelVpnEnrollment, connectVpn, deleteVpnConnection, loadVpnConnections, openVpnSignIn, saveVpnConnection, saveVpnEnrollment, stopVpn, vpnStatus } from "../../lib/tauri";
import { useVpn, VPN_STATUS_INTERVAL_MS } from "./useVpn";
import type { PropsWithChildren } from "react";
import { NotificationProvider } from "../notifications/NotificationContext";
import { NotificationStore } from "../notifications/NotificationStore";

const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, callback: () => void) => {
    events.set(name, callback);
    return () => events.delete(name);
  },
}));

vi.mock("../../lib/tauri", () => ({
  beginVpnEnrollment: vi.fn(), cancelVpnEnrollment: vi.fn(), vpnEnrollmentStatus: vi.fn(),
  connectVpn: vi.fn(), deleteVpnConnection: vi.fn(), loadVpnConnections: vi.fn(),
  openVpnSignIn: vi.fn(), saveVpnConnection: vi.fn(), saveVpnEnrollment: vi.fn(), stopVpn: vi.fn(), vpnStatus: vi.fn(),
}));

const connection: VpnConnection = {
  connection_id: "work", name: "Work", url: "https://vpn.example.test", username: "example-user",
  has_password: true, auth_method: null, target_ip: null,
};
const research = { ...connection, connection_id: "research", name: "Research" };
const catalog: VpnConnectionsSnapshot = { revision: "revision-1", connections: [connection, research] };
const input: VpnConnectionInput = {
  connection_id: "work", name: "Updated work", url: connection.url, username: connection.username,
  password: null, auth_method: null, target_ip: null,
};
const stopped: VpnStatus = { state: "stopped", running: false, connection_id: null, endpoint: null, container_name: null };
let backend: VpnSnapshot;

function runtime(vpn_id = "work", overrides: Partial<VpnStatus> = {}): VpnStatus {
  return {
    vpn_id, connection_id: vpn_id, state: "connected", running: true,
    vpn_url: "https://vpn.example.test", username: "example-user",
    endpoint: `socks5h://127.0.0.1:${vpn_id === "work" ? "49152" : "49153"}`, container_name: `sample-${vpn_id}`,
    ...overrides,
  };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((accept, fail) => { resolve = accept; reject = fail; });
  return { promise, resolve, reject };
}
function observe(...connections: VpnStatus[]): VpnSnapshot {
  return { connections, supports_multiple: true };
}
function status(result: { current: ReturnType<typeof useVpn> }, vpn_id: string) {
  return result.current.statuses.find((item) => item.vpn_id === vpn_id);
}
async function ready(result: { current: ReturnType<typeof useVpn> }) {
  await waitFor(() => expect(result.current.catalog_loaded && result.current.status_loaded).toBe(true));
}

beforeEach(() => {
  vi.resetAllMocks();
  backend = observe();
  vi.mocked(loadVpnConnections).mockResolvedValue(catalog);
  vi.mocked(vpnStatus).mockImplementation(async () => ({ ...backend, connections: [...backend.connections] }));
  vi.mocked(connectVpn).mockImplementation(async (vpn_id) => {
    const next = runtime(vpn_id);
    backend.connections = [...backend.connections.filter((item) => item.vpn_id !== vpn_id), next];
    return next;
  });
  vi.mocked(stopVpn).mockImplementation(async (vpn_id) => {
    backend.connections = backend.connections.filter((item) => item.vpn_id !== vpn_id);
    return { ...stopped, vpn_id };
  });
  vi.mocked(saveVpnConnection).mockResolvedValue({ revision: "revision-2", connections: [{ ...connection, name: input.name }, research] });
  vi.mocked(deleteVpnConnection).mockResolvedValue({ revision: "revision-2", connections: [research] });
});
afterEach(() => { cleanup(); vi.useRealTimers(); });

function notificationWrapper(store: NotificationStore) {
  return ({ children }: PropsWithChildren) => <NotificationProvider store={store}>{children}</NotificationProvider>;
}

describe("VPN notification routing", () => {
  it("keeps a released connection quiet when the last shared heartbeat expires", async () => {
    const store = new NotificationStore();
    const shared = runtime("work", { shared_container: true, locally_connected: false });
    backend = observe({ ...shared, locally_connected: true });
    const { result } = renderHook(() => useVpn(true), { wrapper: notificationWrapper(store) });
    await ready(result);
    vi.mocked(stopVpn).mockImplementationOnce(async () => {
      backend = observe(shared);
      return shared;
    });
    await act(async () => { await result.current.stop("work"); });
    expect(result.current.statuses).toEqual([shared]);
    backend = observe();
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries).toHaveLength(0);
  });

  it("notifies a proven loss once until recovery, without interpreting unknown inventory as disconnection", async () => {
    const store = new NotificationStore();
    backend = observe(runtime());
    const { result } = renderHook(() => useVpn(true), { wrapper: notificationWrapper(store) });
    await ready(result);
    backend = { ...observe(), discovery_warnings: ["Inventory incomplete"] };
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries).toHaveLength(0);
    backend = observe(runtime("work", { status_unavailable: true }));
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries).toHaveLength(0);
    vi.mocked(vpnStatus).mockRejectedValueOnce(new Error("Monitor unavailable"));
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries).toHaveLength(0);
    backend = observe();
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries).toMatchObject([{ source_key: "vpn:runtime:work", title: message("vpn.unexpected_disconnect"), occurrence_count: 1 }]);
    const entry = store.snapshot().entries[0];
    store.hide(entry.id);
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries[0]).toMatchObject({ occurrence_count: 1, toast_visible: false });
    backend = observe(runtime());
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries[0].resolved_at).not.toBeNull();
    backend = observe();
    await act(async () => { await result.current.refresh(); });
    expect(store.snapshot().entries[0]).toMatchObject({ occurrence_count: 2, toast_visible: true });
  });

  it("keeps an intentional disconnect quiet", async () => {
    const store = new NotificationStore();
    backend = observe(runtime());
    const { result } = renderHook(() => useVpn(true), { wrapper: notificationWrapper(store) });
    await ready(result);
    await act(async () => { await result.current.stop("work"); await result.current.refresh(); });
    expect(store.snapshot().entries).toHaveLength(0);
  });

  it("reports a failed deletion as its own operation without claiming the catalog is unavailable", async () => {
    const store = new NotificationStore();
    vi.mocked(deleteVpnConnection).mockRejectedValueOnce(new Error("Delete failed"));
    const { result } = renderHook(() => useVpn(true), { wrapper: notificationWrapper(store) });
    await ready(result);
    await act(async () => { await result.current.deleteConnection("work"); });
    expect(result.current.catalog_error).toBeNull();
    expect(result.current.connections).toEqual(catalog.connections);
    expect(store.snapshot().entries).toMatchObject([{ title: message("vpn.delete_failed"), message: message("vpn.named_error", { name: "Work", error: "Delete failed" }) }]);
  });
});

describe("VPN controller", () => {
  it("saves a new profile offline while keeping existing settings protected", async () => {
    backend = { ...observe(), discovery_warnings: ["Daemon unavailable"] };
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => result.current.addConnection());
    const draft = { ...input, connection_id: "draft", name: "New", password: "sample" };
    await act(async () => { expect(await result.current.saveConnection(draft)).toBe(true); });
    expect(saveVpnConnection).toHaveBeenCalledWith("revision-1", { ...draft, connection_id: null });
    act(() => result.current.editConnection(connection));
    expect(result.current.editor).toBeNull();
  });

  it("coalesces host starts and ignores a stale poll that was in progress", async () => {
    vi.useFakeTimers();
    const first = deferred<VpnSnapshot>();
    vi.mocked(vpnStatus).mockReturnValueOnce(first.promise);
    const { result, unmount } = renderHook(() => useVpn(true, false));
    await act(async () => {});
    expect(result.current.status_loading).toBe(true);
    backend = observe(runtime());
    await act(async () => {
      events.get("vpn-runtime-changed")!();
      events.get("vpn-runtime-changed")!();
      await vi.advanceTimersByTimeAsync(100);
      first.resolve(observe());
    });
    expect(vpnStatus).toHaveBeenCalledTimes(2);
    expect(status(result, "work")?.running).toBe(true);
    expect(result.current.status_loading).toBe(false);
    unmount();
    expect(events.has("vpn-runtime-changed")).toBe(false);
  });

  it("refreshes a new draft revision without replacing an edited profile after a conflict", async () => {
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    const conflict = { code: "vpn_connections_conflict", message: "Connections changed" };
    vi.mocked(loadVpnConnections).mockResolvedValueOnce({ ...catalog, revision: "new" });
    vi.mocked(saveVpnConnection).mockRejectedValueOnce(conflict);
    act(() => result.current.addConnection());
    await act(async () => { await result.current.saveConnection(input); });
    expect(result.current.editor?.expected_revision).toBe("new");
    expect(result.current.editor_error).toEqual(message("vpn.save_conflict"));
    act(() => result.current.closeEditor());
    act(() => result.current.editConnection(connection));
    vi.mocked(loadVpnConnections).mockResolvedValueOnce({ connections: [{ ...connection, name: "Changed" }], revision: "changed" });
    vi.mocked(saveVpnConnection).mockRejectedValueOnce(conflict);
    await act(async () => { await result.current.saveConnection(input); });
    expect(loadVpnConnections).toHaveBeenCalledTimes(3);
    expect(result.current.editor?.expected_revision).toBe("new");
    expect(result.current.editor_error).toEqual(message("vpn.edit_conflict"));
    expect(result.current.editor?.connection?.name).toBe("Work");
    act(() => result.current.editConnection(connection));
    expect(result.current.editor?.connection?.name).toBe("Changed");
    expect(result.current.editor?.expected_revision).toBe("changed");
  });

  it("quickly finds a transition and returns to normal checks for a pending login", async () => {
    vi.useFakeTimers();
    backend = observe(runtime("work", { provider: "tailscale", state: "starting", running: false, endpoint: null }));
    const { result } = renderHook(() => useVpn(true, false));
    await act(async () => {});
    vi.mocked(vpnStatus).mockClear();
    backend.connections[0] = { ...backend.connections[0], auth_url: "https://login.tailscale.com/a/example" };
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
    expect(vpnStatus).toHaveBeenCalledOnce();
    expect(status(result, "work")?.auth_url).toBeTruthy();
    vi.mocked(vpnStatus).mockClear();
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(vpnStatus).toHaveBeenCalledTimes(2);
  });

  it("keeps idle background polling cheap and refreshes when the panel opens", async () => {
    vi.useFakeTimers();
    let renders = 0;
    const { rerender, result } = renderHook(({ visible }) => {
      renders++;
      return useVpn(true, visible);
    }, { initialProps: { visible: false } });
    await act(async () => {});
    const initial = renders;
    vi.mocked(vpnStatus).mockClear();
    for (let second = 0; second < 60; second++) {
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    }
    expect({ reads: vi.mocked(vpnStatus).mock.calls.length, renders: renders - initial }).toEqual({ reads: 2, renders: 0 });
    backend = observe(runtime());
    rerender({ visible: true });
    await act(async () => {});
    expect(result.current.statuses).toEqual(backend.connections);
  });

  it("observes only while enabled and never owns a VPN's lifetime", async () => {
    const { result, rerender, unmount } = renderHook(({ enabled }) => useVpn(enabled), { initialProps: { enabled: false } });
    expect(vpnStatus).not.toHaveBeenCalled();
    rerender({ enabled: true });
    await ready(result);
    expect(connectVpn).not.toHaveBeenCalled();
    const calls = vi.mocked(vpnStatus).mock.calls.length;
    rerender({ enabled: false });
    act(() => window.dispatchEvent(new Event("focus")));
    expect(vpnStatus).toHaveBeenCalledTimes(calls);
    unmount();
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("discovers multiple external VPNs without mounting the VPN panel", async () => {
    vi.useFakeTimers();
    const { result, unmount } = renderHook(() => useVpn(true));
    await act(async () => {});
    backend = observe(runtime("cli-a", { connection_id: null }), runtime("cli-b", { connection_id: null }));
    await act(async () => { await vi.advanceTimersByTimeAsync(VPN_STATUS_INTERVAL_MS); });
    expect(result.current.statuses).toEqual(backend.connections);
    expect(loadVpnConnections).toHaveBeenCalledOnce();
    backend = observe();
    await act(async () => { await vi.advanceTimersByTimeAsync(VPN_STATUS_INTERVAL_MS); });
    expect(result.current.statuses).toEqual([]);
    unmount();
    expect(connectVpn).not.toHaveBeenCalled();
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("observes and targets a CLI VPN despite a catalog failure", async () => {
    vi.mocked(loadVpnConnections).mockRejectedValue(new Error("Catalog unavailable"));
    backend = observe(runtime("cli", { connection_id: null }));
    const { result } = renderHook(() => useVpn(true));
    await waitFor(() => expect(result.current.status_loaded).toBe(true));
    expect(result.current.catalog_loaded).toBe(false);
    await act(async () => { await result.current.stop("cli"); });
    expect(stopVpn).toHaveBeenCalledWith("cli");
    expect(result.current.statuses).toEqual([]);
  });

  it("connects two profiles concurrently and isolates their results and errors", async () => {
    const work = deferred<VpnStatus>();
    const other = deferred<VpnStatus>();
    vi.mocked(connectVpn).mockImplementation((id) => id === "work" ? work.promise : other.promise);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    let first!: Promise<void>;
    let second!: Promise<void>;
    act(() => { first = result.current.connect("work"); second = result.current.connect("research"); });
    expect(result.current.actions.size).toBe(2);
    expect(result.current.statuses.every((item) => item.state === "starting")).toBe(true);
    backend = observe(runtime("research"));
    await act(async () => { other.resolve(runtime("research")); await second; });
    expect(status(result, "research")?.state).toBe("connected");
    expect(status(result, "work")?.state).toBe("starting");
    await act(async () => { work.reject(new Error("Work authentication failed")); await first; });
    expect(result.current.action_errors.get("work")).toBe("Work authentication failed");
    expect(result.current.action_errors.has("research")).toBe(false);
    expect(result.current.statuses).toEqual([runtime("research")]);
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("stops only the selected VPN while the other remains connected", async () => {
    backend = observe(runtime(), runtime("research"));
    const stop = deferred<VpnStatus>();
    vi.mocked(stopVpn).mockReturnValueOnce(stop.promise);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    let pending!: Promise<void>;
    act(() => { pending = result.current.stop("work"); });
    expect(status(result, "work")?.state).toBe("stopping");
    expect(status(result, "research")?.state).toBe("connected");
    backend = observe(runtime("research"));
    await act(async () => { stop.resolve({ ...stopped, vpn_id: "work" }); await pending; });
    expect(stopVpn).toHaveBeenCalledExactlyOnceWith("work");
    expect(result.current.statuses).toEqual([runtime("research")]);
  });

  it("cancels one pending connection and ignores its late success without canceling another", async () => {
    const pending = deferred<VpnStatus>();
    vi.mocked(connectVpn).mockImplementation((id) => id === "work" ? pending.promise : Promise.resolve(runtime(id)));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    let first!: Promise<void>;
    act(() => { first = result.current.connect("work"); });
    backend = observe(runtime("research"));
    await act(async () => { await result.current.connect("research"); await result.current.stop("work"); });
    await act(async () => { pending.resolve(runtime()); await first; });
    expect(result.current.statuses).toEqual([runtime("research")]);
    expect(result.current.actions.size).toBe(0);
    expect(stopVpn).toHaveBeenCalledExactlyOnceWith("work");
  });

  it("merges polling changes for other VPNs while one is starting", async () => {
    const pending = deferred<VpnStatus>();
    vi.mocked(connectVpn).mockReturnValueOnce(pending.promise);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => { void result.current.connect("work"); });
    backend = observe(runtime("external", { connection_id: null }));
    await act(async () => { await result.current.refresh(); });
    expect(status(result, "work")?.state).toBe("starting");
    expect(status(result, "external")?.state).toBe("connected");
  });

  it("starts a fresh reconciliation after completion and rejects an older in-flight snapshot", async () => {
    const old = deferred<VpnSnapshot>();
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    vi.mocked(vpnStatus).mockReturnValueOnce(old.promise);
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refresh(); });
    const calls = vi.mocked(vpnStatus).mock.calls.length;
    await act(async () => { await result.current.connect("work"); });
    expect(vi.mocked(vpnStatus).mock.calls.length).toBeGreaterThan(calls);
    await act(async () => { old.resolve(observe()); await refresh; });
    expect(status(result, "work")?.state).toBe("connected");
  });

  it("uses the native post-action inventory for connect and release without another list", async () => {
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    const other = runtime("research");
    vi.mocked(connectVpn).mockResolvedValueOnce({ ...runtime(), snapshot: observe(runtime(), other) });
    await act(async () => { await result.current.connect("work"); });
    expect(result.current.statuses).toEqual([runtime(), other]);
    vi.mocked(stopVpn).mockResolvedValueOnce({ ...stopped, snapshot: observe(other) });
    await act(async () => { await result.current.stop("work"); });
    expect(result.current.statuses).toEqual([other]);
    expect(vpnStatus).toHaveBeenCalledOnce();
  });

  it("keeps a failed start uncertain until observed and does not freeze another profile", async () => {
    vi.mocked(connectVpn).mockRejectedValueOnce(new Error("Request timed out"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    const reconcile = deferred<VpnSnapshot>();
    vi.mocked(vpnStatus).mockReturnValueOnce(reconcile.promise);
    await act(async () => { await result.current.connect("work"); });
    expect(result.current.uncertain_ids.has("work")).toBe(true);
    await act(async () => { await result.current.connect("work"); });
    act(() => result.current.editConnection(connection));
    await act(async () => { await result.current.deleteConnection("work"); });
    expect(connectVpn).toHaveBeenCalledOnce();
    expect(result.current.editor).toBeNull();
    expect(deleteVpnConnection).not.toHaveBeenCalled();
    const other = deferred<VpnStatus>();
    vi.mocked(connectVpn).mockReturnValueOnce(other.promise);
    act(() => { void result.current.connect("research"); });
    expect(connectVpn).toHaveBeenCalledTimes(2);
    expect(status(result, "research")?.state).toBe("starting");
    await act(async () => { reconcile.resolve(observe(runtime())); });
    expect(result.current.uncertain_ids.has("work")).toBe(false);
    expect(result.current.action_errors.has("work")).toBe(false);
    expect(status(result, "work")?.state).toBe("connected");
    expect(status(result, "research")?.state).toBe("starting");
  });

  it("coalesces simultaneous observations", async () => {
    const pending = deferred<VpnSnapshot>();
    vi.mocked(vpnStatus).mockReturnValueOnce(pending.promise);
    const { result } = renderHook(() => useVpn(true));
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refresh(); });
    expect(vpnStatus).toHaveBeenCalledOnce();
    await act(async () => { pending.resolve(observe()); await refresh; });
    expect(result.current.status_loaded).toBe(true);
    expect(result.current.status_loading).toBe(false);
  });

  it("keeps existing VPNs visible when polling fails and permits a targeted stop", async () => {
    backend = observe(runtime(), runtime("research"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    vi.mocked(vpnStatus).mockRejectedValueOnce(new Error("Broker unavailable"));
    await act(async () => { await result.current.refresh(); });
    expect(result.current.statuses).toHaveLength(2);
    expect(result.current.status_stale).toBe(true);
    await act(async () => { await result.current.stop("work"); });
    expect(result.current.statuses).toEqual([runtime("research")]);
  });

  it("preserves an older daemon's active VPN and blocks only unsupported additional connects", async () => {
    backend = { supports_multiple: false, connections: [runtime("legacy", { connection_id: null })] };
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.connect("work"); });
    expect(connectVpn).not.toHaveBeenCalled();
    expect(result.current.supports_multiple).toBe(false);
    await act(async () => { await result.current.stop("legacy"); });
    expect(stopVpn).not.toHaveBeenCalled();
    expect(result.current.statuses).toHaveLength(1);
    backend.connections = [];
    await act(async () => { await result.current.refresh(); });
    await act(async () => { await result.current.connect("work"); });
    expect(connectVpn).toHaveBeenCalledWith("work");
  });

  it("clears failed stop errors only when that runtime disappears", async () => {
    backend = observe(runtime(), runtime("research"));
    vi.mocked(stopVpn).mockRejectedValueOnce(new Error("Unable to stop work"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.stop("work"); });
    expect(result.current.action_errors.get("work")).toBe("Unable to stop work");
    backend = observe(runtime());
    await act(async () => { await result.current.refresh(); });
    expect(result.current.action_errors.has("work")).toBe(true);
    backend = observe();
    await act(async () => { await result.current.refresh(); });
    expect(result.current.action_errors.has("work")).toBe(false);
  });

  it("blocks active-profile edits and deletes while allowing changes to another profile", async () => {
    backend = observe(runtime());
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => result.current.editConnection(connection));
    await act(async () => { await result.current.deleteConnection("work"); });
    expect(result.current.editor).toBeNull();
    expect(deleteVpnConnection).not.toHaveBeenCalled();
    act(() => result.current.editConnection(research));
    expect(result.current.editor?.connection).toEqual(research);
  });

  it("keeps the editor revision and fences a pre-save catalog response", async () => {
    const old = deferred<VpnConnectionsSnapshot>();
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => result.current.editConnection(connection));
    vi.mocked(loadVpnConnections).mockReturnValueOnce(old.promise);
    let refresh!: Promise<void>;
    act(() => { refresh = result.current.refresh(); });
    await act(async () => { expect(await result.current.saveConnection(input)).toBe(true); });
    expect(saveVpnConnection).toHaveBeenCalledWith("revision-1", input);
    await act(async () => { old.resolve(catalog); await refresh; });
    expect(result.current.connections[0].name).toBe("Updated work");
    expect(result.current.editor).toBeNull();
  });

  it("retains a failed editor without keeping its submitted password", async () => {
    vi.mocked(saveVpnConnection).mockRejectedValueOnce(new Error("Settings changed"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => result.current.editConnection(connection));
    await act(async () => { expect(await result.current.saveConnection({ ...input, password: "sample-password" })).toBe(false); });
    expect(result.current.editor?.connection).toEqual(connection);
    expect(JSON.stringify(result.current.editor)).not.toContain("sample-password");
    expect(result.current.editor_error).toBe("Settings changed");
  });
});


describe("Tailscale VPN controller", () => {
  const tailscale: VpnConnection = { provider: "tailscale", connection_id: "tailnet", name: "Tailnet", hostname: null, accept_routes: false };
  const pending = runtime("tailnet", { provider: "tailscale", state: "starting", running: false, endpoint: null,
    auth_url: "https://login.tailscale.com/a/example" });

  it("treats missing provider capabilities as OpenConnect-only", async () => {
    vi.mocked(loadVpnConnections).mockResolvedValue({ revision: "1", connections: [tailscale] });
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    expect(result.current.supported_providers).toEqual(["openconnect"]);
    await act(async () => { await result.current.connect("tailnet"); });
    expect(connectVpn).not.toHaveBeenCalled();
  });

  it("returns from connect while browser sign-in is pending, observes completion, and retains targeted stop", async () => {
    vi.mocked(loadVpnConnections).mockResolvedValue({ revision: "1", connections: [tailscale] });
    backend.supported_providers = ["openconnect", "tailscale"];
    vi.mocked(connectVpn).mockImplementation(async () => { backend.connections = [pending]; return pending; });
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.connect("tailnet"); });
    expect(result.current.actions.size).toBe(0);
    expect(status(result, "tailnet")?.auth_url).toBe(pending.auth_url);
    expect(openVpnSignIn).toHaveBeenCalledExactlyOnceWith("tailnet");
    backend.connections = [{ ...pending, state: "connected", running: true, auth_url: null }];
    await act(async () => { await result.current.refresh(); });
    expect(status(result, "tailnet")?.state).toBe("connected");
    await act(async () => { await result.current.stop("tailnet"); });
    expect(stopVpn).toHaveBeenCalledWith("tailnet");
    expect(result.current.statuses).toEqual([]);
  });

  it("does not open another owner's login prompt when joining its VPN fails", async () => {
    vi.mocked(loadVpnConnections).mockResolvedValue({ revision: "1", connections: [tailscale] });
    const shared = { ...pending, shared_container: true, locally_connected: false };
    backend = { ...observe(shared), supported_providers: ["tailscale"] };
    vi.mocked(connectVpn).mockRejectedValueOnce(new Error("VPN released while joining"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.connect("tailnet"); });
    expect(connectVpn).toHaveBeenCalledWith("tailnet");
    expect(result.current.action_errors.get("tailnet")).toContain("released");
    expect(openVpnSignIn).not.toHaveBeenCalled();
    await act(async () => { await result.current.signIn("tailnet"); });
    expect(openVpnSignIn).not.toHaveBeenCalled();
  });

  it("does not undo a stop or block cancellation while browser opening is pending", async () => {
    backend = { ...observe(pending), supported_providers: ["openconnect", "tailscale"] };
    const opening = deferred<void>();
    vi.mocked(openVpnSignIn).mockReturnValue(opening.promise);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    let sign_in!: Promise<void>;
    act(() => { sign_in = result.current.signIn("tailnet"); });
    expect(result.current.signing_in_ids.has("tailnet")).toBe(true);
    await act(async () => { await result.current.stop("tailnet"); });
    await act(async () => { opening.reject(new Error("Browser unavailable")); await sign_in; });
    expect(result.current.statuses).toEqual([]);
    expect(result.current.action_errors.has("tailnet")).toBe(false);
    expect(result.current.signing_in_ids.size).toBe(0);
  });

  it("reports sign-in failure without treating runtime state as uncertain", async () => {
    backend = observe(pending);
    vi.mocked(openVpnSignIn).mockRejectedValue(new Error("Browser unavailable"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.signIn("tailnet"); });
    expect(result.current.action_errors.get("tailnet")).toBe("Browser unavailable");
    expect(result.current.uncertain_ids.size).toBe(0);
    expect(status(result, "tailnet")).toEqual(pending);
    backend.connections = [{ ...pending, state: "connected", auth_url: null }];
    await act(async () => { await result.current.refresh(); });
    expect(result.current.action_errors.has("tailnet")).toBe(false);
  });
});


describe("adopting an authenticated Tailscale enrollment", () => {
  it("removes a discarded draft immediately and rejects status observations from before cancellation", async () => {
    const draft = runtime("enrolled", { provider: "tailscale", state: "starting", running: false, endpoint: null,
      auth_url: "https://login.tailscale.com/a/example" });
    const other = runtime("external", { connection_id: null });
    backend = observe(draft, other);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => { result.current.addConnection(); result.current.setEnrollmentConnectionId("enrolled"); });
    const old = deferred<VpnSnapshot>();
    const fresh = deferred<VpnSnapshot>();
    vi.mocked(vpnStatus).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
    let observation!: Promise<void>;
    act(() => { observation = result.current.refresh(); });
    // Native cancellation has completed, but the controller has not observed it yet.
    backend = observe(other);
    act(() => { result.current.setEnrollmentConnectionId(null); result.current.closeEditor(); });
    expect(result.current.enrollment_connection_id).toBeNull();
    expect(result.current.statuses).toEqual([other]);
    await act(async () => { old.resolve(observe(draft, other)); await observation; });
    expect(result.current.statuses).toEqual([other]);
    await act(async () => { fresh.resolve(observe(other)); });
    expect(result.current.statuses).toEqual([other]);
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("removes the previous draft when a failed enrollment is replaced", async () => {
    backend = observe(runtime("old-draft", { provider: "tailscale", state: "starting" }));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => result.current.setEnrollmentConnectionId("old-draft"));
    backend = observe();
    act(() => result.current.setEnrollmentConnectionId("new-draft"));
    expect(result.current.enrollment_connection_id).toBe("new-draft");
    expect(result.current.statuses).toEqual([]);
    await act(async () => {});
  });

  it("uses profiles refreshed during sign-in when appending and retains the live runtime", async () => {
    const tailnet: VpnConnection = { provider: "tailscale", connection_id: "enrolled", name: "Tailnet", hostname: null, accept_routes: false };
    const enrolled_runtime = runtime("enrolled", { provider: "tailscale" });
    backend = { ...observe(enrolled_runtime), supports_tailscale_enrollment: true };
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    act(() => { result.current.addConnection(); result.current.setEnrollmentConnectionId("enrolled"); });
    expect(result.current.supports_tailscale_enrollment).toBe(true);
    const other = { ...connection, connection_id: "other", name: "Other" };
    const refreshed = [...catalog.connections, other];
    vi.mocked(loadVpnConnections).mockResolvedValueOnce({ revision: "revision-2", connections: refreshed });
    await act(async () => { await result.current.refresh(); });
    vi.mocked(saveVpnEnrollment).mockResolvedValue({ revision: "revision-3", connections: [...refreshed, tailnet] });
    await act(async () => { expect(await result.current.saveEnrollment("draft-one", "Tailnet")).toBe(true); });
    expect(saveVpnEnrollment).toHaveBeenCalledExactlyOnceWith("draft-one", "revision-2", "Tailnet");
    expect(result.current.connections).toEqual([...refreshed, tailnet]);
    expect(result.current.statuses).toContainEqual(enrolled_runtime);
    expect(result.current.editor).toBeNull();
    expect(result.current.enrollment_connection_id).toBeNull();
    expect(saveVpnConnection).not.toHaveBeenCalled();
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("checks names before sign-in and saves the same authenticated draft after a naming conflict", async () => {
    const user = userEvent.setup();
    const tailnet = { provider: "tailscale" as const, connection_id: "enrolled", name: "Team VPN", hostname: null, accept_routes: false };
    const other = { ...connection, name: "Team", connection_id: "other" };
    backend = { ...observe(), supports_tailscale_enrollment: true, supported_providers: ["openconnect", "tailscale"] };
    const connected = runtime("enrolled", { provider: "tailscale" });
    vi.mocked(beginVpnEnrollment).mockResolvedValue({
      enrollment_id: "draft-one", connection_id: "enrolled", error: null,
      status: connected,
    });
    vi.mocked(saveVpnEnrollment).mockRejectedValueOnce({ code: "vpn_connections_conflict", message: "Connections changed" })
      .mockResolvedValueOnce({
        revision: "revision-3", connections: [...catalog.connections, other, tailnet],
        snapshot: { ...backend, connections: [connected] },
      });
    function Panel() { return <VpnSidebar model={useVpn(true)} />; }
    render(<Panel />);
    await screen.findByRole("region", { name: "Work" });
    await user.click(screen.getByRole("button", { name: "Add VPN connection" }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "tailscale");
    const name = screen.getByLabelText("Name");
    await user.type(name, " Work ");
    const sign_in = screen.getByRole("button", { name: "Sign in with Tailscale" });
    expect(sign_in).toHaveProperty("disabled", true);
    expect(name.getAttribute("aria-invalid")).toBe("true");
    expect(beginVpnEnrollment).not.toHaveBeenCalled();
    await user.clear(name);
    await user.type(name, "Team");
    await user.click(sign_in);
    await screen.findByText("Signed in to Tailscale");
    vi.mocked(loadVpnConnections).mockResolvedValue({ revision: "revision-2", connections: [...catalog.connections, other] });
    const save = screen.getByRole("button", { name: "Save connection" });
    await user.click(save);
    await screen.findByText(/Another VPN connection uses this name/);
    expect(save).toHaveProperty("disabled", true);
    await user.type(name, " VPN ");
    const prior_reads = vi.mocked(vpnStatus).mock.calls.length;
    await user.click(save);
    const saved = await screen.findByRole("region", { name: "Team VPN" });
    expect(within(saved).getByRole("button", { name: "Disconnect Team VPN" })).toBeTruthy();
    expect(vpnStatus).toHaveBeenCalledTimes(prior_reads);
    expect(beginVpnEnrollment).toHaveBeenCalledOnce();
    expect(saveVpnEnrollment).toHaveBeenNthCalledWith(1, "draft-one", "revision-1", "Team");
    expect(saveVpnEnrollment).toHaveBeenNthCalledWith(2, "draft-one", "revision-2", "Team VPN");
    expect(cancelVpnEnrollment).not.toHaveBeenCalled();
    expect(stopVpn).not.toHaveBeenCalled();
  });

  it("keeps enrollment save retryable after a catalog error", async () => {
    vi.mocked(saveVpnEnrollment).mockRejectedValue(new Error("Settings changed"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    expect(result.current.supports_tailscale_enrollment).toBe(false);
    act(() => { result.current.addConnection(); result.current.setEnrollmentConnectionId("enrolled"); });
    await act(async () => { expect(await result.current.saveEnrollment("draft-one", "Tailnet")).toBe(false); });
    expect(result.current.editor).not.toBeNull();
    expect(result.current.enrollment_connection_id).toBe("enrolled");
    expect(result.current.editor_error).toBe("Settings changed");
    expect(stopVpn).not.toHaveBeenCalled();
  });
});


describe("shared VPN container interests", () => {
  it("joins a foreign saved container without losing its connected endpoint, then releases only local interest", async () => {
    const shared = runtime("work", { shared_container: true, locally_connected: false, container_id: "container-one" });
    backend = observe(shared);
    const joining = deferred<VpnStatus>();
    vi.mocked(connectVpn).mockReturnValueOnce(joining.promise);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.stop("work"); });
    expect(stopVpn).not.toHaveBeenCalled();
    let pending!: Promise<void>;
    act(() => { pending = result.current.connect("work"); });
    expect(status(result, "work")).toEqual(shared);
    const local = { ...shared, locally_connected: true };
    backend = observe(local);
    await act(async () => { joining.resolve(local); await pending; });
    expect(connectVpn).toHaveBeenCalledExactlyOnceWith("work");
    const releasing = deferred<VpnStatus>();
    vi.mocked(stopVpn).mockReturnValueOnce(releasing.promise);
    act(() => { pending = result.current.stop("work"); });
    expect(status(result, "work")?.state).toBe("connected");
    expect(status(result, "work")?.endpoint).toBe(shared.endpoint);
    backend = observe(shared);
    await act(async () => { releasing.resolve(shared); await pending; });
    expect(result.current.statuses).toEqual([shared]);
    expect(result.current.actions.size).toBe(0);
    act(() => result.current.editConnection(connection));
    await act(async () => { await result.current.deleteConnection("work"); });
    expect(result.current.editor).toBeNull();
    expect(deleteVpnConnection).not.toHaveBeenCalled();
    await act(async () => { await result.current.stop("work"); });
    expect(stopVpn).toHaveBeenCalledOnce();
  });

  it("a failed local release reconciles when interest is gone even while the container remains", async () => {
    const local = runtime("work", { shared_container: true, locally_connected: true });
    backend = observe(local);
    vi.mocked(stopVpn).mockRejectedValueOnce(new Error("Release reply timed out"));
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    await act(async () => { await result.current.stop("work"); });
    expect(result.current.action_errors.has("work")).toBe(true);
    const foreign = { ...local, locally_connected: false };
    backend = observe(foreign);
    await act(async () => { await result.current.refresh(); });
    expect(result.current.action_errors.has("work")).toBe(false);
    expect(result.current.uncertain_ids.has("work")).toBe(false);
    expect(result.current.statuses).toEqual([foreign]);
  });

  it("retains unseen rows under partial discovery, blocks mutations, and clears uncertainty on complete discovery", async () => {
    const local = runtime("work", { shared_container: true, locally_connected: true });
    const foreign = runtime("research", { shared_container: true, locally_connected: false });
    backend = observe(local, foreign);
    const { result } = renderHook(() => useVpn(true));
    await ready(result);
    backend = { ...observe(local), discovery_warnings: ["Container inventory unavailable"] };
    await act(async () => { await result.current.refresh(); });
    expect(result.current.statuses).toEqual([local, foreign]);
    expect(result.current.uncertain_ids.has("research")).toBe(true);
    expect(result.current.uncertain_ids.has("work")).toBe(false);
    expect(result.current.status_stale).toBe(false);
    expect(result.current.discovery_warnings).toEqual(backend.discovery_warnings);
    await act(async () => { await result.current.connect("research"); await result.current.deleteConnection("research"); });
    act(() => result.current.editConnection(research));
    expect(connectVpn).not.toHaveBeenCalled();
    expect(deleteVpnConnection).not.toHaveBeenCalled();
    expect(result.current.editor).toBeNull();
    backend = observe(local);
    await act(async () => { await result.current.refresh(); });
    expect(result.current.statuses).toEqual([local]);
    expect(result.current.discovery_warnings).toEqual([]);
    expect(result.current.uncertain_ids.size).toBe(0);
  });
});


it("can explicitly Connect when an absent daemon makes inventory unavailable while protecting saved profiles", async () => {
  backend = { ...observe(), discovery_warnings: ["The selected ctld is not running; VPN container inventory is unavailable."] };
  const { result } = renderHook(() => useVpn(true));
  await ready(result);
  act(() => result.current.editConnection(connection));
  await act(async () => { await result.current.deleteConnection("work"); });
  expect(result.current.editor).toBeNull();
  expect(deleteVpnConnection).not.toHaveBeenCalled();
  await act(async () => { await result.current.connect("work"); });
  expect(connectVpn).toHaveBeenCalledExactlyOnceWith("work");
  expect(status(result, "work")?.state).toBe("connected");
});

it("can cancel joining a foreign shared container without hiding it or accepting late local success", async () => {
  const foreign = runtime("work", { shared_container: true, locally_connected: false });
  backend = observe(foreign);
  const joining = deferred<VpnStatus>();
  vi.mocked(connectVpn).mockReturnValueOnce(joining.promise);
  vi.mocked(stopVpn).mockResolvedValueOnce(foreign);
  const { result } = renderHook(() => useVpn(true));
  await ready(result);
  let pending!: Promise<void>;
  act(() => { pending = result.current.connect("work"); });
  await act(async () => { await result.current.stop("work"); });
  expect(stopVpn).toHaveBeenCalledExactlyOnceWith("work");
  await act(async () => { joining.resolve({ ...foreign, locally_connected: true }); await pending; });
  expect(result.current.statuses).toEqual([foreign]);
  expect(result.current.actions.size).toBe(0);
});


it("retains released shared metadata as unavailable until fresh inventory confirms it", async () => {
  const local = runtime("work", { shared_container: true, locally_connected: true });
  const retained = { ...local, locally_connected: false, status_unavailable: true };
  backend = observe(local);
  vi.mocked(stopVpn).mockImplementationOnce(async () => {
    backend = { ...observe(), discovery_warnings: ["Container inventory unavailable"] };
    return retained;
  });
  const { result } = renderHook(() => useVpn(true));
  await ready(result);
  await act(async () => { await result.current.stop("work"); });
  expect(result.current.statuses).toEqual([retained]);
  expect(result.current.uncertain_ids.has("work")).toBe(true);
  expect(result.current.actions.size).toBe(0);
  expect(status(result, "work")?.endpoint).toBe(local.endpoint);
  // Even a returned row cannot confirm its container when marked unavailable.
  backend = observe(retained);
  await act(async () => { await result.current.refresh(); });
  expect(result.current.uncertain_ids.has("work")).toBe(true);
  const confirmed = { ...retained, status_unavailable: false };
  backend = observe(confirmed);
  await act(async () => { await result.current.refresh(); });
  expect(result.current.statuses).toEqual([confirmed]);
  expect(result.current.uncertain_ids.has("work")).toBe(false);
  backend = observe();
  await act(async () => { await result.current.refresh(); });
  expect(result.current.statuses).toEqual([]);
});
