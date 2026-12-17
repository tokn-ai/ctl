import { describe, expect, it } from "vitest";
import type { VpnStatus } from "../../lib/types";
import { vpnActivity, vpnRouteDetail } from "./status";

function runtime(vpn_id: string, overrides: Partial<VpnStatus> = {}): VpnStatus {
  return {
    vpn_id, state: "connected", running: true, connection_id: null,
    endpoint: "socks5h://127.0.0.1:49152", container_name: "example-container", ...overrides,
  };
}

describe("VPN activity observations", () => {
  it("distinguishes confirmed empty inventory from unavailable empty inventory", () => {
    expect(vpnActivity([], new Set(), [])).toEqual({ state: "stopped", active_count: 0, inventory_incomplete: false });
    expect(vpnActivity([], new Set(), ["Container engine unavailable"])).toEqual({ state: "stopped", active_count: 0, inventory_incomplete: true });
  });

  it("keeps SSH choices consistent with the profile controls for shared, old, and incomplete inventories", () => {
    const connection = { provider: "openvpn" as const, name: "Office", connection_id: "work", has_credentials: false, credential_mode: "optional" as const };
    const observed = { status_loaded: true, supports_multiple: true, supported_providers: ["openvpn" as const],
      status_stale: false, discovery_warnings: [], uncertain_ids: new Set<string>() };
    const ready = runtime("owner-runtime", { provider: "openvpn", connection_id: "work" });
    expect(vpnRouteDetail(connection, [runtime("work")], "en", observed)).toBe("OpenVPN · Connect when needed");
    expect(vpnRouteDetail(connection, [ready], "en", observed)).toBe("Connected");
    expect(vpnRouteDetail(connection, [{ ...ready, locally_connected: false }], "en", observed)).toBe("Shared");
    expect(vpnRouteDetail(connection, [{ ...ready, endpoint: null }], "en", observed)).toBe("Status unavailable");
    expect(vpnRouteDetail(connection, [], "en", { ...observed, supports_multiple: false })).toBe("Status unavailable");
    expect(vpnRouteDetail(connection, [], "en", { ...observed, supported_providers: [] })).toBe("Status unavailable");
    expect(vpnRouteDetail(connection, [], "en", { ...observed, discovery_warnings: ["Partial"] })).toBe("Status unavailable");
    expect(vpnRouteDetail(connection, [ready], "en", { ...observed, discovery_warnings: ["Partial"] })).toBe("Connected");
  });

  it("counts confirmed shared VPNs while excluding retained uncertain states", () => {
    const statuses = [
      runtime("local", { shared_container: true, locally_connected: true }),
      runtime("shared", { shared_container: true, locally_connected: false }),
      runtime("unavailable", { status_unavailable: true }),
      runtime("cached"),
    ];
    expect(vpnActivity(statuses, new Set(["cached"]), [])).toEqual({ state: "connected", active_count: 2, inventory_incomplete: true });
    expect(vpnActivity(statuses.slice(2), new Set(["cached"]), [])).toEqual({ state: "stopped", active_count: 0, inventory_incomplete: true });
  });
});
