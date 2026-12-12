// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SshConnectionTarget, SshPrompt, WorkspaceHost } from "../../lib/types";
import { cancelSshProbe, updateComponents, restartRemoteCtmux, checkRemoteCtmuxRestart, probeSshHost, respondSshPrompt } from "../../lib/tauri";
import { hostTarget } from "../../features/workspace/workspaceModel";
import { ConnectHostFlow } from "./ConnectHostFlow";

vi.mock("../../lib/tauri", async (original) => ({
  ...(await original<object>()),
  checkComponentUpdates: vi.fn(async () => ({ default_channel: "nightly", local_development: false, catalog: null, error: null })),
  probeSshHost: vi.fn(),
  cancelSshProbe: vi.fn(),
  respondSshPrompt: vi.fn(),
  updateComponents: vi.fn(),
  cancelComponentUpdate: vi.fn(async () => undefined),
  restartRemoteCtmux: vi.fn(),
  checkRemoteCtmuxRestart: vi.fn(),
}));

const remoteInfo = { remote_id: "builder-account", agent_version: "0.1.0" };
const host: WorkspaceHost = {
  host_id: "builder",
  name: "Builder",
  preferred_method_id: "office",
  remote_info: remoteInfo,
  connection_methods: [
    { method_id: "home", name: "Home", target: { kind: "ssh", destination: "builder-home", hostname: "10.0.0.2" } },
    { method_id: "office", name: "Office", ssh_config_alias: "builder-office", target: { kind: "ssh", destination: "builder-office" } },
  ],
};
const target = hostTarget(host, [], "home") as SshConnectionTarget;

beforeEach(() => {
  vi.mocked(checkRemoteCtmuxRestart).mockReset().mockResolvedValue({ ...remoteInfo, ctmux_restart_supported: true });
  vi.mocked(restartRemoteCtmux).mockReset().mockResolvedValue({ terminated_sessions: 2 });
  vi.mocked(probeSshHost).mockReset().mockResolvedValue(remoteInfo);
  vi.mocked(cancelSshProbe).mockReset().mockResolvedValue(undefined);
  vi.mocked(respondSshPrompt).mockReset().mockResolvedValue(undefined);
  vi.mocked(updateComponents).mockReset().mockResolvedValue([{
    host_index: 0, state: "complete", error: null,
    result: { package: "full_bundle", bundle_id: "test", target_triple: "x86_64-unknown-linux-musl", services_preserved: true },
  }]);
});
afterEach(cleanup);

function setup(overrides: Partial<Parameters<typeof ConnectHostFlow>[0]> = {}) {
  const onClose = vi.fn();
  const onConnected = vi.fn();
  const props = { suggestions: [], warning: null, target, host, onClose, onConnected, ...overrides };
  const view = render(<StrictMode><ConnectHostFlow {...props} /></StrictMode>);
  return { ...view, props, onClose, onConnected, user: userEvent.setup() };
}

function methodFilter() {
  return screen.getByRole("combobox", { name: "Filter connection methods" });
}

async function installAndReconnect(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "Update" }));
  await user.click(await screen.findByRole("button", { name: "Done" }));
  await user.click(screen.getByRole("option", { name: "Connect" }));
}

describe("connection method selection", () => {
  it("starts the only saved method once without a confirmation", async () => {
    const onlyHost = { ...host, connection_methods: [host.connection_methods[1]] };
    const { onClose, onConnected } = setup({ host: onlyHost });
    expect(screen.getByRole("dialog", { name: "Connecting to host" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Connect" })).toBeNull();
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(hostTarget(onlyHost, []), expect.any(String), expect.any(Function));
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(hostTarget(onlyHost, []));
  });

  it("selects the preferred method first even when the last used route was different", async () => {
    const { user, onClose } = setup();
    expect(probeSshHost).not.toHaveBeenCalled();
    const preferred = screen.getByRole("option", { name: /Office/, selected: true });
    expect(screen.getAllByRole("option")[0]).toBe(preferred);
    expect(preferred.textContent).toContain("Preferred");
    expect(document.activeElement).toBe(methodFilter());
    expect(methodFilter().getAttribute("aria-activedescendant")).toBe(preferred.id);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(hostTarget(host, []), expect.any(String), expect.any(Function));
  });

  it("connects an alternate immediately without changing the preferred method", async () => {
    const before = structuredClone(host);
    const { user, onClose } = setup();
    await user.click(screen.getByRole("option", { name: /Home/ }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
    expect(host).toEqual(before);
  });

  it("moves the selection with arrows and connects the highlighted method on Enter", async () => {
    const { user, onClose } = setup();
    await user.keyboard("{ArrowDown}");
    const alternate = screen.getByRole("option", { name: /Home/, selected: true });
    expect(document.activeElement).toBe(methodFilter());
    expect(methodFilter().getAttribute("aria-activedescendant")).toBe(alternate.id);
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("filters by method name and endpoint together before connecting the matching route", async () => {
    const { user, onClose } = setup();
    await user.type(methodFilter(), "0.2 HoMe");
    expect(screen.getAllByRole("option")).toHaveLength(1);
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("matches the resolved gateway label without displaying its endpoint", async () => {
    const [home, office] = host.connection_methods;
    const { user } = setup({
      host: { ...host, connection_methods: [
        home,
        { ...office, target: { ...office.target, gateway_route: [{ gateway_id: "edge", mode: "automatic" }] } },
      ] },
      gateways: [{ gateway_id: "edge", name: "North edge", destination: "private-hop.invalid" }],
    });
    await user.type(methodFilter(), "North Office");
    const option = screen.getByRole("option", { name: /Office.*Via North edge/, selected: true });
    expect(option.outerHTML).not.toContain("private-hop.invalid");
    expect(screen.getAllByRole("option")).toHaveLength(1);
    expect(probeSshHost).not.toHaveBeenCalled();
  });

  it("shows only the requested terms when matching a hidden SSH alias", async () => {
    const [home, office] = host.connection_methods;
    const { user } = setup({ host: { ...host, connection_methods: [
      { ...home, ssh_config_alias: "private-vector-route" }, office,
    ] } });
    await user.type(methodFilter(), "VeCtor");
    const match = screen.getByRole("option", { name: /Home/, selected: true });
    expect(match.textContent).toContain("VeCtor");
    expect(match.outerHTML).not.toMatch(/private|vector-route/i);
    expect(screen.queryByRole("option", { name: /Office/ })).toBeNull();
    expect(probeSshHost).not.toHaveBeenCalled();
  });

  it("skips the preferred method when its gateway cannot be resolved", async () => {
    const [home, office] = host.connection_methods;
    const { user, onClose } = setup({ host: { ...host, connection_methods: [
      home,
      { ...office, target: { ...office.target, gateway_route: [{ gateway_id: "removed", mode: "automatic" }] } },
    ] } });
    const disabled = screen.getByRole("option", { name: /Office/ });
    expect(disabled).toHaveProperty("disabled", true);
    expect(disabled.textContent).toContain("Unavailable");
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
    const search = methodFilter();
    await user.type(search, "Office");
    expect(search.hasAttribute("aria-activedescendant")).toBe(false);
    await user.keyboard("{ArrowDown}{Enter}");
    await user.click(screen.getByRole("option", { name: /Office/ }));
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.clear(search);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("uses an explicitly selected method without showing another picker", async () => {
    const { onClose } = setup({ selected_method_id: "home" });
    expect(screen.getByRole("dialog", { name: "Connecting to host" })).toBeTruthy();
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("cancels method selection without contacting any host", async () => {
    const { user, onClose } = setup();
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledOnce();
    expect(probeSshHost).not.toHaveBeenCalled();
  });

  it.each([
    { host: { ...host, connection_methods: [] }, message: "no connection methods" },
    { selected_method_id: "removed", message: "no longer saved" },
    { host: { ...host, source: "unavailable" as const }, message: "Restore its saved definition" },
    { host: undefined, target: { ...target, unavailable: "The SSH alias was removed." }, message: "SSH alias was removed" },
    { host: { ...host, connection_methods: [{ ...host.connection_methods[0], target: { ...target, unavailable: "The device is offline." } }] }, message: "device is offline" },
    { host: { ...host, connection_methods: [{ ...host.connection_methods[0], target: { ...target, gateway_route: [{ gateway_id: "removed", mode: "automatic" as const }] } }] }, message: "gateway for this connection method is missing" },
  ])("blocks unavailable routes before a probe ($message)", async ({ message, ...overrides }) => {
    const { user, onClose } = setup(overrides);
    expect(screen.getByRole("alert").textContent).toContain(message);
    await act(async () => { await Promise.resolve(); });
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: "Close" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("does not probe a method removed while its picker is open", async () => {
    const { rerender, props, user } = setup();
    rerender(<StrictMode><ConnectHostFlow {...props} host={{ ...host, connection_methods: [] }} /></StrictMode>);
    expect(screen.queryByRole("option", { name: /Office/ })).toBeNull();
    await user.keyboard("{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
  });

  it.each(["edit", "arrow", "click"])("requires a fresh choice by %s when only a different method remains", async (action) => {
    const { rerender, props, user, onClose } = setup();
    const remaining = { ...host, preferred_method_id: "home", connection_methods: [host.connection_methods[0]] };
    rerender(<StrictMode><ConnectHostFlow {...props} host={remaining} /></StrictMode>);
    expect(methodFilter().hasAttribute("aria-activedescendant")).toBe(false);
    await user.keyboard("{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    if (action === "click") await user.click(screen.getByRole("option", { name: /Home/ }));
    else await user.keyboard(action === "edit" ? "Ho{Enter}" : "{ArrowDown}{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
  });

  it("waits for a new choice when the selected method becomes unavailable", async () => {
    const [home, office] = host.connection_methods;
    const { rerender, props, user } = setup();
    const updated = { ...host, connection_methods: [
      home, { ...office, target: { ...office.target, unavailable: "Offline" } },
    ] };
    rerender(<StrictMode><ConnectHostFlow {...props} host={updated} /></StrictMode>);
    expect(methodFilter().hasAttribute("aria-activedescendant")).toBe(false);
    await user.keyboard("{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
  });

  it("does not fall back to the previous target when the host disappears during selection", async () => {
    const { rerender, props, user, onConnected } = setup();
    await user.type(methodFilter(), "Office");
    rerender(<StrictMode><ConnectHostFlow {...props} host={undefined} /></StrictMode>);
    await user.keyboard("{Enter}");
    expect(probeSshHost).not.toHaveBeenCalled();
    expect(onConnected).not.toHaveBeenCalled();
  });

  it("answers authentication and can cancel without accepting a late success", async () => {
    let showPrompt!: (prompt: SshPrompt) => void;
    let finish!: (identity: typeof remoteInfo) => void;
    vi.mocked(probeSshHost).mockImplementationOnce((_target, _attempt, prompt) => {
      showPrompt = prompt;
      return new Promise((resolve) => { finish = resolve; });
    });
    const { user, onClose, onConnected } = setup({ host: { ...host, connection_methods: [host.connection_methods[0]] } });
    await waitFor(() => expect(probeSshHost).toHaveBeenCalledOnce());
    await act(async () => showPrompt({ prompt_id: "password", kind: "secret", message: "Password:" }));
    await user.type(screen.getByLabelText("SSH response"), "secret{Enter}");
    expect(respondSshPrompt).toHaveBeenCalledWith(expect.any(String), "password", "secret");
    await user.keyboard("{Escape}");
    await act(async () => finish(remoteInfo));
    expect(cancelSshProbe).toHaveBeenCalledExactlyOnceWith(vi.mocked(probeSshHost).mock.calls[0][1]);
    expect(onClose).toHaveBeenCalledOnce();
    expect(onConnected).not.toHaveBeenCalled();
  });

  it("keeps the automatically selected method while a catalog refresh adds another route", async () => {
    let finish!: (identity: typeof remoteInfo) => void;
    vi.mocked(probeSshHost).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const onlyHost = { ...host, connection_methods: [host.connection_methods[0]] };
    const { rerender, props, onConnected } = setup({ host: onlyHost });
    await waitFor(() => expect(probeSshHost).toHaveBeenCalledOnce());
    rerender(<StrictMode><ConnectHostFlow {...props} host={host} /></StrictMode>);
    expect(screen.getByRole("dialog", { name: "Connecting to host" })).toBeTruthy();
    expect(cancelSshProbe).not.toHaveBeenCalled();
    await act(async () => finish(remoteInfo));
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(target);
    expect(probeSshHost).toHaveBeenCalledOnce();
  });

  it("keeps a failed route selected for an explicit retry", async () => {
    vi.mocked(probeSshHost).mockRejectedValueOnce(new Error("Connection refused"));
    const { user, onClose } = setup();
    await user.click(screen.getByRole("option", { name: /Home/ }));
    expect((await screen.findByRole("alert")).textContent).toBe("Connection refused");
    expect(screen.queryByRole("option", { name: /Office/ })).toBeNull();
    expect(screen.queryByRole("option", { name: /Update remote components/ })).toBeNull();
    await user.click(screen.getByRole("option", { name: "Retry" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(probeSshHost).toHaveBeenCalledTimes(2);
    expect(vi.mocked(probeSshHost).mock.calls.map(([candidate]) => candidate)).toEqual([target, target]);
  });

  async function failChosenMethod() {
    vi.mocked(probeSshHost).mockRejectedValueOnce(new Error("Connection refused"));
    const flow = setup();
    await flow.user.type(methodFilter(), "DiReCt");
    await flow.user.click(screen.getByRole("option", { name: /Home/ }));
    await screen.findByRole("alert");
    return flow;
  }

  it("identifies the failed method and restores the search before connecting a different route", async () => {
    const { user, onConnected, onClose } = await failChosenMethod();
    const description = screen.getByRole("dialog").querySelector(".quick-input-description");
    expect(description?.textContent).toContain("Home");
    expect(description?.textContent).toContain(target.hostname);
    await user.click(screen.getByRole("option", { name: /Choose another method/ }));
    const search = methodFilter();
    expect(document.activeElement).toBe(search);
    expect(search).toHaveProperty("value", "DiReCt");
    const selected = screen.getByRole("option", { name: /Home/, selected: true });
    expect(search.getAttribute("aria-activedescendant")).toBe(selected.id);
    expect(probeSshHost).toHaveBeenCalledOnce();
    expect(onClose).not.toHaveBeenCalled();
    expect(host.preferred_method_id).toBe("office");
    await user.keyboard("{ArrowUp}{Enter}");
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    const office = hostTarget(host, [], "office");
    expect(vi.mocked(probeSshHost).mock.calls.map(([candidate]) => candidate)).toEqual([target, office]);
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(office);
    expect(host.preferred_method_id).toBe("office");
  });

  it.each(["pinned", "automatic"])("does not offer method switching after a failed %s connection", async (choice) => {
    vi.mocked(probeSshHost).mockRejectedValueOnce(new Error("Connection refused"));
    const { rerender, props } = setup(choice === "pinned"
      ? { selected_method_id: "office" }
      : { host: { ...host, connection_methods: [host.connection_methods[1]] } });
    await screen.findByRole("alert");
    expect(screen.queryByRole("option", { name: /Choose another method/ })).toBeNull();
    rerender(<StrictMode><ConnectHostFlow {...props} host={host} /></StrictMode>);
    expect(screen.getByRole("option", { name: "Retry" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Choose another method/ })).toBeNull();
    expect(probeSshHost).toHaveBeenCalledOnce();
  });

  it("requires a new choice when the failed method disappears before returning to the picker", async () => {
    const { user, rerender, props, onClose } = await failChosenMethod();
    const remaining = { ...host, connection_methods: [host.connection_methods[1]] };
    rerender(<StrictMode><ConnectHostFlow {...props} host={remaining} /></StrictMode>);
    await user.click(screen.getByRole("option", { name: /Choose another method/ }));
    expect(methodFilter()).toHaveProperty("value", "DiReCt");
    expect(methodFilter().hasAttribute("aria-activedescendant")).toBe(false);
    expect(screen.getByRole("option", { name: /Office/, selected: false })).toBeTruthy();
    await user.keyboard("{Enter}");
    expect(probeSshHost).toHaveBeenCalledOnce();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("does not retry when an interrupted route reappears during a refresh", async () => {
    const { user, rerender, props } = await failChosenMethod();
    const remaining = { ...host, connection_methods: [host.connection_methods[1]] };
    rerender(<StrictMode><ConnectHostFlow {...props} host={remaining} /></StrictMode>);
    expect(screen.getByRole("dialog", { name: "Connection unavailable" })).toBeTruthy();
    rerender(<StrictMode><ConnectHostFlow {...props} host={host} /></StrictMode>);
    await act(async () => { await Promise.resolve(); });
    expect(probeSshHost).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("option", { name: "Choose another method" }));
    expect(screen.getByRole("option", { name: /Home/, selected: true })).toBeTruthy();
    expect(probeSshHost).toHaveBeenCalledOnce();
  });

  it("preserves the exact running route for an explicit remote component update", async () => {
    const running = { ...target, hostname: "old-running-address" };
    const { user, onClose } = setup({ target: running, updateRequired: true });
    expect(screen.getByRole("dialog", { name: "Update remote components" })).toBeTruthy();
    expect(probeSshHost).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(updateComponents).toHaveBeenCalledExactlyOnceWith({ targets: [running], attempt_id: expect.any(String), options: { package: "full_bundle", source: { kind: "automatic" } } }, expect.any(Function), expect.any(Function));
    expect(probeSshHost).toHaveBeenCalledExactlyOnceWith(running, expect.any(String), expect.any(Function));
  });
  it("offers an explicit component update for a protocol mismatch, then verifies the same route", async () => {
    vi.mocked(probeSshHost).mockRejectedValueOnce({
      code: "protocol_version_mismatch",
      message: "client requested protocol version 10; this daemon supports 9",
    });
    const { user, onClose, onConnected } = setup({ selected_method_id: "home" });
    expect((await screen.findByRole("alert")).textContent).toContain("this daemon supports 9");
    expect(updateComponents).not.toHaveBeenCalled();
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(updateComponents).toHaveBeenCalledExactlyOnceWith({ targets: [target], attempt_id: expect.any(String), options: { package: "full_bundle", source: { kind: "automatic" } } }, expect.any(Function), expect.any(Function));
    expect(vi.mocked(probeSshHost).mock.calls.map(([candidate]) => candidate)).toEqual([target, target]);
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(target);
  });

  it("explains a still-running incompatible daemon after installation instead of offering repeated updates", async () => {
    vi.mocked(probeSshHost).mockRejectedValue({
      code: "protocol_version_mismatch",
      message: "client requested protocol version 10; this daemon supports 9",
    });
    const { user, onClose, onConnected } = setup({ selected_method_id: "home" });
    await user.click(await screen.findByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await screen.findByRole("dialog", { name: "Force restart remote ctmux?" });
    expect(restartRemoteCtmux).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Not now" }));
    expect(screen.queryByRole("option", { name: /Update remote components/ })).toBeNull();
    expect(updateComponents).toHaveBeenCalledOnce();
    expect(onClose).not.toHaveBeenCalled();
    expect(onConnected).not.toHaveBeenCalled();
    vi.mocked(probeSshHost).mockResolvedValue(remoteInfo);
    await user.click(screen.getByRole("option", { name: "Retry" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(target);
  });

  it("restarts only after confirmation and verifies the same route afterward", async () => {
    vi.mocked(probeSshHost).mockRejectedValueOnce({ code: "protocol_version_mismatch", message: "old daemon" });
    const { user, onClose, onConnected } = setup({ target, updateRequired: true });
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await screen.findByRole("dialog", { name: "Force restart remote ctmux?" });
    expect(screen.getByText(/including sessions used by other clients/)).toBeTruthy();
    expect(restartRemoteCtmux).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Force restart" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(restartRemoteCtmux).toHaveBeenCalledExactlyOnceWith(target, expect.any(String), expect.any(Function));
    expect(vi.mocked(probeSshHost).mock.calls.map(([candidate]) => candidate)).toEqual([target, target]);
    expect(onConnected).toHaveBeenCalledExactlyOnceWith(target);
  });

  it("shows restart failures and requires another confirmation before retrying", async () => {
    vi.mocked(probeSshHost).mockRejectedValueOnce({ code: "protocol_version_mismatch", message: "old daemon" });
    vi.mocked(restartRemoteCtmux).mockRejectedValueOnce(new Error("Restart control is unavailable"));
    const { user, onClose } = setup({ target, updateRequired: true });
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await user.click(await screen.findByRole("button", { name: "Force restart" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Restart control is unavailable");
    expect(onClose).not.toHaveBeenCalled();
    expect(probeSshHost).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("option", { name: /Force restart remote ctmux/ }));
    expect(restartRemoteCtmux).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("button", { name: "Force restart" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(restartRemoteCtmux).toHaveBeenCalledTimes(2);
  });

  it("does not reconnect after the user closes an in-flight restart", async () => {
    let finish!: (value: { terminated_sessions: number }) => void;
    vi.mocked(restartRemoteCtmux).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    vi.mocked(probeSshHost).mockRejectedValueOnce({ code: "protocol_version_mismatch", message: "old daemon" });
    const { user, onClose, onConnected } = setup({ target, updateRequired: true });
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    await user.click(await screen.findByRole("button", { name: "Force restart" }));
    await screen.findByRole("dialog", { name: "Restarting remote ctmux" });
    await user.keyboard("{Escape}");
    await act(async () => finish({ terminated_sessions: 2 }));
    expect(onClose).toHaveBeenCalledOnce();
    expect(onConnected).not.toHaveBeenCalled();
    expect(probeSshHost).toHaveBeenCalledOnce();
    expect(cancelSshProbe).toHaveBeenCalledWith(vi.mocked(restartRemoteCtmux).mock.calls[0][1]);
  });
  it("does not offer force restart when the installed agent lacks support", async () => {
    vi.mocked(probeSshHost).mockRejectedValueOnce({ code: "protocol_version_mismatch", message: "old daemon" });
    vi.mocked(checkRemoteCtmuxRestart).mockRejectedValueOnce({ code: "remote_restart_unsupported", message: "Install a current component bundle" });
    const { user } = setup({ target, updateRequired: true });
    await user.click(screen.getByRole("option", { name: /Update remote components/ }));
    await installAndReconnect(user);
    expect((await screen.findByRole("alert")).textContent).toBe("Install a current component bundle");
    expect(screen.queryByRole("button", { name: "Force restart" })).toBeNull();
    expect(screen.queryByRole("option", { name: /Force restart/ })).toBeNull();
    expect(restartRemoteCtmux).not.toHaveBeenCalled();
  });

});
