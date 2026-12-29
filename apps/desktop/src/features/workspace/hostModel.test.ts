import { describe, expect, it, vi } from "vitest";
import type {
  RemoteIdentity,
  LegacyWorkspaceDocument,
  WorkspaceHost,
  WorkspaceSshGateway,
} from "../../lib/types";
import { LOCAL_TARGET, LOCAL_WSL_TARGET, localTargets, sessionKey, targetKey, targetLabel } from "../targets/targets";
import {
  hostCatalogDocument,
  hostFromTarget,
  hostTarget,
  restoreWorkspace,
  updateHostSettings,
  workspaceDocument,
} from "./workspaceModel";

const remote_info: RemoteIdentity = {
  remote_id: "machine-identity",
  agent_version: "0.1.0",
};
const gateway: WorkspaceSshGateway = {
  gateway_id: "edge",
  name: "Edge",
  destination: "edge.example",
};

function host(): WorkspaceHost {
  return {
    host_id: "build-machine",
    name: "Build machine",
    remote_info,
    preferred_method_id: "lan",
    connection_methods: [
      {
        method_id: "lan",
        name: "Office network",
        target: { kind: "ssh", destination: "build.local", user: "alice" },
      },
      {
        method_id: "gateway",
        name: "Via edge",
        target: {
          kind: "ssh",
          destination: "build.internal",
          hostname: "10.0.0.5",
          user: "alice",
          gateway_route: [{ gateway_id: "edge", mode: "native_only" }],
        },
      },
    ],
  };
}

function document(): LegacyWorkspaceDocument {
  return {
    schema_version: 7,
    workspace_id: "default",
    hosts: [hostFromTarget({ kind: "local" }), host()],
    ssh_gateways: [gateway],
    sessions: [{
      host_id: "build-machine",
      session_id: "shell",
      name: "Build",
      last_known_cwd: "/work",
      last_known_cwd_display: "~/work",
    }],
    tabs: [{ kind: "session", host_id: "build-machine", session_id: "shell" }],
    active_tab: { kind: "session", host_id: "build-machine", session_id: "shell" },
    task_references: [{
      host_id: "build-machine",
      task_id: "job",
      definition_id: null,
      applied_revision: null,
      is_default: false,
    }],
    port_forwards: [{
      host_id: "build-machine",
      forward_id: "http",
      name: "Preview",
      enabled: true,
      bind_address: "127.0.0.1",
      local_port: 8080,
      remote_host: "127.0.0.1",
      remote_port: 80,
    }],
  };
}

describe("host identity and connection methods", () => {
  it("restores local-wsl tabs and forwards separately from local without saving an SSH host", () => {
    vi.stubGlobal("navigator", { platform: "Win32" });
    try {
      const saved = document();
      const session = saved.sessions[0];
      saved.sessions = ["local", "local-wsl"].map((host_id) => ({ ...session, host_id }));
      saved.tabs = saved.sessions.map(({ host_id, session_id }) => ({ kind: "session", host_id, session_id }));
      saved.active_tab = saved.tabs[1];
      saved.port_forwards![0].host_id = "local-wsl";
      const view = restoreWorkspace(saved);
      expect(view.targets.slice(0, 2)).toEqual([LOCAL_TARGET, LOCAL_WSL_TARGET]);
      expect(view.hosts[1].connection_methods).toEqual([]);
      expect(view.tabs.map((tab) => tab.target)).toEqual(localTargets());
      expect(sessionKey(view.tabs[0])).not.toBe(sessionKey(view.tabs[1]));
      expect(view.active_tab_key).toBe(sessionKey(view.tabs[1]));
      const catalog = hostCatalogDocument(view);
      expect(catalog.hosts.map(({ host_id }) => host_id)).toEqual(["build-machine"]);
      const restored = restoreWorkspace(workspaceDocument(view), catalog);
      expect(restored.targets[1]).toEqual(LOCAL_WSL_TARGET);
      expect(restored.port_forwards[0].host_id).toBe("local-wsl");
      expect(restored.active_tab_key).toBe(view.active_tab_key);
      vi.stubGlobal("navigator", { platform: "Linux x86_64" });
      expect(localTargets()).toEqual([LOCAL_TARGET]);
      const away = restoreWorkspace(workspaceDocument(view), catalog);
      expect(away.tabs[1].target).toMatchObject({ kind: "ssh", unavailable: expect.any(String) });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it.each([1, 2, 3, 4, 5, 6] as const)("migrates schema %s without changing host or session identity", (schema_version) => {
    const legacy: LegacyWorkspaceDocument = {
      ...document(),
      schema_version,
      hosts: [
        { host_id: "local", target: { kind: "local" } },
        {
          host_id: "build-machine",
          target: {
            kind: "ssh",
            destination: "old-alias",
            hostname: "10.0.0.5",
            user: "alice",
            port: 2222,
            identity_file: "~/.ssh/build",
            remote_info,
          },
        },
      ],
    };
    const view = restoreWorkspace(legacy);
    const saved = workspaceDocument(view);

    expect(saved.schema_version).toBe(10);
    expect(hostCatalogDocument(view).hosts[0]).toEqual({
      host_id: "build-machine",
      name: "old-alias",
      remote_info,
      preferred_method_id: "default",
      connection_methods: [{
        method_id: "default",
        name: "SSH",
        target: {
          kind: "ssh",
          destination: "old-alias",
          hostname: "10.0.0.5",
          user: "alice",
          port: 2222,
          identity_file: "~/.ssh/build",
        },
      }],
    });
    expect(saved.sessions).toEqual(legacy.sessions);
    expect(saved.tabs).toEqual(legacy.tabs);
    expect(saved.active_tab).toEqual(legacy.active_tab);
    expect(saved.task_references).toEqual(legacy.task_references);
    expect(saved.port_forwards).toEqual(legacy.port_forwards);
  });

  it("resolves the preferred method by default and another only by explicit selection", () => {
    const saved_host = host();
    const preferred = hostTarget(saved_host, [gateway]);
    const selected = hostTarget(saved_host, [gateway], "gateway");

    expect(preferred).toMatchObject({
      host_id: "build-machine", host_name: "Build machine", method_id: "lan",
      destination: "build.local", remote_info,
    });
    expect(preferred).not.toHaveProperty("gateways");
    expect(selected).toMatchObject({
      host_id: "build-machine", host_name: "Build machine", method_id: "gateway",
      destination: "build.internal", remote_info,
      gateways: [{ ...gateway, mode: "native_only" }],
    });
    expect(targetKey(selected)).toBe(targetKey(preferred));
    expect(saved_host.preferred_method_id).toBe("lan");
    expect(() => hostTarget(saved_host, [gateway], "removed")).toThrow("Choose a connection method");
    expect(() => hostTarget({ ...saved_host, preferred_method_id: "removed" }, [gateway])).toThrow("Choose a connection method");
  });

  it("restores the Windows platform from a saved SSH alias", () => {
    const saved_host = host();
    saved_host.connection_methods[0].target = { kind: "ssh", destination: "build", remote_platform: "windows" };
    const aliases = [{ destination: "build" }];
    const view = restoreWorkspace(document(), { schema_version: 1, hosts: [saved_host], ssh_gateways: [gateway] }, aliases);
    const catalog = hostCatalogDocument(view);
    expect(catalog.hosts[0].connection_methods[0]).toMatchObject({
      ssh_config_alias: "build", target: { destination: "build", remote_platform: "windows" },
    });
    const restored = restoreWorkspace(workspaceDocument(view), catalog, aliases);
    expect(restored.targets.find((target) => targetKey(target) === "host:build-machine")).toMatchObject({
      ssh_config_alias: "build", remote_platform: "windows", remote_info,
    });
    expect(restored.sessions[0].target).toMatchObject({ remote_platform: "windows" });
  });

  it("keeps active transports and references when host settings are renamed or edited", () => {
    const before = restoreWorkspace(document());
    const updated_host = {
      ...before.hosts[1],
      name: "Production builder",
      preferred_method_id: "gateway",
      connection_methods: before.hosts[1].connection_methods.map((method) => method.method_id === "lan"
        ? { ...method, target: { ...method.target, destination: "changed.local" } }
        : method),
    };
    const after = updateHostSettings(before, updated_host);

    expect(after.targets[1]).toMatchObject({
      destination: "build.local", method_id: "lan", host_name: "Production builder",
    });
    expect(after.sessions[0].target).toEqual(after.targets[1]);
    expect(after.tabs[0].target).toEqual(after.targets[1]);
    expect(targetLabel(after.targets[1])).toBe("Production builder");
    expect(sessionKey(after.sessions[0])).toBe(sessionKey(before.sessions[0]));
    expect(after.active_tab_key).toBe(before.active_tab_key);
    expect(after.tab_order).toEqual(before.tab_order);
    expect(after.shell_states).toEqual(before.shell_states);
    expect(after.task_references).toEqual(before.task_references);
    expect(after.port_forwards).toEqual(before.port_forwards);
    expect(before.hosts[1].name).toBe("Build machine");
    expect(hostCatalogDocument(after).hosts[0]).toEqual({ ...updated_host, source: undefined });
    expect(restoreWorkspace(workspaceDocument(after), hostCatalogDocument(after)).targets[1]).toMatchObject({
      method_id: "gateway", destination: "build.internal", host_name: "Production builder",
    });
  });

  it("persists every method without duplicating runtime identity or resolved gateway details", () => {
    const view = restoreWorkspace(document());
    view.hosts[1].connection_methods[1].target = {
      ...view.hosts[1].connection_methods[1].target,
      host_id: "runtime-host",
      host_name: "Runtime label",
      method_id: "runtime-method",
      remote_info,
      gateways: [{ ...gateway, mode: "native_only" }],
    };

    const saved = workspaceDocument(view);
    const catalog = hostCatalogDocument(view);
    expect(catalog.hosts[0]).toEqual(host());
    expect(catalog.ssh_gateways).toEqual([gateway]);
    expect(saved).not.toHaveProperty("hosts");
    expect(saved).not.toHaveProperty("ssh_gateways");
    expect(restoreWorkspace(saved, catalog).hosts[1]).toEqual({ ...catalog.hosts[0], source: "saved", expected_remote_info: remote_info });
  });

  it("keeps a missing gateway route unavailable while restoring the workspace", () => {
    expect(hostTarget(host(), [], "gateway")).toMatchObject({ unavailable: expect.stringContaining("gateway for this connection method is missing") });
    const restored = restoreWorkspace({
      ...document(),
      hosts: [{ ...host(), preferred_method_id: "gateway" }],
      ssh_gateways: [],
    });
    expect(restored.targets[1]).toMatchObject({ unavailable: expect.stringContaining("gateway for this connection method is missing") });
    expect(restored.targets[1]).not.toHaveProperty("gateways");
  });

  it("rejects settings changes for a removed host", () => {
    const view = restoreWorkspace(document());
    expect(() => updateHostSettings(view, { ...host(), host_id: "removed" }))
      .toThrow("no longer in the workspace");
  });
});
