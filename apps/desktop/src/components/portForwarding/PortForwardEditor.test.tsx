// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { checkLocalPort, listRemoteListeners } from "../../lib/tauri";
import { LOCAL_WSL_TARGET } from "../../features/targets/targets";
import type { LocalPortAvailability, PortForwardTarget, SshConnectionTarget, WorkspacePortForward } from "../../lib/types";
import { PortForwardEditor } from "./PortForwardEditor";

vi.mock("../../lib/tauri", () => ({ checkLocalPort: vi.fn(), listRemoteListeners: vi.fn() }));

const host: SshConnectionTarget = { kind: "ssh", host_id: "remote", destination: "example" };
const saved: WorkspacePortForward = {
  forward_id: "database", host_id: "remote", name: "Database", enabled: false,
  bind_address: "127.0.0.1", local_port: 15432, remote_host: "db.example", remote_port: 5432,
};

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(checkLocalPort).mockImplementation(async (port) => ({ port, available: true, message: null }));
  vi.mocked(listRemoteListeners).mockResolvedValue({ listeners: [], warnings: [] });
});
afterEach(cleanup);

function editor(forward?: WorkspacePortForward, target: PortForwardTarget = host) {
  const onSave = vi.fn(async (_rule: WorkspacePortForward, _start: boolean) => {});
  const onDiscover = vi.fn(async () => target);
  const onCancel = vi.fn();
  const onUpdateAgent = vi.fn();
  const user = userEvent.setup();
  const view = render(<PortForwardEditor {...{ forward, target, onSave, onDiscover, onCancel, onUpdateAgent }} />);
  return { user, onSave, onDiscover, onCancel, onUpdateAgent, ...view };
}

const input = (name: string) => screen.getByRole<HTMLInputElement>("textbox", { name });
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const protocol = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Protocol" });

describe("PortForwardEditor", () => {
  it("creates a named loopback rule with only the remote port and Enter, without probing SSH", async () => {
    const { user, onSave, onDiscover } = editor();
    expect(document.activeElement).toBe(input("Remote port"));
    await user.keyboard("5173");
    expect(input("Local port").placeholder).toBe("5173");
    expect(input("Name").placeholder).toBe("Port 5173");
    expect(screen.getByText("127.0.0.1:5173")).toBeTruthy();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onSave).toHaveBeenCalledExactlyOnceWith({
      forward_id: expect.any(String), host_id: "remote", name: "Port 5173", enabled: false, protocol: "tcp",
      bind_address: "127.0.0.1", local_port: 5173, remote_host: "127.0.0.1", remote_port: 5173,
    }, true));
    expect(onDiscover).not.toHaveBeenCalled();
    expect(listRemoteListeners).not.toHaveBeenCalled();
  });

  it("keeps an edited rule's identity, explicit local port and name", async () => {
    const { user, onSave } = editor(saved);
    expect(input("Remote host").value).toBe("db.example");
    await user.clear(input("Remote port"));
    await user.type(input("Remote port"), "5433");
    await user.click(button("Save stopped"));
    expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...saved, remote_port: 5433, protocol: "tcp" }, false);
  });

  it("permits a stopped save on a busy local port and checks an override before starting", async () => {
    vi.mocked(checkLocalPort).mockImplementation(async (port) => ({ port, available: port !== 3000, message: null }));
    const { user, onSave } = editor();
    await user.type(input("Remote port"), "3000");
    await user.click(button("Save and start"));
    expect(await screen.findByText("Local port 3000 is already in use.")).toBeTruthy();
    expect(button("Save and start").disabled).toBe(true);
    expect(onSave).not.toHaveBeenCalled();
    await user.click(button("Save stopped"));
    expect(onSave).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ local_port: 3000, enabled: false }), false);
    await user.type(input("Local port"), "3001");
    await user.click(button("Save and start"));
    expect(onSave).toHaveBeenLastCalledWith(expect.objectContaining({ remote_port: 3000, local_port: 3001 }), true);
  });

  it("ignores a stale local binding result after switching protocols", async () => {
    let finish!: (value: LocalPortAvailability) => void;
    vi.mocked(checkLocalPort).mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    const { user } = editor(saved);
    await waitFor(() => expect(checkLocalPort).toHaveBeenCalledWith(15432, "tcp"));
    await user.selectOptions(protocol(), "udp");
    expect(await screen.findByText("Available")).toBeTruthy();
    await act(async () => finish({ port: 15432, available: false, message: null }));
    expect(button("Save and start").disabled).toBe(false);
    expect(screen.getByText("Available")).toBeTruthy();
  });

  it("retries unavailable local checks and does not overlap pending saves", async () => {
    // The debounced check may run before the first click on a busy machine.
    vi.mocked(checkLocalPort).mockRejectedValue(new Error("Unavailable"));
    const { user, onSave } = editor();
    await user.type(input("Remote port"), "7000");
    await user.click(button("Save and start"));
    expect(await screen.findByText(/Could not check this port/)).toBeTruthy();
    expect(onSave).not.toHaveBeenCalled();
    vi.mocked(checkLocalPort).mockResolvedValue({ port: 7000, available: true, message: null });
    let finish!: () => void;
    onSave.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    await user.click(button("Save and start"));
    expect(button("Saving…").disabled).toBe(true);
    fireEvent.submit(input("Remote port").form!);
    expect(onSave).toHaveBeenCalledTimes(1);
    await act(async () => finish());
  });

  it("preserves the draft and its ID after a rejected save and supports cancellation", async () => {
    const { user, onSave, onCancel } = editor();
    onSave.mockRejectedValueOnce(new Error("Host verification failed"));
    await user.type(input("Remote port"), "5432");
    await user.type(input("Name"), "Reporting");
    await user.click(button("Save stopped"));
    expect((await screen.findByRole("alert")).textContent).toContain("Host verification failed");
    expect(input("Name").value).toBe("Reporting");
    await user.click(button("Save stopped"));
    expect(onSave.mock.calls[1]).toEqual(onSave.mock.calls[0]);
    await user.click(button("Cancel"));
    expect(onCancel).toHaveBeenCalledOnce();
  });

  it.each([
    ["Remote port", "0"], ["Remote port", "65536"], ["Remote port", "1e3"], ["Local port", "3.5"],
    ["Remote host", "bad host"], ["Remote host", "好".repeat(86)], ["Name", "a\u007fb"], ["Name", "好".repeat(43)],
  ])("rejects invalid %s input before saving and focuses the field", async (field, raw) => {
    const { user, onSave } = editor(saved);
    fireEvent.change(input(field), { target: { value: raw } });
    await user.click(button("Save stopped"));
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(document.activeElement).toBe(input(field));
    expect(input(field).getAttribute("aria-invalid")).toBe("true");
    expect(onSave).not.toHaveBeenCalled();
  });

  it("saves a TCP rule for local-wsl without SSH discovery or a Linux helper", async () => {
    const { user, onSave, onDiscover } = editor(undefined, LOCAL_WSL_TARGET);
    expect(protocol().value).toBe("tcp");
    expect(screen.queryByText(/requires ctl-agent/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Choose listener" })).toBeNull();
    await user.keyboard("8080{Enter}");
    await waitFor(() => expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      host_id: "local-wsl", remote_port: 8080, protocol: "tcp",
    }), true));
    expect(onDiscover).not.toHaveBeenCalled();
    expect(listRemoteListeners).not.toHaveBeenCalled();
  });

  it.each(["udp", "any"])("explains the Local WSL helper requirement for %s", async (value) => {
    const { user, onSave } = editor(undefined, LOCAL_WSL_TARGET);
    await user.keyboard("5353");
    await user.selectOptions(protocol(), value);
    expect(screen.getByText(/UDP requires ctl-agent in the default WSL distribution/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Choose listener" })).toBeNull();
    await user.click(button("Save stopped"));
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      host_id: "local-wsl", protocol: value, remote_port: 5353,
    }), false);
  });

  it("offers manual TCP forwarding only on a Windows host", () => {
    editor(undefined, { ...host, remote_platform: "windows" });
    expect(protocol().value).toBe("tcp");
    expect(screen.queryByRole("option", { name: "UDP" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Choose listener" })).toBeNull();
    expect(listRemoteListeners).not.toHaveBeenCalled();
  });
});

describe("remote listener picker", () => {
  it("verifies the host on demand and distinguishes TCP, UDP, legacy and wildcard listeners", async () => {
    const verified = { ...host, remote_info: { remote_id: "sample", agent_version: "1" } };
    vi.mocked(listRemoteListeners).mockResolvedValue({
      listeners: [
        { bind_address: "::", port: 8080 },
        { bind_address: "0.0.0.0", port: 5353, protocol: "udp" },
        { bind_address: "0.0.0.0", port: 5353, protocol: "tcp" },
        { bind_address: "127.0.0.1", port: 4000 },
        { bind_address: "192.0.2.1", port: 4001 },
      ],
      warnings: ["Partial listener list"],
    });
    const { user, onSave, onDiscover } = editor();
    onDiscover.mockResolvedValue(verified);
    await user.click(button("Choose listener"));
    expect(listRemoteListeners).toHaveBeenCalledExactlyOnceWith(verified);
    expect(screen.getByText("Partial listener list")).toBeTruthy();
    expect(button(/0.0.0.0:5353.*TCP/)).toBeTruthy();
    expect(button(/4000.*Loopback/)).toBeTruthy();
    expect(button(/4001.*Specific interface/)).toBeTruthy();
    await user.click(button(/0.0.0.0:5353.*UDP.*All interfaces/));
    expect(input("Remote host").value).toBe("127.0.0.1");
    expect(input("Remote port").value).toBe("5353");
    expect(protocol().value).toBe("udp");
    expect(document.activeElement).toBe(input("Local port"));
    await user.selectOptions(protocol(), "any");
    await waitFor(() => expect(checkLocalPort).toHaveBeenCalledWith(5353, "any"));
    await user.click(button("Save stopped"));
    expect(onSave).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ protocol: "any", local_port: 5353 }), false);
    await user.click(button("Choose listener"));
    await user.click(button(/\[::\]:8080.*TCP/));
    expect(input("Remote host").value).toBe("::1");
    expect(protocol().value).toBe("tcp");
  });

  it("lets the user retry a failed verification and update an old remote agent", async () => {
    const { user, onDiscover, onUpdateAgent } = editor();
    await user.type(input("Remote port"), "8080");
    await user.type(input("Name"), "Portal");
    onDiscover.mockRejectedValueOnce(new Error("SSH unavailable"));
    vi.mocked(listRemoteListeners).mockRejectedValueOnce({ code: "ctl_agent_update_required", message: "outdated" });
    await user.click(button("Choose listener"));
    expect(listRemoteListeners).not.toHaveBeenCalled();
    await user.click(button("Retry listener scan"));
    expect(screen.queryByText("No visible TCP/UDP listeners.")).toBeNull();
    await user.click(button("Update remote components"));
    expect(onUpdateAgent).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      remote_host: "127.0.0.1", protocol: "tcp", remote_port: "8080", local_port: "", name: "Portal",
    }));
  });

  it("does not start a scan after dismissing a pending host check with Escape", async () => {
    const { user, onDiscover, onCancel } = editor();
    let finish!: (target: SshConnectionTarget) => void;
    onDiscover.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    await user.click(button("Choose listener"));
    await user.keyboard("{Escape}");
    await act(async () => finish(host));
    expect(listRemoteListeners).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(button("Choose listener"));
    expect(onCancel).not.toHaveBeenCalled();
  });
});
