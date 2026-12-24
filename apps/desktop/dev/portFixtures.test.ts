import { describe, expect, it } from "vitest";
import { restoreWorkspace } from "../src/features/workspace/workspaceModel";
import type { LocalPortForward, SshConnectionTarget } from "../src/lib/types";
import { previewHostCatalog, previewSessions, previewWorkspace } from "./fixtures";
import { previewPorts } from "./portFixtures";

function sample(mode: string | null) {
  const workspace = previewWorkspace(mode === null ? "vpn" : "ports");
  const hosts = previewHostCatalog();
  const sessions = structuredClone(previewSessions);
  const ports = previewPorts(mode, workspace, hosts, sessions);
  const { targets, port_forwards } = restoreWorkspace(workspace, hosts);
  function host(host_id: string) {
    return targets.find((target): target is SshConnectionTarget =>
      target.kind === "ssh" && target.host_id === host_id)!;
  }
  for (const rule of port_forwards) {
    if (rule.enabled) ports.configure(host(rule.host_id), rule, true, rule.host_id === "preview-dev");
  }
  return { ports, dev: host("preview-dev"), staging: host("preview-staging"), port_forwards, sessions };
}

const web: LocalPortForward = {
  forward_id: "sample-web", bind_address: "127.0.0.1", local_port: 5173, remote_host: "localhost", remote_port: 5173,
};

describe("Ports previews", () => {
  it("recovers Tailscale discovery without starting the stopped rule", () => {
    const { ports, staging } = sample("tailscale-recovery");
    expect(ports.devices().state).toBe("error");
    expect(ports.devices().devices[0].node_id).toBe("sample-staging");
    expect(ports.list(staging)).toEqual([]);
  });

  it("restores a remote listener without restarting the local forward or changing its last use", () => {
    const { ports, dev } = sample("service-stopped");
    const before = ports.list(dev);
    const db = before.find((item) => item.forward.local_port === 5432)!;
    expect(db.state).toBe("active");
    expect(db.last_used_at_ms).toBeGreaterThan(0);
    const visible = () => ports.listeners(dev).listeners.some((item) => item.port === 5432);
    expect(visible()).toBe(false);
    expect(visible()).toBe(true);
    expect(ports.list(dev)).toEqual(before);
    expect(ports.configure(dev, db.forward, false, true).last_used_at_ms).toBe(db.last_used_at_ms);
  });

  it("keeps a stopped saved rule and never adds the CLI listener to the workspace", () => {
    const { ports, dev, staging, port_forwards } = sample("overview");
    expect(port_forwards.map(({ name }) => name)).toEqual(["API server", "PostgreSQL", "Metrics"]);
    expect(ports.list(staging)).toEqual([]);
    expect(ports.list({ ...dev, host_id: "other-alias" })).toEqual([]);
    expect(ports.list({ ...dev, destination: "dev-lan" })).toEqual([]);
    const entries = ports.list(dev);
    expect(entries).toHaveLength(3);
    expect(entries.every(({ state }) => state === "active")).toBe(true);
    const redis = entries.find(({ forward }) => forward.local_port === 16379)!.forward;
    expect(ports.configure(dev, redis, false, true)).toMatchObject({ state: "waiting_for_authentication", message: null });
    expect(ports.list(dev)).toHaveLength(2);
    expect(ports.check(redis.local_port).available).toBe(true);
    expect(port_forwards).toHaveLength(3);
  });

  it("starts empty and retains new listeners through status checks independently of workspace writes", () => {
    const { ports, dev, port_forwards } = sample("empty");
    expect(port_forwards).toEqual([]);
    expect(ports.list(dev)).toEqual([]);
    const started = ports.configure(dev, web, true, true);
    expect(started.state).toBe("active");
    expect(ports.list(dev)).toEqual([started]);
    expect(ports.configure(dev, web, true, true)).toEqual(started);
    expect(ports.list(dev)).toEqual([started]);
  });

  it("reserves only overlapping active protocols across hosts, including both sides of Any", () => {
    const { ports, dev, staging } = sample("empty");
    expect(ports.check(3000).available).toBe(false);
    expect(ports.check(3000, "any").available).toBe(false);
    expect(ports.check(3000, "udp").available).toBe(true);
    ports.configure(dev, web, true, true);
    const udp = { ...web, forward_id: "sample-udp", protocol: "udp" as const };
    expect(ports.configure(staging, udp, true, true).state).toBe("active");
    const both = { ...web, forward_id: "sample-both", protocol: "any" as const };
    expect(ports.configure(dev, both, true, true).state).toBe("error");
    ports.configure(dev, web, false, true);
    expect(ports.check(web.local_port).available).toBe(true);
    expect(ports.check(web.local_port, "any").available).toBe(false);
    ports.configure(staging, udp, false, true);
    expect(ports.configure(dev, both, true, true).state).toBe("active");
    expect(ports.check(web.local_port, "udp").available).toBe(false);
    expect(ports.check(web.local_port).available).toBe(false);
  });

  it("preserves ownership after a failed stop and allows retry of a failed start", () => {
    const { ports, dev, port_forwards } = sample("recovery");
    const [api, db] = port_forwards;
    expect(ports.list(dev)).toContainEqual(expect.objectContaining({ state: "error" }));
    expect(() => ports.configure(dev, api, false, true)).toThrow("still active");
    expect(ports.check(api.local_port).available).toBe(false);
    ports.configure(dev, api, false, true);
    expect(ports.check(api.local_port).available).toBe(true);
    expect(ports.configure(dev, db, true, true).state).toBe("active");
    expect(ports.list(dev).every(({ state }) => state === "active")).toBe(true);
  });

  it("waits for SSH, activates on connect and releases the binding on disconnect", () => {
    const { ports, staging } = sample("recovery");
    expect(ports.list(staging)[0].state).toBe("waiting_for_authentication");
    ports.connectionChanged(staging, true);
    expect(ports.list(staging)[0].state).toBe("active");
    expect(ports.check(9090).available).toBe(false);
    ports.connectionChanged(staging, false);
    expect(ports.list(staging)[0].state).toBe("waiting_for_authentication");
    expect(ports.check(9090).available).toBe(true);
  });

  it("recovers a failed Development status check without changing the listeners", () => {
    const { ports, dev, staging } = sample("offline");
    expect(ports.list(staging)).toEqual([]);
    expect(() => ports.list(dev)).toThrow("did not respond");
    expect(ports.list(dev)).toHaveLength(3);
  });

  it("keeps Windows manual and offers distinct TCP and UDP choices on Development", () => {
    const { ports, dev, staging, sessions } = sample("windows");
    expect(staging.remote_platform).toBe("windows");
    expect(sessions.find(({ session_id }) => session_id === "staging-shell")?.target).toMatchObject({ remote_platform: "windows" });
    expect(() => ports.listeners(staging)).toThrow("manual TCP");
    expect(() => ports.configure(staging, { ...web, protocol: "udp" }, true, true)).toThrow("TCP");
    expect(ports.configure(staging, web, true, true).state).toBe("active");
    expect(ports.listeners(dev).listeners.filter(({ port }) => port === 5353).map(({ protocol }) => protocol)).toEqual(["tcp", "udp"]);
  });

  it("does not add the CLI listener or port conflict to other views", () => {
    const { ports, dev, staging } = sample(null);
    expect(ports.list(dev)).toHaveLength(2);
    expect(ports.check(3000).available).toBe(true);
    expect(staging.remote_platform).toBeUndefined();
  });
});
