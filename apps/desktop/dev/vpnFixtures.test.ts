import { describe, expect, it } from "vitest";
import type { OpenvpnVpnConnectionInput, VpnStatus } from "../src/lib/types";
import { vpnUsage } from "../src/features/vpn/usage";
import { restoreWorkspace } from "../src/features/workspace/workspaceModel";
import { previewHostCatalog, previewSessions, previewWorkspace, routeDevelopmentSessions } from "./fixtures";
import { previewVpnMonitor, previewVpnSummary } from "./vpnFixtures";

describe("VPN sidebar previews", () => {
  const office: VpnStatus = {
    vpn_id: "office", connection_id: "office", state: "connected", running: true,
    endpoint: "sample-proxy", container_name: "sample-container",
  };

  it("routes the saved tab, live session and two preferred-method forwards through one profile", () => {
    const hosts = previewHostCatalog();
    const sessions = structuredClone(previewSessions);
    routeDevelopmentSessions(hosts, sessions, "office");
    const view = restoreWorkspace(previewWorkspace("vpn"), hosts);
    const target = view.tabs.find((tab) => tab.name === "api")?.target;
    expect(target).toMatchObject({ gateways: [{ kind: "vpn", vpn_connection_id: "office" }] });
    expect(sessions.find((item) => item.name === "api")?.target).toEqual(target);
    expect(vpnUsage(view.hosts, view.ssh_gateways, view.port_forwards).get("office")?.methods).toEqual([
      { host: "Development server", method: "SSH", forwards: ["API server", "PostgreSQL"] },
    ]);
  });

  it("retains the offline state through polls and restores fresh details on retry", () => {
    const snapshot = { supports_multiple: true, connections: [office] };
    const monitor = previewVpnMonitor("offline", snapshot);
    monitor.profilesLoaded();
    expect(monitor.status().discovery_warnings).toHaveLength(1);
    expect(monitor.status().connections[0]).toMatchObject({
      status_unavailable: true, state: "connected", endpoint: null,
    });
    monitor.profilesLoaded();
    expect(monitor.status()).toEqual(snapshot);
    expect(monitor.status().connections[0].endpoint).toBe("sample-proxy");
  });

  it("joins and leaves an existing shared runtime without replacing it", () => {
    const shared = { ...office, shared_container: true, locally_connected: false };
    const monitor = previewVpnMonitor("routes", { supports_multiple: true, connections: [shared] });
    const joined = monitor.interest(shared, true);
    expect(shared.locally_connected).toBe(true);
    expect(monitor.interest(shared, false)).toMatchObject({ ...office, locally_connected: false });
    expect(joined).toMatchObject({ ...office, locally_connected: true });
    expect(monitor.interest(office, false)).toBeUndefined();
  });

  it("lets a released proxy expire unless it was rejoined", () => {
    let now = 0;
    const local = { ...office, shared_container: true, locally_connected: true };
    const monitor = previewVpnMonitor("release", { supports_multiple: true, connections: [local] }, () => now);
    monitor.interest(local, false);
    now = 10_000;
    expect(monitor.status().connections[0]).toMatchObject({ locally_connected: false, running: true });
    monitor.interest(local, true);
    now = 16_000;
    expect(monitor.status().connections[0]).toMatchObject({ locally_connected: true, running: true });
    monitor.interest(local, false);
    now += 15_000;
    expect(monitor.status().connections).toEqual([]);
  });
});

describe("preview VPN summaries", () => {
  const profile: OpenvpnVpnConnectionInput = {
    provider: "openvpn", connection_id: "sample", name: "Lab", config: "client",
    replace_credentials: true, username: "sample", password: "fixture",
  };

  it("discards the imported configuration and credentials when saving OpenVPN", () => {
    expect(previewVpnSummary(profile, [])).toEqual({
      provider: "openvpn", connection_id: "sample", name: "Lab", has_credentials: true, credential_mode: "optional",
    });
  });

  it("keeps only the login mode when a saved file is reused or replaced", () => {
    const required = previewVpnSummary({ ...profile, config: "client\nauth-user-pass\n" }, []);
    const edit = { ...profile, config: null, username: null, password: null, replace_credentials: false };
    expect(previewVpnSummary(edit, [required])).toMatchObject({ credential_mode: "required", has_credentials: true });
    const inline = previewVpnSummary({
      ...edit, config: "client\n<auth-user-pass>\nsample\nfixture\n</auth-user-pass>\n", replace_credentials: true,
    }, [required]);
    expect(previewVpnSummary(edit, [inline])).toEqual({
      provider: "openvpn", connection_id: "sample", name: "Lab", has_credentials: false, credential_mode: "inline",
    });
  });

  it("preserves or clears credentials only for the edited OpenVPN profile", () => {
    const saved = [previewVpnSummary(profile, [])];
    const edit = { ...profile, config: null, username: null, password: null, replace_credentials: false };
    expect(previewVpnSummary(edit, saved)).toMatchObject({ has_credentials: true });
    expect(previewVpnSummary({ ...edit, replace_credentials: true }, saved)).toMatchObject({ has_credentials: false });
    expect(previewVpnSummary({ ...edit, connection_id: "other", config: "client" }, saved))
      .toMatchObject({ has_credentials: false });
  });

  it("keeps the password flag when editing a legacy OpenConnect profile", () => {
    const settings = {
      connection_id: "sample", name: "Lab", url: "https://vpn.example.test",
      username: "sample", auth_method: null, target_ip: null,
    };
    const saved = previewVpnSummary({ ...settings, password: "fixture" }, []);
    expect(saved).toEqual({ ...settings, has_password: true });
    expect(previewVpnSummary({ ...settings, provider: "openconnect", password: null }, [saved]))
      .toEqual({ ...settings, provider: "openconnect", has_password: true });
  });

  it("keeps Tailscale settings without adding a password flag", () => {
    const tailnet = {
      provider: "tailscale", connection_id: "sample", name: "Lab", hostname: null, accept_routes: true,
    } as const;
    expect(previewVpnSummary(tailnet, [])).toEqual(tailnet);
  });
});
