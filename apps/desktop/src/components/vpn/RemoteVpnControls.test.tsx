// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { connectVpn, openVpnSignIn, stopVpn, vpnStatus } from "../../lib/tauri";
import type { SshConnectionTarget, VpnConnection, VpnStatus } from "../../lib/types";
import { RemoteVpnControls } from "./RemoteVpnControls";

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
    expect(screen.getByRole("button", { name: "Join" })).toBeTruthy();
  });

  it("keeps browser sign-in scoped to the gateway and hides credentials in the UI", async () => {
    vi.mocked(vpnStatus).mockResolvedValue({ supports_multiple: true, supported_providers: ["tailscale"], connections: [] });
    vi.mocked(connectVpn).mockResolvedValue({
      ...shared, locally_connected: true, state: "starting", running: false, endpoint: null,
      auth_url: "https://login.tailscale.com/a/example",
    });
    const user = userEvent.setup();
    render(<RemoteVpnControls owner={owner} owner_label="Edge" connection={connection} />);
    await user.click(screen.getByRole("button", { name: "Check VPN status" }));
    await user.click(screen.getByRole("button", { name: "Connect" }));
    expect(screen.getByText("Sign-in required on Edge")).toBeTruthy();
    expect(screen.queryByText(/login.tailscale.com/)).toBeNull();
    expect(openVpnSignIn).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Sign in to VPN" }));
    expect(openVpnSignIn).toHaveBeenCalledExactlyOnceWith("runtime", owner);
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
