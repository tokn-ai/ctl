// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkspace } from "./useWorkspace";
import { formatText } from "../i18n/messages";
import {
  emptyWorkspaceView,
  projectedHostId,
  tailscaleHostId,
  promoteHost,
  restoreWorkspace,
  updateHostSettings,
  workspaceDocument,
} from "./workspaceModel";
import { recoverRemoteHost } from "./remoteRecovery";
import type { HostCatalogDocument, HostCatalogSnapshot, TailscaleDeviceCatalog, WorkspaceDocument, WorkspaceSnapshot } from "../../lib/types";

const api = vi.hoisted(() => ({
  closeAttachmentWindow: vi.fn(),
  loadWorkspace: vi.fn(),
  updateWorkspace: vi.fn(),
  loadHosts: vi.fn(),
  updateHosts: vi.fn(),
  listSshConfigHosts: vi.fn(),
  listTailscaleDevices: vi.fn(),
}));
const nativeWindow = vi.hoisted(() => ({
  onCloseRequested: vi.fn(),
  listen: vi.fn(),
}));
vi.mock("../../lib/tauri", () => api);
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => nativeWindow,
}));

const initial: WorkspaceSnapshot = {
  revision: "one",
  document: {
    schema_version: 9,
    workspace_id: "default",
    sessions: [
      {
        host_id: "server",
        session_id: "shell",
        name: "remembered",
        last_known_cwd: "/work",
        last_known_cwd_display: "~/work",
      },
    ],
    tabs: [{ host_id: "server", session_id: "shell" }],
    active_tab: { host_id: "server", session_id: "shell" },
  },
};

const initialHosts: HostCatalogSnapshot = {
  revision: "hosts-one",
  document: {
    schema_version: 1,
    hosts: [{
      host_id: "server",
      name: "server",
      preferred_method_id: "default",
      connection_methods: [{ method_id: "default", name: "SSH", target: { kind: "ssh", destination: "server" } }],
    }],
    ssh_gateways: [],
  },
};

const emptyHosts: HostCatalogSnapshot = {
  revision: null,
  document: { schema_version: 1, hosts: [], ssh_gateways: [] },
};

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  nativeWindow.onCloseRequested.mockResolvedValue(() => {});
  nativeWindow.listen.mockResolvedValue(() => {});
  api.closeAttachmentWindow.mockResolvedValue(undefined);
  api.loadWorkspace.mockResolvedValue(initial);
  api.loadHosts.mockResolvedValue(initialHosts);
  api.listSshConfigHosts.mockResolvedValue({ hosts: [], warnings: [] });
  api.listTailscaleDevices.mockResolvedValue({ devices: [], warnings: [], state: "not_installed" });
  api.updateWorkspace.mockImplementation(
    async (_revision: string | null, document: WorkspaceDocument) => ({
      revision: crypto.randomUUID(),
      document,
    }),
  );
  api.updateHosts.mockImplementation(
    async (_revision: string | null, document: HostCatalogDocument) => ({
      revision: crypto.randomUUID(),
      document,
    }),
  );
});
afterEach(() => {
  cleanup();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
});

function projectSshHost(alias = "build") {
  const host_id = projectedHostId(alias);
  api.loadHosts.mockResolvedValue(emptyHosts);
  api.listSshConfigHosts.mockResolvedValue({ hosts: [{ destination: alias }], warnings: [] });
  api.loadWorkspace.mockResolvedValue({
    revision: "workspace-one",
    document: {
      ...initial.document,
      sessions: initial.document.sessions.map((session) => ({ ...session, host_id })),
      tabs: [{ host_id, session_id: "shell" }],
      active_tab: { host_id, session_id: "shell" },
    },
  });
  return host_id;
}

describe("workspace lifecycle", () => {
  it("loads remembered sessions and tabs without any transport operations or writes", async () => {
    const { result } = renderHook(() => useWorkspace(), {
      wrapper: StrictMode,
    });
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.sessions[0].status).toBe("unknown");
    expect(result.current.tabs[0].name).toBe("remembered");
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("retries an unreadable workspace without replacing it or reporting a save failure", async () => {
    api.loadWorkspace.mockRejectedValueOnce(new Error("Workspace could not be read."));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.load_error).toBe("Workspace could not be read."));
    expect(result.current.ready).toBe(false);
    expect(result.current.save_error).toBeNull();
    expect(result.current.close_error).toBeNull();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    act(() => result.current.retryLoad());
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.load_error).toBeNull();
    expect(result.current.sessions[0].name).toBe("remembered");
    expect(api.loadWorkspace).toHaveBeenCalledTimes(2);
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("projects SSH config aliases on first load without creating either file", async () => {
    api.loadWorkspace.mockResolvedValue({ revision: null, document: workspaceDocument(emptyWorkspaceView()) });
    api.loadHosts.mockResolvedValue(emptyHosts);
    api.listSshConfigHosts.mockResolvedValue({ hosts: [{ destination: "build" }], warnings: [] });
    const { result } = renderHook(() => useWorkspace(), { wrapper: StrictMode });
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.hosts).toHaveLength(2);
    expect(result.current.hosts[1]).toMatchObject({
      host_id: projectedHostId("build"), name: "build", source: "ssh_config",
      connection_methods: [{ target: { kind: "ssh", destination: "build" } }],
    });
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("records verified projected-host observations in the workspace without persisting its definition", async () => {
    const host_id = projectSshHost();
    const remote_info = { remote_id: "verified-build", agent_version: "0.1.0" };
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    await act(async () => result.current.replaceView((current) => {
      const candidate = current.targets.find((target) => target.kind === "ssh" && target.host_id === host_id);
      if (candidate?.kind !== "ssh") throw new Error("Missing projected SSH host");
      return recoverRemoteHost(current, candidate, remote_info)!.view;
    }));
    expect(result.current.hosts[1]).toMatchObject({ source: "ssh_config", remote_info });
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    expect(api.updateWorkspace.mock.calls[0][1]).toMatchObject({ host_identities: [{ host_id, remote_info }] });
    expect(api.updateWorkspace.mock.calls[0][1].hosts).toBeUndefined();
  });

  it("promotes a customized SSH config host once and retains its session identity", async () => {
    const host_id = projectSshHost();
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    await act(async () => result.current.replaceView((current) => updateHostSettings(current, promoteHost({
      ...current.hosts[1], name: "Build machine",
    }))));
    expect(result.current.hosts).toHaveLength(2);
    expect(result.current.hosts[1]).toMatchObject({ host_id, name: "Build machine", source: "saved" });
    expect(result.current.sessions[0].target).toMatchObject({ host_id, host_name: "Build machine", destination: "build" });
    expect(api.updateHosts).toHaveBeenCalledExactlyOnceWith(null, {
      schema_version: 1,
      hosts: [{
        host_id, name: "Build machine", preferred_method_id: "ssh_config",
        connection_methods: [{ method_id: "ssh_config", name: "SSH config", ssh_config_alias: "build", target: { kind: "ssh", destination: "build" } }],
      }],
      ssh_gateways: [],
    });
    await act(async () => {
      result.current.update("sidebar_view", "ports");
      await result.current.persist();
    });
    expect(api.updateHosts).toHaveBeenCalledOnce();
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1];
    expect(document.sessions[0].host_id).toBe(host_id);
    expect(document.hosts).toBeUndefined();
  });

  it("finishes a staged promotion before applying discovery that removes its SSH alias", async () => {
    const host_id = projectSshHost();
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    let finish!: (snapshot: HostCatalogSnapshot) => void;
    api.updateHosts.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    let saved!: Promise<void>;
    act(() => {
      saved = result.current.replaceView((current) => updateHostSettings(current, promoteHost({
        ...current.hosts.find((host) => host.host_id === host_id)!, name: "Build machine",
      })));
    });
    await waitFor(() => expect(api.updateHosts).toHaveBeenCalledOnce());
    api.listSshConfigHosts.mockResolvedValue({ hosts: [], warnings: [] });
    let refreshed!: Promise<void>;
    await act(async () => {
      refreshed = result.current.refreshHostDiscovery();
      await Promise.resolve();
    });
    expect(api.listSshConfigHosts).toHaveBeenCalledTimes(2);
    expect(result.current.hosts.find((host) => host.host_id === host_id)?.source).toBe("ssh_config");
    await act(async () => {
      finish({ revision: "promoted", document: api.updateHosts.mock.calls[0][1] });
      await saved;
      await refreshed;
      await result.current.persist();
    });
    const host = result.current.hosts.find((host) => host.host_id === host_id);
    expect(host).toMatchObject({ host_id, name: "Build machine", source: "saved" });
    expect(host?.connection_methods[0].target.unavailable).toContain("SSH config alias build is missing");
    expect(result.current.sessions[0].target).toMatchObject({
      host_id, host_name: "Build machine", unavailable: expect.stringContaining("SSH config alias build is missing"),
    });
    expect(result.current.error).toBeNull();
    expect(api.updateHosts).toHaveBeenCalledOnce();
    expect(api.updateHosts.mock.calls[0][1].hosts).toHaveLength(1);
    expect(api.updateHosts.mock.calls[0][1].hosts[0].host_id).toBe(host_id);
  });

  it.each(["workspace update", "projected host verification"])("does not rewrite native catalog key order during %s", async (operation) => {
    const host_id = projectSshHost();
    const saved_host = initialHosts.document.hosts[0];
    api.loadHosts.mockResolvedValue({
      revision: "native-order",
      document: {
        schema_version: 1,
        hosts: [{
          host_id: saved_host.host_id,
          name: saved_host.name,
          connection_methods: saved_host.connection_methods,
          preferred_method_id: saved_host.preferred_method_id,
          remote_info: { remote_id: "saved-server", agent_version: "0.1.0" },
        }],
        ssh_gateways: [],
      },
    });
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    await act(async () => {
      if (operation === "workspace update") {
        result.current.update("sidebar_view", "ports");
        await result.current.persist();
      } else {
        await result.current.replaceView((current) => {
          const candidate = current.targets.find((target) => target.kind === "ssh" && target.host_id === host_id);
          if (candidate?.kind !== "ssh") throw new Error("Missing projected SSH host");
          return recoverRemoteHost(current, candidate, { remote_id: "verified-build", agent_version: "0.1.0" })!.view;
        });
      }
    });
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("keeps a failed projection customization in memory as projected and retries without duplication", async () => {
    const host_id = projectSshHost();
    api.updateHosts.mockRejectedValueOnce(new Error("disk full"));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    const customize = () => result.current.replaceView((current) => updateHostSettings(current, promoteHost({
      ...current.hosts.find((host) => host.host_id === host_id)!, name: "Build machine",
    })));
    await act(async () => { await expect(customize()).rejects.toThrow("disk full"); });
    expect(result.current.hosts[1]).toMatchObject({ host_id, name: "build", source: "ssh_config" });
    expect(result.current.error).toBe("disk full");
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    await act(async () => { await customize(); });
    expect(result.current.hosts).toHaveLength(2);
    expect(result.current.hosts[1]).toMatchObject({ host_id, name: "Build machine", source: "saved" });
    expect(api.updateHosts).toHaveBeenCalledTimes(2);
    expect(api.updateHosts.mock.calls[1][1].hosts).toHaveLength(1);
    expect(api.updateHosts.mock.calls[1][1]).toEqual(api.updateHosts.mock.calls[0][1]);
  });

  it("migrates hosts once, and removes legacy storage only after the save succeeds", async () => {
    const legacy = JSON.stringify({
      schema_version: 1,
      ssh_destinations: ["legacy"],
    });
    window.localStorage.setItem("ctmux.remote_hosts", legacy);
    api.loadWorkspace.mockResolvedValue({
      revision: null,
      document: workspaceDocument(emptyWorkspaceView()),
    });
    api.loadHosts.mockResolvedValue(emptyHosts);
    let complete!: (snapshot: HostCatalogSnapshot) => void;
    api.updateHosts.mockImplementation(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
    const { result } = renderHook(() => useWorkspace(), {
      wrapper: StrictMode,
    });
    await waitFor(() => expect(api.updateHosts).toHaveBeenCalledTimes(1));
    expect(window.localStorage.getItem("ctmux.remote_hosts")).toBe(legacy);
    expect(result.current.ready).toBe(false);
    const document = api.updateHosts.mock.calls[0][1];
    await act(async () => complete({ revision: "migrated", document }));
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.targets).toHaveLength(2);
    expect(document.hosts).toHaveLength(1);
    expect(document.hosts[0].connection_methods[0].target.destination).toBe("legacy");
    expect(api.updateWorkspace.mock.calls[0][1].hosts).toBeUndefined();
    expect(window.localStorage.getItem("ctmux.remote_hosts")).toBeNull();
  });

  it("preserves the legacy copy when migration fails and never replaces an unreadable workspace", async () => {
    window.localStorage.setItem(
      "ctmux.remote_hosts",
      JSON.stringify({ schema_version: 1, ssh_destinations: ["legacy"] }),
    );
    api.loadWorkspace.mockResolvedValue({
      revision: null,
      document: workspaceDocument(emptyWorkspaceView()),
    });
    api.loadHosts.mockResolvedValue(emptyHosts);
    api.updateHosts.mockRejectedValue({
      code: "workspace_io_failed",
      message: "disk full",
    });
    const first = renderHook(() => useWorkspace());
    await waitFor(() =>
      expect(first.result.current.error).toContain("disk full"),
    );
    expect(first.result.current.ready).toBe(false);
    expect(window.localStorage.getItem("ctmux.remote_hosts")).not.toBeNull();
    first.unmount();
    api.updateWorkspace.mockClear();
    api.updateHosts.mockClear();
    api.loadWorkspace.mockRejectedValue({
      code: "workspace_unreadable",
      message: "preserved",
    });
    const second = renderHook(() => useWorkspace());
    await waitFor(() => expect(second.result.current.error).toBe("preserved"));
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("reuses migrated hosts after a workspace failure instead of importing duplicates on reload", async () => {
    const legacy = JSON.stringify({ schema_version: 1, ssh_destinations: ["legacy"] });
    window.localStorage.setItem("ctmux.remote_hosts", legacy);
    api.loadWorkspace.mockResolvedValue({ revision: null, document: workspaceDocument(emptyWorkspaceView()) });
    let catalog = emptyHosts;
    api.loadHosts.mockImplementation(async () => catalog);
    api.updateHosts.mockImplementation(async (_revision: string | null, document: HostCatalogDocument) => {
      catalog = { revision: "hosts-migrated", document };
      return catalog;
    });
    api.updateWorkspace.mockRejectedValueOnce(new Error("workspace disk full"));
    const first = renderHook(() => useWorkspace());
    await waitFor(() => expect(first.result.current.error).toBe("workspace disk full"));
    expect(first.result.current.ready).toBe(false);
    expect(catalog.document.hosts).toHaveLength(1);
    expect(window.localStorage.getItem("ctmux.remote_hosts")).toBe(legacy);
    const migrated_id = catalog.document.hosts[0].host_id;
    first.unmount();
    const second = renderHook(() => useWorkspace());
    await waitFor(() => expect(second.result.current.ready).toBe(true));
    expect(second.result.current.hosts).toHaveLength(2);
    expect(second.result.current.hosts[1].host_id).toBe(migrated_id);
    expect(api.updateHosts).toHaveBeenCalledOnce();
    expect(window.localStorage.getItem("ctmux.remote_hosts")).toBeNull();
  });

  it("persists membership independently of tabs, and exposes save failures", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    await act(async () => {
      result.current.setTabs([]);
      await result.current.persist();
    });
    const saved =
      api.updateWorkspace.mock.calls[
        api.updateWorkspace.mock.calls.length - 1
      ][1];
    expect(saved.sessions).toHaveLength(1);
    expect(saved.tabs).toEqual([]);
    expect(saved.schema_version).toBe(10);
    expect(saved.hosts).toBeUndefined();
    expect(saved.ssh_gateways).toBeUndefined();
    expect(api.updateHosts).not.toHaveBeenCalled();
    api.updateWorkspace.mockRejectedValue({
      code: "workspace_io_failed",
      message: "disk full",
    });
    await act(async () => {
      result.current.setSessions([]);
    });
    await waitFor(() => expect(result.current.error).toBe("disk full"));
    expect(result.current.sessions).toEqual([]);
  });

  it("saves observations quietly and queues edits behind them before closing", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce());
    let completeObservation!: (snapshot: WorkspaceSnapshot) => void;
    api.updateWorkspace.mockImplementationOnce(() => new Promise<WorkspaceSnapshot>((resolve) => {
      completeObservation = resolve;
    }));

    act(() => result.current.setSessions((sessions) => sessions.map((session) => ({
      ...session, last_seen_at_ms: 1_000,
    }))));
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledOnce());
    const observation = api.updateWorkspace.mock.calls[0][1];
    expect(observation.sessions[0].last_seen_at_ms).toBe(1_000);
    expect(result.current.saving).toBe(false);

    act(() => result.current.update("sidebar_view", "tasks"));
    expect(result.current.saving).toBe(true);
    let closed!: Promise<void>;
    await act(async () => {
      closed = nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() });
    });
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    await act(async () => {
      completeObservation({ revision: "observed", document: observation });
      await closed;
    });

    expect(api.updateWorkspace).toHaveBeenCalledTimes(2);
    expect(api.updateWorkspace).toHaveBeenLastCalledWith("observed", expect.objectContaining({
      sidebar_view: "tasks",
      sessions: [expect.objectContaining({ last_seen_at_ms: 1_000 })],
    }));
    expect(api.closeAttachmentWindow).toHaveBeenCalledOnce();
    expect(result.current.saving).toBe(false);
  });

  it("updates live state without saving when the persisted workspace stays the same", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    act(() => {
      result.current.setSessions((sessions) => sessions.map((session) => ({ ...session, status: "running" })));
      result.current.setTabs((tabs) => [...tabs]);
      result.current.setShellStates((states) => new Map(states));
    });
    expect(result.current.sessions[0].status).toBe("running");
    expect(result.current.saving).toBe(false);
    await act(async () => { await result.current.refreshHostDiscovery(); });
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
  });

  it("reports an observation save failure and allows an explicit retry", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    api.updateWorkspace.mockRejectedValueOnce(new Error("disk full"));
    act(() => result.current.setSessions((sessions) => sessions.map((session) => ({
      ...session, last_seen_at_ms: 1_000,
    }))));
    await waitFor(() => expect(result.current.save_error).toBe("disk full"));
    expect(result.current.saving).toBe(false);

    await act(async () => { await result.current.persist(true); });
    expect(result.current.save_error).toBeNull();
    expect(api.updateWorkspace).toHaveBeenCalledTimes(2);
    expect(api.updateWorkspace.mock.calls[1][1].sessions[0].last_seen_at_ms).toBe(1_000);
  });

  it("keeps a failed save visible through read-only SSH discovery until a write succeeds", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    api.updateWorkspace.mockRejectedValueOnce(new Error("disk full"));
    act(() => result.current.setTabs([]));
    await waitFor(() => expect(result.current.error).toBe("disk full"));
    api.listSshConfigHosts.mockResolvedValue({ hosts: [{ destination: "new-alias" }], warnings: [] });
    await act(async () => { await result.current.refreshHostDiscovery(); });
    expect(result.current.hosts).toContainEqual(expect.objectContaining({
      name: "new-alias", source: "ssh_config",
    }));
    expect(result.current.error).toBe("disk full");
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
    expect(api.updateHosts).not.toHaveBeenCalled();
    await act(async () => { await result.current.persist(true); });
    expect(result.current.error).toBeNull();
    expect(api.updateWorkspace).toHaveBeenCalledTimes(2);
  });

  it("publishes host settings only after saving and retains observations made during the write", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    let finish!: (snapshot: HostCatalogSnapshot) => void;
    api.updateHosts.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const host = { ...result.current.hosts[1], name: "Build machine" };
    let saved!: Promise<void>;
    act(() => { saved = result.current.replaceView((current) => updateHostSettings(current, host)); });
    await waitFor(() => expect(api.updateHosts).toHaveBeenCalledOnce());
    expect(result.current.hosts[1].name).toBe("server");
    act(() => {
      result.current.update("sidebar_view", "ports");
      result.current.setSessions((sessions) => sessions.map((session) => ({ ...session, name: "observed shell", status: "running" })));
    });
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    await act(async () => {
      finish({ revision: "host-saved", document: api.updateHosts.mock.calls[0][1] });
      await saved;
      await result.current.persist();
    });
    expect(result.current.hosts[1].name).toBe("Build machine");
    expect(result.current.sidebar_view).toBe("ports");
    expect(result.current.sessions[0]).toMatchObject({ name: "observed shell", status: "running" });
    const document = api.updateWorkspace.mock.calls.slice(-1)[0][1];
    expect(api.updateHosts).toHaveBeenCalledOnce();
    expect(api.updateHosts.mock.calls[0][1].hosts[0].name).toBe("Build machine");
    expect(document.hosts).toBeUndefined();
    expect(document.sidebar_view).toBe("ports");
    expect(document.sessions[0].name).toBe("observed shell");
  });

  it("keeps failed host edits out of autosaves and retries the same staged change", async () => {
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.ready).toBe(true));
    let fail!: (reason: Error) => void;
    api.updateHosts.mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = reject; }));
    const host = { ...result.current.hosts[1], name: "Build machine" };
    let saved!: Promise<void>;
    act(() => { saved = result.current.replaceView((current) => updateHostSettings(current, host)); });
    const rejected = saved.catch((error: Error) => error.message);
    await waitFor(() => expect(api.updateHosts).toHaveBeenCalledOnce());
    act(() => result.current.update("sidebar_view", "tasks"));
    await act(async () => {
      fail(new Error("disk full"));
      expect(await rejected).toBe("disk full");
      await result.current.persist();
    });
    expect(result.current.hosts[1].name).toBe("server");
    expect(result.current.sidebar_view).toBe("tasks");
    expect(api.updateHosts).toHaveBeenCalledOnce();
    expect(api.updateWorkspace.mock.calls.slice(-1)[0][1].hosts).toBeUndefined();
    await act(async () => result.current.replaceView((current) => updateHostSettings(current, host)));
    expect(result.current.hosts[1].name).toBe("Build machine");
    expect(result.current.hosts).toHaveLength(2);
    expect(api.updateHosts).toHaveBeenCalledTimes(2);
    expect(api.updateHosts.mock.calls[1][1].hosts).toHaveLength(1);
  });

  it("waits for pending writes before destroying the window and freezes later changes", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() =>
      expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce(),
    );
    let complete!: (snapshot: WorkspaceSnapshot) => void;
    api.updateWorkspace.mockImplementation(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
    act(() => result.current.setTabs([]));
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledOnce());
    const preventDefault = vi.fn();
    let closing!: Promise<void>;
    act(() => {
      closing = nativeWindow.onCloseRequested.mock.calls[0][0]({
        preventDefault,
      });
    });
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(result.current.closing).toBe(true);
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    act(() => result.current.setSessions([]));
    expect(result.current.sessions).toHaveLength(1);
    await act(async () => {
      complete({
        revision: "saved",
        document: api.updateWorkspace.mock.calls[0][1],
      });
      await closing;
    });
    expect(api.closeAttachmentWindow).toHaveBeenCalledOnce();
  });

  it.each(["close", "quit", "close then quit"])("saves a new selection behind an in-flight write before %s", async (request) => {
    Object.assign(window, { __TAURI_INTERNALS__: {} });
    const second = { host_id: "server", session_id: "second" };
    api.loadWorkspace.mockResolvedValue({
      ...initial,
      document: {
        ...initial.document,
        sessions: [...initial.document.sessions, { ...initial.document.sessions[0], ...second, name: "second" }],
        tabs: [...initial.document.tabs, second],
      },
    });
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce());
    expect(nativeWindow.listen).toHaveBeenCalledWith("ctmux://quit-requested", expect.any(Function));
    const close = () => nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() });
    const quit = nativeWindow.listen.mock.calls[0][1];
    let finishObservation!: () => void;
    api.updateWorkspace.mockImplementationOnce((_revision, document) =>
      new Promise((resolve) => { finishObservation = () => resolve({ revision: "observed", document }); }));
    act(() => result.current.setSessions((sessions) => sessions.map((session) => ({
      ...session, last_seen_at_ms: 1_000,
    }))));
    await waitFor(() => expect(api.updateWorkspace).toHaveBeenCalledOnce());
    act(() => { result.current.openSessionTab(result.current.tabs[1]); });
    let pending!: Promise<void>;
    act(() => {
      pending = request === "quit" ? quit() : close();
      if (request !== "close") void quit();
    });
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    await act(async () => { finishObservation(); await pending; });
    expect(api.updateWorkspace).toHaveBeenLastCalledWith("observed", expect.objectContaining({
      active_tab: { ...second, kind: "session" },
    }));
    expect(api.closeAttachmentWindow).toHaveBeenCalledExactlyOnceWith(request !== "close");
    const restored = restoreWorkspace(api.updateWorkspace.mock.lastCall![1], initialHosts.document);
    expect(restored.active_tab_key).toBe(result.current.active_tab_key);
  });

  it("forwards Quit once if the window has already saved and started detaching", async () => {
    Object.assign(window, { __TAURI_INTERNALS__: {} });
    let finish!: () => void;
    api.closeAttachmentWindow.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.listen).toHaveBeenCalledOnce());
    const quit = nativeWindow.listen.mock.calls[0][1];
    let pending!: Promise<void>;
    act(() => { pending = nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() }); });
    await waitFor(() => expect(api.closeAttachmentWindow).toHaveBeenCalledExactlyOnceWith(false));
    await act(async () => { await quit(); await quit(); });
    expect(api.closeAttachmentWindow.mock.calls).toEqual([[false], [true]]);
    await act(async () => { finish(); await pending; });
  });

  it("keeps previews open after a blocked or failed Quit followed by ordinary window close", async () => {
    Object.assign(window, { __TAURI_INTERNALS__: {} });
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.listen).toHaveBeenCalledOnce());
    const quit = nativeWindow.listen.mock.calls[0][1];
    result.current.closeBlockedRef.current = () => true;
    await act(async () => { await quit(); });
    expect(result.current.close_blocked).toBe(true);
    result.current.closeBlockedRef.current = () => false;
    api.updateWorkspace.mockRejectedValue(new Error("disk full"));
    act(() => result.current.setTabs([]));
    await act(async () => { await quit(); });
    expect(result.current.save_error).toBe("disk full");
    expect(result.current.closing).toBe(false);
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    api.updateWorkspace.mockImplementation(async (_revision, document) => ({ revision: "saved", document }));
    await act(async () => {
      await nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() });
    });
    expect(api.closeAttachmentWindow).toHaveBeenCalledExactlyOnceWith(false);
  });

  it("pauses window close for an in-flight session creation or a save failure", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() =>
      expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce(),
    );
    result.current.closeBlockedRef.current = () => true;
    await act(async () =>
      nativeWindow.onCloseRequested.mock.calls[0][0]({
        preventDefault: vi.fn(),
      }),
    );
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    expect(formatText("en", result.current.error!)).toContain("ongoing operations");
    result.current.closeBlockedRef.current = () => false;
    api.updateWorkspace.mockRejectedValue({
      code: "workspace_io_failed",
      message: "disk full",
    });
    act(() => result.current.setTabs([]));
    await act(async () =>
      nativeWindow.onCloseRequested.mock.calls[0][0]({
        preventDefault: vi.fn(),
      }),
    );
    expect(result.current.closing).toBe(false);
    expect(result.current.error).toContain("disk full");
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
  });

  it("keeps window-closing failures separate from workspace saves and clears them on a new close attempt", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    api.closeAttachmentWindow.mockRejectedValueOnce(new Error("Could not close the native window."));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce());
    const close = () => nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() });
    await act(async () => { await close(); });
    expect(formatText("en", result.current.close_error!)).toBe("Window close paused: Could not close the native window.");
    expect(result.current.load_error).toBeNull();
    expect(result.current.save_error).toBeNull();
    expect(result.current.closing).toBe(false);
    await act(async () => { await result.current.persist(true); });
    expect(formatText("en", result.current.close_error!)).toBe("Window close paused: Could not close the native window.");
    await act(async () => { await close(); });
    expect(result.current.close_error).toBeNull();
    expect(api.closeAttachmentWindow).toHaveBeenCalledTimes(2);
  });

  it("keeps a failed save during close in the save channel without replaying it as a window-close error after retry", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(nativeWindow.onCloseRequested).toHaveBeenCalledOnce());
    api.updateWorkspace.mockRejectedValueOnce(new Error("Workspace disk full."));
    act(() => result.current.setTabs([]));
    await waitFor(() => expect(result.current.save_error).toBe("Workspace disk full."));
    api.updateWorkspace.mockRejectedValueOnce(new Error("Workspace disk full."));
    await act(async () => { await nativeWindow.onCloseRequested.mock.calls[0][0]({ preventDefault: vi.fn() }); });
    expect(result.current.closing).toBe(false);
    expect(result.current.save_error).toBe("Workspace disk full.");
    expect(result.current.close_error).toBeNull();
    expect(api.closeAttachmentWindow).not.toHaveBeenCalled();
    await act(async () => { await result.current.persist(true); });
    expect(result.current.save_error).toBeNull();
    expect(result.current.close_error).toBeNull();
  });

  it("does not discard malformed legacy settings", async () => {
    api.loadWorkspace.mockResolvedValue({
      revision: null,
      document: workspaceDocument(emptyWorkspaceView()),
    });
    api.loadHosts.mockResolvedValue(emptyHosts);
    const legacy = JSON.stringify({
      schema_version: 2,
      ssh_hosts: [{ destination: "invalid", port: 0 }],
    });
    window.localStorage.setItem("ctmux.remote_hosts", legacy);
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => {
      expect(result.current.error).not.toBeNull();
      expect(formatText("en", result.current.error!)).toContain("preserved");
    });
    expect(api.updateWorkspace).not.toHaveBeenCalled();
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(window.localStorage.getItem("ctmux.remote_hosts")).toBe(legacy);
  });
});

const tailscaleCatalog: TailscaleDeviceCatalog = {
  state: "available", warnings: [],
  devices: [{ node_id: "n-builder", name: "Tailnet builder", dns_name: "builder.tail.ts.net", addresses: ["100.64.0.8"], online: true, os: "linux" }],
};

describe("optional Tailscale discovery", () => {
  it.each([
    ["available", "correct tailnet"],
    ["not_running", "Start Tailscale"],
    ["not_installed", "Install the Tailscale CLI"],
    ["needs_login", "Sign in to Tailscale"],
    ["error", "Check the local Tailscale client"],
  ] as const)("explains a missing device when discovery returns %s", async (state, detail) => {
    const saved = structuredClone(initialHosts);
    saved.document.hosts[0].connection_methods[0].tailscale_node_id = "n-builder";
    api.loadHosts.mockResolvedValue(saved);
    let finish!: (catalog: TailscaleDeviceCatalog) => void;
    api.listTailscaleDevices.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.discoveryLoading).toBe(true));
    expect(result.current.tabs[0].target).toMatchObject({ unavailable: expect.stringContaining("Checking") });
    await act(async () => finish({ state, devices: [], warnings: [] }));
    expect(result.current.tabs[0].target).toMatchObject({ unavailable: expect.stringContaining(detail) });
    api.listTailscaleDevices.mockResolvedValue(tailscaleCatalog);
    await act(async () => result.current.refreshHostDiscovery());
    expect(result.current.tabs[0].target).not.toHaveProperty("unavailable");
    expect(result.current.tabs[0].target).toMatchObject({ hostname: tailscaleCatalog.devices[0].addresses[0] });
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("loads the workspace while discovery is pending and keeps discovered definitions virtual", async () => {
    let finish!: (catalog: TailscaleDeviceCatalog) => void;
    api.listTailscaleDevices.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.discoveryLoading).toBe(true));
    expect(result.current.ready).toBe(true);
    expect(result.current.hosts.some((host) => host.host_id === "server")).toBe(true);
    await act(async () => finish(tailscaleCatalog));
    expect(result.current.hosts.find((host) => host.host_id === tailscaleHostId("n-builder")))
      .toMatchObject({ source: "tailscale", name: "Tailnet builder" });
    expect(result.current.discoveryLoading).toBe(false);
    expect(api.updateHosts).not.toHaveBeenCalled();
    expect(api.updateWorkspace).not.toHaveBeenCalled();
  });

  it("reports optional discovery errors without disabling workspace persistence", async () => {
    api.listTailscaleDevices.mockRejectedValue(new Error("client timed out"));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(result.current.tailscaleWarnings.map((warning) => formatText("en", warning)).join("\n")).toContain("client timed out"));
    expect(result.current.ready).toBe(true);
    expect(result.current.error).toBeNull();
    await act(async () => result.current.persist());
    expect(api.updateWorkspace).toHaveBeenCalledOnce();
  });

  it("ignores an older discovery result after an explicit refresh completes", async () => {
    let finish!: (catalog: TailscaleDeviceCatalog) => void;
    api.listTailscaleDevices.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useWorkspace());
    await waitFor(() => expect(api.listTailscaleDevices).toHaveBeenCalledOnce());
    api.listTailscaleDevices.mockResolvedValue(tailscaleCatalog);
    await act(async () => result.current.refreshHostDiscovery());
    await act(async () => finish({ devices: [], warnings: ["old failure"], state: "error" }));
    expect(result.current.tailscaleDevices).toEqual(tailscaleCatalog.devices);
    expect(result.current.tailscaleWarnings).toEqual([]);
    expect(result.current.hosts.some((host) => host.host_id === tailscaleHostId("n-builder"))).toBe(true);
  });
});
