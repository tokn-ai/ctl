// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { connectVpn, openVpnSignIn, stopVpn, vpnStatus } from "../../lib/tauri";
import type { SshConnectionTarget, VpnConnection, VpnStatus } from "../../lib/types";
import { RemoteVpnControls } from "./RemoteVpnControls";
import { VpnConnectionDetails } from "./VpnConnectionDetails";
import { LOCAL_WSL_TARGET } from "../../features/targets/targets";

vi.mock("../../lib/tauri", () => ({ connectVpn: vi.fn(), openVpnSignIn: vi.fn(), stopVpn: vi.fn(), vpnStatus: vi.fn() }));
afterEach(() => { cleanup(); vi.resetAllMocks(); });

const owner: SshConnectionTarget = {
  kind: "ssh", destination: "gateway.example.test", use_ssh_config_master: false,
  remote_info: { remote_id: "gateway", agent_version: "0.1.0" },
};
const connection: VpnConnection = {
  provider: "tailscale", connection_id: "office", name: "Office", hostname: null, accept_routes: false,
};
const shared: VpnStatus = {
  provider: "tailscale", connection_id: "office", vpn_id: "runtime", state: "connected", running: true,
  endpoint: "socks5h://127.0.0.1:49152", container_name: "sample", shared_container: true, locally_connected: false,
};

describe("Gateway VPN actions", () => {
  it("checks the WSL helper on demand and binds a connect to the checked Linux account", async () => {
    const platform = vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
    try {
      const identity = { remote_id: "linux-account", agent_version: "0.2.0" };
      vi.mocked(vpnStatus).mockRejectedValueOnce(new Error("Install ctl-agent inside WSL"))
        .mockResolvedValue({ supports_multiple: true, supported_providers: ["tailscale"], connections: [], remote_info: identity });
      vi.mocked(connectVpn).mockResolvedValue({ ...shared, locally_connected: true });
      const user = userEvent.setup();
      render(<VpnConnectionDetails connection={connection} runtime={null} endpoint_id="local" can_copy={false} show_endpoint={false} />);
      expect(screen.getByText("Local WSL")).toBeTruthy();
      expect(vpnStatus).not.toHaveBeenCalled();
      await user.click(screen.getByRole("button", { name: "Check VPN status" }));
      expect(vpnStatus).toHaveBeenCalledExactlyOnceWith(LOCAL_WSL_TARGET);
      expect(screen.getByText("Install ctl-agent inside WSL")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Connect" })).toBeNull();
      await user.click(screen.getByRole("button", { name: "Check VPN status" }));
      await user.click(screen.getByRole("button", { name: "Connect" }));
      expect(connectVpn).toHaveBeenCalledExactlyOnceWith("office", { ...LOCAL_WSL_TARGET, remote_info: identity });
    } finally {
      platform.mockRestore();
    }
  });

  it.each([true, false])("offers explicit Connect then sign-in on the checked gateway (cold start %s)", async (cold) => {
    vi.mocked(vpnStatus).mockResolvedValue({
      supports_multiple: true, supported_providers: ["tailscale"], connections: [],
      remote_info: owner.remote_info, ...(cold ? { remote_daemon_stopped: true, discovery_warnings: ["Gateway daemon stopped"] } : {}),
    });
    vi.mocked(connectVpn).mockResolvedValue({
      ...shared, locally_connected: true, state: "starting", running: false, endpoint: null,
      auth_url: "https://login.tailscale.com/a/example",
    });
    const user = userEvent.setup();
    render(<RemoteVpnControls owner={{ ...owner, remote_info: undefined }} owner_label="Edge" connection={connection} />);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    if (cold) {
      expect(screen.getByText("Status unavailable on Edge")).toBeTruthy();
      expect(screen.getByRole("status").textContent).toContain("Gateway daemon stopped");
    } else expect(screen.getByText("Stopped on Edge")).toBeTruthy();
    expect(connectVpn).not.toHaveBeenCalled();
    expect(screen.getAllByRole("button")).toHaveLength(2);
    await user.click(screen.getByRole("button", { name: "Connect" }));
    expect(connectVpn).toHaveBeenCalledExactlyOnceWith("office", owner);
    expect(screen.queryByText(/Gateway daemon stopped/)).toBeNull();
    expect(screen.getByText("Sign-in required on Edge")).toBeTruthy();
    expect(screen.queryByText(/login.tailscale.com/)).toBeNull();
    expect(openVpnSignIn).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Sign in to VPN" }));
    expect(openVpnSignIn).toHaveBeenCalledExactlyOnceWith("runtime", owner);
  });

  it.each(["unverified", "unsupported", "incomplete"] as const)(
    "keeps Connect blocked after an %s gateway check", async (reason) => {
      vi.mocked(vpnStatus).mockResolvedValue({
        supports_multiple: true, supported_providers: reason === "unsupported" ? ["openconnect"] : ["tailscale"],
        connections: [], remote_daemon_stopped: reason !== "incomplete",
        discovery_warnings: [reason === "incomplete" ? "Inspection failed" : "Gateway daemon stopped"],
      });
      const gateway = reason === "unverified" ? { ...owner, remote_info: undefined } : owner;
      render(<RemoteVpnControls owner={gateway} owner_label="Edge" connection={connection} />);
      await userEvent.setup().click(screen.getByRole("button", { name: "Check VPN status" }));
      expect(screen.getByText("Status unavailable on Edge")).toBeTruthy();
      expect(screen.getAllByRole("button")).toHaveLength(1);
    },
  );

  it("rechecks the pinned account after a failed cold start before offering another action", async () => {
    const profile = { supports_multiple: true, supported_providers: ["tailscale" as const] };
    vi.mocked(vpnStatus)
      .mockResolvedValueOnce({ ...profile, remote_info: owner.remote_info, connections: [],
        remote_daemon_stopped: true, discovery_warnings: ["Gateway daemon stopped"] })
      .mockResolvedValueOnce({ ...profile, connections: [shared] });
    vi.mocked(connectVpn).mockRejectedValue(new Error("Could not start the gateway"));
    const user = userEvent.setup();
    render(<RemoteVpnControls owner={{ ...owner, remote_info: undefined }} owner_label="Edge" connection={connection} />);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    await user.click(screen.getByRole("button", { name: "Connect" }));
    expect(screen.getByRole("alert").textContent).toContain("Could not start the gateway");
    expect(screen.queryByText(/Gateway daemon stopped/)).toBeNull();
    expect(screen.getAllByRole("button")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(vpnStatus).toHaveBeenLastCalledWith(owner);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("button", { name: "Join" })).toBeTruthy();
  });

  it("never logs in on render and joins only after checking the verified gateway", async () => {
    vi.mocked(vpnStatus).mockResolvedValue({ supports_multiple: true, supported_providers: ["tailscale"], connections: [shared] });
    vi.mocked(connectVpn).mockResolvedValue({ ...shared, locally_connected: true });
    vi.mocked(stopVpn).mockResolvedValue(shared);
    const user = userEvent.setup();
    render(<RemoteVpnControls owner={owner} owner_label="Edge" connection={connection} />);
    expect(vpnStatus).not.toHaveBeenCalled();
    expect(screen.getAllByRole("button")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(vpnStatus).toHaveBeenCalledWith(owner);
    expect(screen.queryByRole("button", { name: "Disconnect VPN" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Join" }));
    expect(connectVpn).toHaveBeenCalledExactlyOnceWith("office", owner);
    await user.click(screen.getByRole("button", { name: "Disconnect VPN" }));
    expect(stopVpn).toHaveBeenCalledExactlyOnceWith("runtime", owner);
    expect(screen.getByText("Disconnected on Edge")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Join" })).toBeTruthy();
  });

  it("pins the checked account for actions on a standalone gateway", async () => {
    vi.mocked(vpnStatus).mockResolvedValue({
      supports_multiple: true, supported_providers: ["tailscale"], remote_info: owner.remote_info, connections: [shared],
    });
    vi.mocked(connectVpn).mockResolvedValue({ ...shared, locally_connected: true });
    const user = userEvent.setup();
    const gateway = { ...owner, remote_info: undefined };
    render(<RemoteVpnControls owner={gateway} owner_label="Edge" connection={connection} />);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(vpnStatus).toHaveBeenCalledWith(gateway);
    await user.click(screen.getByRole("button", { name: "Join" }));
    expect(connectVpn).toHaveBeenCalledExactlyOnceWith("office", owner);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(vpnStatus).toHaveBeenLastCalledWith(owner);
  });

  it("offers no start for unverified or ambiguous remote profiles", async () => {
    const snapshot = { supports_multiple: true, supported_providers: ["tailscale" as const] };
    vi.mocked(vpnStatus).mockResolvedValueOnce({ ...snapshot, connections: [] })
      .mockResolvedValueOnce({ ...snapshot, connections: [shared, { ...shared, vpn_id: "other" }] });
    const user = userEvent.setup();
    render(<RemoteVpnControls owner={{ ...owner, remote_info: undefined }} owner_label="Edge" connection={connection} />);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(screen.getByText(/verify its identity/)).toBeTruthy();
    expect(screen.getAllByRole("button")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    expect(screen.getByText("Status unavailable on Edge")).toBeTruthy();
    expect(screen.getAllByRole("button")).toHaveLength(1);
  });
});
