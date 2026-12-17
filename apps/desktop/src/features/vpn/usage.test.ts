import { describe, expect, it } from "vitest";
import type { SshGatewayRouteStep, WorkspaceHost, WorkspacePortForward } from "../../lib/types";
import { vpnUsage } from "./usage";

function host(host_id: string, gateway_route: SshGatewayRouteStep[]): WorkspaceHost {
  return {
    host_id, name: host_id, preferred_method_id: "ssh",
    connection_methods: [{
      method_id: "ssh", name: "SSH", target: { kind: "ssh", destination: host_id, gateway_route },
    }],
  };
}

const forward: WorkspacePortForward = {
  host_id: "build", name: "Web", forward_id: "web", enabled: true, bind_address: "127.0.0.1",
  local_port: 8080, remote_host: "localhost", remote_port: 80,
};
const edge = { gateway_id: "edge", name: "Edge", destination: "edge.test" };
const viaEdge = { gateway_id: edge.gateway_id, mode: "automatic" as const };
const via = (host_id: string) => ({ host_id, method_id: "ssh", mode: "automatic" as const });
const office = { vpn_connection_id: "office" };

describe("VPN profile dependencies", () => {
  it("includes local and legacy fields and assigns forwards to the preferred method only", () => {
    const build = host("build", [office]);
    build.connection_methods.push({
      method_id: "old", name: "Legacy", target: { kind: "ssh", destination: "old", vpn_connection_id: "legacy" },
    });
    const usage = vpnUsage([build, host("direct", [])], [], [forward, { ...forward, host_id: "direct", name: "Other" }]);
    expect([...usage.keys()]).toEqual(["office", "legacy"]);
    expect(usage.get("office")?.methods).toEqual([{ host: "build", method: "SSH", forwards: ["Web"] }]);
    expect(usage.get("legacy")?.methods).toEqual([{ host: "build", method: "Legacy", forwards: [] }]);
    expect(usage.get("office")?.owners.size).toBe(0);
    expect(usage.get("legacy")?.owners.size).toBe(0);
  });

  it("counts an inherited profile once per method and retains each remote prefix and identity", () => {
    const jump = host("jump", [viaEdge, office]);
    jump.expected_remote_info = { remote_id: "jump-pin", agent_version: "1" };
    const build = host("build", [via("jump"), office]);
    const usage = vpnUsage([jump, build], [edge], [forward]).get("office")!;
    expect(usage.methods).toEqual([
      { host: "jump", method: "SSH", forwards: [] },
      { host: "build", method: "SSH", forwards: ["Web"] },
    ]);
    expect([...usage.owners.values()]).toEqual([
      { name: "Edge", target: { kind: "ssh", destination: edge.destination, use_ssh_config_master: false } },
      { name: "jump", target: {
        kind: "ssh", destination: "jump", use_ssh_config_master: false, remote_info: jump.expected_remote_info,
        gateways: [{ ...edge, mode: "automatic" }, expect.objectContaining({ kind: "vpn", ...office })],
      } },
    ]);
  });

  it("retains references without offering remote actions for partially resolved routes", () => {
    const jump = host("jump", [viaEdge, office, via("missing")]);
    const build = host("build", [via("jump"), { vpn_connection_id: "inside" }]);
    const usage = vpnUsage([jump, build], [edge], [forward]);
    expect(usage.get("office")?.methods.map((item) => item.host)).toEqual(["jump", "build"]);
    expect(usage.get("inside")?.methods).toEqual([{ host: "build", method: "SSH", forwards: ["Web"] }]);
    expect(usage.get("office")?.owners.size).toBe(0);
    expect(usage.get("inside")?.owners.size).toBe(0);
  });

  it("stops at cycles and ignores empty profile references on a broken route", () => {
    const jump = host("jump", [via("build"), office]);
    const build = host("build", [via("jump"), { vpn_connection_id: " " }]);
    const usage = vpnUsage([jump, build], [], [forward]);
    expect([...usage.keys()]).toEqual(["office"]);
    expect(usage.get("office")?.methods.map((item) => item.host)).toEqual(["jump", "build"]);
    expect(usage.get("office")?.owners.size).toBe(0);
  });
});
