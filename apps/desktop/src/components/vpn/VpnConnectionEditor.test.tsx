// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import { validateOpenvpnProfile, beginVpnEnrollment, cancelVpnEnrollment, openVpnSignIn, vpnEnrollmentStatus } from "../../lib/tauri";
import type { VpnConnection, VpnEnrollmentSnapshot } from "../../lib/types";
import { VpnConnectionEditor } from "./VpnConnectionEditor";

const connection: VpnConnection = {
  connection_id: "work", name: "Work", url: "https://vpn.example.test", username: "example-user",
  has_password: true, auth_method: "example-method", target_ip: "192.0.2.10",
};
afterEach(cleanup);

describe("VPN connection editor", () => {
  it("remounts private fields when switching providers and keeps the connection name", async () => {
    const user = userEvent.setup();
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={vi.fn()} on_close={vi.fn()} />);
    const provider = screen.getByRole("combobox", { name: "Provider" });
    await user.type(screen.getByLabelText("Name"), "Lab");
    const server = screen.getByLabelText("VPN server");
    await user.type(server, "vpn.example.test");
    await user.type(screen.getByLabelText("Username"), "first");
    await user.type(screen.getByLabelText("Password"), "draft");
    await user.selectOptions(provider, "openvpn");
    expect(screen.getByLabelText(/OpenVPN configuration/)).not.toBe(server);
    expect(screen.getByLabelText("Name")).toHaveProperty("value", "Lab");
    expect(screen.getByLabelText("Username")).toHaveProperty("value", "");
    expect(screen.getByLabelText("Password")).toHaveProperty("value", "");
    await user.type(screen.getByLabelText("Username"), "second");
    await user.selectOptions(provider, "openconnect");
    expect(screen.getByLabelText("Username")).toHaveProperty("value", "first");
    expect(screen.getByLabelText("Password")).toHaveProperty("value", "");
    await user.selectOptions(provider, "openvpn");
    expect(screen.getByLabelText("Username")).toHaveProperty("value", "");
  });

  it("saves entered settings and clears the masked draft before the request finishes", async () => {
    const user = userEvent.setup();
    let finish!: (saved: boolean) => void;
    const on_save = vi.fn(() => new Promise<boolean>((resolve) => { finish = resolve; }));
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    await user.type(screen.getByLabelText("Name"), "Work");
    await user.type(screen.getByLabelText("VPN server"), "vpn.example.test");
    await user.type(screen.getByLabelText("Username"), "example-user");
    const password = screen.getByLabelText("Password") as HTMLInputElement;
    expect(password.type).toBe("password");
    await user.type(password, "example-password");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledWith(expect.objectContaining({
      name: "Work", url: "vpn.example.test", username: "example-user", password: "example-password",
      auth_method: null, target_ip: null,
    }));
    expect(password.value).toBe("");
    finish(true);
    await waitFor(() => expect(on_save).toHaveBeenCalledOnce());
  });

  it("edits summaries without fetching a secret and preserves a blank existing password", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    render(<VpnConnectionEditor connection={connection} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe("");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledWith({
      provider: "openconnect", connection_id: "work", name: "Work", url: "https://vpn.example.test", username: "example-user",
      password: null, auth_method: "example-method", target_ip: "192.0.2.10",
    });
  });

  it("requires a new password and validates an optional connectivity address", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    render(<VpnConnectionEditor connection={{ ...connection, has_password: false }} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toBe("Enter your password.");
    expect(screen.getByLabelText("Password").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByLabelText("Password").getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
    await user.type(screen.getByLabelText("Password"), "example-password");
    fireEvent.change(screen.getByLabelText("Connectivity check target"), { target: { value: "192.0.2.999" } });
    await user.click(screen.getByRole("button", { name: "Hide advanced options" }));
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toContain("valid IPv4");
    expect(screen.getByLabelText("Connectivity check target").getAttribute("aria-invalid")).toBe("true");
    expect(on_save).not.toHaveBeenCalled();
  });

  it("clears a canceled draft and requires re-entry after a failed password update", async () => {
    const user = userEvent.setup();
    const on_close = vi.fn();
    const on_save = vi.fn().mockResolvedValue(false);
    render(<VpnConnectionEditor connection={connection} saving={false} error="Unable to save" on_save={on_save} on_close={on_close} />);
    const password = screen.getByLabelText("Password") as HTMLInputElement;
    await user.type(password, "replacement-example");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    await screen.findByText("Re-enter the password before retrying the save.");
    expect(password.value).toBe("");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledOnce();
    expect(screen.getByRole("alert").textContent).toBe("Enter your password.");
    await user.type(password, "draft-to-discard");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(password.value).toBe("");
    expect(on_close).toHaveBeenCalledOnce();
  });
});

it("requires explicit reload after a concurrent change and keeps the edited draft until then", async () => {
  const user = userEvent.setup();
  const on_reload = vi.fn();
  const props = { connection: { provider: "openvpn" as const, connection_id: "office", name: "Office", has_credentials: false, credential_mode: "optional" as const },
    saving: false, error: null, on_save: vi.fn(), on_close: vi.fn(), on_reload };
  const { rerender } = render(<VpnConnectionEditor {...props} />);
  await user.type(screen.getByLabelText("Name"), " draft");
  rerender(<VpnConnectionEditor {...props} changed />);
  expect(screen.getByLabelText("Name")).toHaveProperty("value", "Office draft");
  expect(screen.getByRole("button", { name: "Save connection" })).toHaveProperty("disabled", true);
  await user.click(screen.getByRole("button", { name: "Reload saved settings" }));
  expect(on_reload).toHaveBeenCalledOnce();
  expect(props.on_save).not.toHaveBeenCalled();
});

describe("OpenVPN connection editor", () => {
  it("validates the selected file before save, reads it again on submit and clears the password field", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "openvpn");
    await user.type(screen.getByLabelText("Name"), "Office VPN");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toBe("Choose an OpenVPN configuration file.");

    const config = "client\ndev tun\nremote vpn.example.test 1194\n";
    const file = new File([config], "test.ovpn");
    const read = vi.fn().mockResolvedValue(config);
    Object.defineProperty(file, "text", { value: read });
    await user.upload(screen.getByLabelText(/OpenVPN configuration/), file);
    expect(validateOpenvpnProfile).toHaveBeenCalledExactlyOnceWith(config);
    expect(read).toHaveBeenCalledOnce();
    await user.type(screen.getByLabelText("Username"), "example-user");
    const password = screen.getByLabelText("Password") as HTMLInputElement;
    await user.type(password, "example-password");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(read).toHaveBeenCalledTimes(2);
    expect(on_save).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      provider: "openvpn", name: "Office VPN", config, replace_credentials: true,
      username: "example-user", password: "example-password",
    }));
    expect(password.value).toBe("");
    expect(screen.queryByText(config)).toBeNull();
  });

  it("rejects invalid configuration on selection and adjusts credential fields for the replacement file", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "openvpn");
    await user.type(screen.getByLabelText("Name"), "Office VPN");
    const upload = async (text: string) => {
      const file = new File([text], "sample.ovpn");
      Object.defineProperty(file, "text", { value: async () => text });
      await user.upload(screen.getByLabelText(/OpenVPN configuration/), file);
    };
    vi.mocked(validateOpenvpnProfile).mockRejectedValueOnce({ code: "vpn_connections_invalid", message: "Unsupported option at line 4." });
    await upload("invalid");
    expect(screen.getByRole("alert").textContent).toContain("line 4");
    expect(screen.getByRole("button", { name: "Save connection" })).toHaveProperty("disabled", true);
    vi.mocked(validateOpenvpnProfile).mockResolvedValueOnce({ credentials: "required" });
    await upload("required");
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toContain("Enter your username");
    expect(on_save).not.toHaveBeenCalled();
    await user.type(screen.getByLabelText("Password"), "sample-password");
    vi.mocked(validateOpenvpnProfile).mockResolvedValueOnce({ credentials: "inline" });
    await upload("with-inline-login");
    expect(screen.queryByLabelText("Password")).toBeNull();
    expect(screen.queryByLabelText("Username")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledWith(expect.objectContaining({
      config: "with-inline-login", username: null, password: null, replace_credentials: true,
    }));
  });

  it("preserves existing settings unless credential removal is chosen", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    const openvpn: VpnConnection = { provider: "openvpn", connection_id: "office", name: "Office VPN", has_credentials: true, credential_mode: "optional" };
    render(<VpnConnectionEditor connection={openvpn} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    expect(screen.queryByLabelText("Username")).toBeNull();
    expect(screen.queryByLabelText("Password")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenLastCalledWith({
      provider: "openvpn", connection_id: "office", name: "Office VPN", config: null,
      replace_credentials: false, username: null, password: null,
    });
    await user.click(screen.getByRole("checkbox", { name: "Change saved username and password" }));
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenLastCalledWith(expect.objectContaining({
      config: null, replace_credentials: true, username: null, password: null,
    }));
  });

  it("keeps an inline login when abandoning a replacement without losing the edited name", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    const saved: VpnConnection = {
      provider: "openvpn", connection_id: "office", name: "Office", has_credentials: false, credential_mode: "inline",
    };
    render(<VpnConnectionEditor connection={saved} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    expect(screen.getByText(/saved file includes login credentials/)).toBeTruthy();
    expect(screen.queryByLabelText("Username")).toBeNull();
    await user.type(screen.getByLabelText("Name"), " VPN");
    const picker = screen.getByLabelText<HTMLInputElement>(/OpenVPN configuration/);
    const file = new File(["client\nauth-user-pass"], "replacement.ovpn");
    Object.defineProperty(file, "text", { value: async () => "client\nauth-user-pass" });
    vi.mocked(validateOpenvpnProfile).mockResolvedValueOnce({ credentials: "required" });
    await user.upload(picker, file);
    await user.type(screen.getByLabelText("Username"), "temporary");
    await user.type(screen.getByLabelText("Password"), "fixture");
    await user.upload(picker, new File([], "invalid.ovpn"));
    expect(screen.getByRole("alert").textContent).toContain("24 KiB");
    await user.click(screen.getByRole("button", { name: "Keep saved configuration" }));
    expect(picker.value).toBe("");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByLabelText("Password")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledExactlyOnceWith({
      provider: "openvpn", name: "Office VPN", connection_id: "office",
      config: null, username: null, password: null, replace_credentials: false,
    });
  });

  it("prevents removing a required login and lets the user keep it without re-entering it", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    const saved: VpnConnection = {
      provider: "openvpn", connection_id: "office", name: "Office", has_credentials: true, credential_mode: "required",
    };
    render(<VpnConnectionEditor connection={saved} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    const change = screen.getByRole("checkbox", { name: "Change saved username and password" });
    await user.click(change);
    expect(screen.queryByText(/Leave both fields blank/)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toContain("Enter your username");
    expect(on_save).not.toHaveBeenCalled();
    await user.click(change);
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      config: null, username: null, password: null, replace_credentials: false,
    }));
  });

  it("rejects oversized files without trying to read them", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn();
    const openvpn: VpnConnection = { provider: "openvpn", connection_id: "office", name: "Office VPN", has_credentials: false, credential_mode: "optional" };
    render(<VpnConnectionEditor connection={openvpn} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    const file = new File([new Uint8Array(24 * 1024 + 1)], "test.ovpn");
    const read = vi.fn();
    Object.defineProperty(file, "text", { value: read });
    await user.upload(screen.getByLabelText(/OpenVPN configuration/), file);
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(screen.getByRole("alert").textContent).toContain("24 KiB");
    expect(read).not.toHaveBeenCalled();
    expect(on_save).not.toHaveBeenCalled();
  });

  it("discards an in-flight import when the editor is removed", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn();
    const { unmount } = render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "openvpn");
    await user.type(screen.getByLabelText("Name"), "Office VPN");
    const config = "client\ndev tun\nremote vpn.example.test 1194\n";
    const file = new File([config], "test.ovpn");
    let finish!: (config: string) => void;
    const reading = new Promise<string>((resolve) => { finish = resolve; });
    Object.defineProperty(file, "text", { value: () => reading });
    await user.upload(screen.getByLabelText(/OpenVPN configuration/), file);
    expect(screen.getByRole("button", { name: "Reading configuration…" })).toBeTruthy();
    unmount();
    finish(config);
    await reading;
    expect(on_save).not.toHaveBeenCalled();
  });
});


vi.mock("../../lib/tauri", () => ({
  validateOpenvpnProfile: vi.fn().mockResolvedValue({ credentials: "optional" }),
  beginVpnEnrollment: vi.fn(), cancelVpnEnrollment: vi.fn(), openVpnSignIn: vi.fn(), vpnEnrollmentStatus: vi.fn(),
}));
const enrollment: VpnEnrollmentSnapshot = {
  enrollment_id: "draft-one", connection_id: "native-generated-id", error: null,
  status: { provider: "tailscale", vpn_id: "native-generated-id", connection_id: "native-generated-id", state: "starting", running: false,
    endpoint: null, container_name: null, auth_url: "https://login.tailscale.com/a/example" },
};
beforeEach(() => {
  vi.mocked(beginVpnEnrollment).mockReset().mockResolvedValue(enrollment);
  vi.mocked(vpnEnrollmentStatus).mockReset().mockResolvedValue(enrollment);
  vi.mocked(openVpnSignIn).mockReset().mockResolvedValue(undefined);
  vi.mocked(cancelVpnEnrollment).mockReset().mockResolvedValue(undefined);
});

describe("Tailscale connection editor", () => {
  it.each(["Close", "Escape"])("dismisses a failed engine with %s even if cleanup cannot check inventory", async (action) => {
    const user = userEvent.setup();
    const failed = { ...enrollment, status: { ...enrollment.status, auth_url: null, status_unavailable: true },
      error: { code: "vpn_failed", message: "Docker or Podman is unavailable." } };
    vi.mocked(beginVpnEnrollment).mockResolvedValue({ ...enrollment, status: { ...enrollment.status, auth_url: null } });
    vi.mocked(vpnEnrollmentStatus).mockResolvedValue(failed);
    vi.mocked(cancelVpnEnrollment).mockRejectedValue({ code: "vpn_cleanup_pending", message: "Inventory unavailable." });
    function Editor() {
      const [open, setOpen] = useState(true);
      return open ? <VpnConnectionEditor connection={null} saving={false} error={null} on_save={vi.fn()}
        on_close={() => setOpen(false)} enrollment_supported /> : null;
    }
    render(<Editor />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "tailscale");
    await user.type(screen.getByLabelText("Name"), "Tailnet");
    const start = screen.getByRole("button", { name: "Sign in with Tailscale" });
    await user.click(start);
    start.blur();
    fireEvent(window, new Event("focus"));
    await screen.findByText(failed.error.message);
    if (action === "Escape") await user.keyboard("{Escape}");
    else await user.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(cancelVpnEnrollment).toHaveBeenCalledExactlyOnceWith("draft-one"));
    expect(openVpnSignIn).not.toHaveBeenCalled();
  });

  it("signs in before saving, freezes settings, and confirms the authenticated account", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn();
    const on_save_enrollment = vi.fn().mockResolvedValue(true);
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={on_save} on_close={vi.fn()} enrollment_supported on_save_enrollment={on_save_enrollment} />);
    expect((screen.getByRole("combobox", { name: "Provider" }) as HTMLSelectElement).value).toBe("openconnect");
    await user.type(screen.getByLabelText("Password"), "discarded-example");
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "tailscale");
    expect(screen.queryByLabelText("Password")).toBeNull();
    expect(screen.queryByLabelText("VPN server")).toBeNull();
    expect(screen.queryByLabelText("Device name in Tailscale")).toBeNull();
    await user.type(screen.getByLabelText("Name"), "Tailnet");
    await user.click(screen.getByRole("button", { name: "Advanced options" }));
    expect((screen.getByLabelText("Device name in Tailscale") as HTMLInputElement).placeholder).toBe("Assigned automatically");
    await user.type(screen.getByLabelText("Device name in Tailscale"), "ctmux-work");
    expect((screen.getByRole("checkbox", { name: /Accept subnet routes/ }) as HTMLInputElement).checked).toBe(false);
    await user.click(screen.getByRole("checkbox", { name: /Accept subnet routes/ }));
    await user.click(screen.getByRole("button", { name: "Sign in with Tailscale" }));
    expect(beginVpnEnrollment).toHaveBeenCalledExactlyOnceWith({ name: "Tailnet", hostname: "ctmux-work", accept_routes: true });
    expect(openVpnSignIn).toHaveBeenCalledExactlyOnceWith("native-generated-id");
    expect(on_save).not.toHaveBeenCalled();
    expect(on_save_enrollment).not.toHaveBeenCalled();
    expect((screen.getByLabelText("Name") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByLabelText("Device name in Tailscale") as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByRole("button", { name: "Open browser" })).toBeTruthy();
    vi.mocked(vpnEnrollmentStatus).mockResolvedValue({ ...enrollment, status: { ...enrollment.status, state: "connected", running: true,
      auth_url: null, endpoint: "socks5h://127.0.0.1:49152", username: "sample@example.test", tailnet: "example.test", hostname: "ctmux-work" } });
    fireEvent(window, new Event("focus"));
    expect(await screen.findByText("Signed in to Tailscale")).toBeTruthy();
    expect(screen.queryByText(/Sign in with your Tailscale account/)).toBeNull();
    expect(screen.queryByText(/Your connection appears in the VPN list/)).toBeNull();
    expect(screen.getByText("sample@example.test")).toBeTruthy();
    expect(screen.getByText("example.test")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save_enrollment).toHaveBeenCalledExactlyOnceWith("draft-one", "Tailnet");
    expect(on_save).not.toHaveBeenCalled();
  });

  it("keeps existing Tailscale settings editable without a new enrollment", async () => {
    const user = userEvent.setup();
    const on_save = vi.fn().mockResolvedValue(true);
    const tailscale: VpnConnection = { provider: "tailscale", connection_id: "tailnet", name: "Tailnet", hostname: null, accept_routes: false };
    render(<VpnConnectionEditor connection={tailscale} saving={false} error={null} on_save={on_save} on_close={vi.fn()} />);
    expect(screen.queryByText(/Sign in with your Tailscale account/)).toBeNull();
    expect((screen.getByRole("combobox", { name: /Provider/ }) as HTMLSelectElement).disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Save connection" }));
    expect(on_save).toHaveBeenCalledWith(tailscale);
    expect(beginVpnEnrollment).not.toHaveBeenCalled();
  });

  it("rejects invalid device names before starting and explains the field", async () => {
    const user = userEvent.setup();
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={vi.fn()} on_close={vi.fn()} enrollment_supported />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "tailscale");
    await user.type(screen.getByLabelText("Name"), "Tailnet");
    await user.click(screen.getByRole("button", { name: "Advanced options" }));
    expect(screen.getByText(/Leave blank for ctmux to choose one/)).toBeTruthy();
    await user.type(screen.getByLabelText("Device name in Tailscale"), "invalid host");
    await user.click(screen.getByRole("button", { name: "Sign in with Tailscale" }));
    expect(screen.getByRole("alert").textContent).toContain("device name");
    expect(beginVpnEnrollment).not.toHaveBeenCalled();
  });

  it("explains unsupported daemons before a new enrollment", async () => {
    const user = userEvent.setup();
    render(<VpnConnectionEditor connection={null} saving={false} error={null} on_save={vi.fn()} on_close={vi.fn()} />);
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "tailscale");
    expect(screen.getByRole("alert").textContent).toContain("Update and restart ctld");
    expect((screen.getByRole("button", { name: "Sign in with Tailscale" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
