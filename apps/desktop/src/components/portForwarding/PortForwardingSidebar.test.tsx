// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { endpoint } from "../../features/portForwarding/portRows";
import { LOCAL_WSL_TARGET } from "../../features/targets/targets";
import type { PortControls } from "../../features/portForwarding/usePortControls";
import type { SshConnectionTarget, WorkspacePortForward } from "../../lib/types";
import { PortForwardingSidebar } from "./PortForwardingSidebar";
import { PortPanel } from "./PortPanel";

const target: SshConnectionTarget = { kind: "ssh", host_id: "dev", destination: "dev.example" };
const second: SshConnectionTarget = { kind: "ssh", host_id: "other", destination: "other.example" };
const db: WorkspacePortForward = {
  forward_id: "database", host_id: "dev", name: "Database", local_port: 5432, remote_port: 5432,
  bind_address: "127.0.0.1", remote_host: "127.0.0.1", enabled: true,
};
const dns: WorkspacePortForward = {
  ...db, host_id: "other", forward_id: "dns", name: "DNS", local_port: 5353, remote_port: 53, enabled: false, protocol: "udp",
};
const cli: WorkspacePortForward = {
  ...db, forward_id: "temporary", name: "CLI · 8080", local_port: 8080, bind_address: "::1", remote_port: 80,
};

function controls(): PortControls {
  return {
    targets: [target, second], saved: [db, dns], pending: new Map(), errors: new Map(),
    save: vi.fn(), remove: vi.fn(), verify: vi.fn(), change: vi.fn(), isBusy: () => false,
    refreshHost: vi.fn(), refreshAll: vi.fn(), refreshingHosts: new Set(),
    listenerFor: () => ({ state: "unknown" }), lastUsedAt: () => undefined,
    controller: {
      hostErrors: new Map(), refreshing: false, lastRefreshedAt: null, runtime_forwards: [cli],
      pausedHosts: new Set(), checkedHosts: new Set(["dev", "other"]), pending: new Map(), busy: new Set(),
      statuses: new Map([db, cli].map((forward) => [forward.forward_id, { forward, state: "active", message: null }])),
      selectedTarget: (target) => target, lastUsedAt: () => undefined,
      refreshHost: vi.fn(), refreshAll: vi.fn(), restoreAll: vi.fn(), refreshTarget: vi.fn(),
      pauseHost: vi.fn(), resumeHost: vi.fn(), selectTarget: vi.fn(), setEnabled: vi.fn(),
    },
  };
}

function setup(model = controls()) {
  const props = { model, onNew: vi.fn(), onOpen: vi.fn(), onAddHost: vi.fn() };
  render(<PortForwardingSidebar {...props} />);
  return { ...props, user: userEvent.setup() };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("Ports", () => {
  it("shows WSL usage and restoration without SSH listener checks", async () => {
    const model = controls();
    const rule = { ...db, host_id: LOCAL_WSL_TARGET.host_id };
    model.targets = [LOCAL_WSL_TARGET];
    model.saved = [rule];
    model.listenerFor = vi.fn();
    const connect = vi.fn();
    render(<PortPanel model={model} initial={{ host_id: rule.host_id }} onConnect={connect} onClose={vi.fn()} />);
    expect(screen.getByText(/default WSL distribution/)).toBeTruthy();
    expect(screen.getByText("Last used")).toBeTruthy();
    expect(model.listenerFor).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(model.change).toHaveBeenCalledWith(LOCAL_WSL_TARGET, rule, false);
    expect(connect).not.toHaveBeenCalled();
  });

  it("creates on a chosen host and preserves the selected rule across entry points", async () => {
    const { user, model, onNew, onOpen } = setup();
    expect(screen.getByText("1 enabled")).toBeTruthy();
    expect(screen.getByTitle("Manage Database").textContent).toContain("127.0.0.1:5432");
    expect(screen.getByText("UDP")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "New forward on other.example" }));
    expect(onNew).toHaveBeenCalledWith(second);
    await user.click(screen.getByTitle("Manage Database"));
    expect(onOpen).toHaveBeenCalledWith(target, "database");
    await user.click(screen.getByRole("switch", { name: "Start DNS" }));
    expect(model.change).toHaveBeenCalledWith(second, dns, true);
    await user.click(screen.getByRole("switch", { name: "Stop Database" }));
    expect(model.change).toHaveBeenCalledWith(target, db, false);
  });

  it("offers a direct empty-state action for the first host and first rule", async () => {
    for (const targets of [[], [target]]) {
      const model = controls();
      model.targets = targets;
      model.saved = [];
      model.controller.runtime_forwards = [];
      const { user, onNew, onAddHost } = setup(model);
      await user.click(screen.getByText(targets.length ? "New forward" : "Add SSH host"));
      expect(targets.length ? onNew : onAddHost).toHaveBeenCalledOnce();
      cleanup();
    }
  });

  it("shows a CLI listener in both views without giving it workspace controls", async () => {
    const { user, model, onOpen } = setup();
    await user.click(screen.getByTitle("Manage CLI · 8080"));
    expect(onOpen).toHaveBeenCalledWith(target, cli.forward_id);
    render(<PortPanel model={model} initial={{ host_id: "dev", forward_id: cli.forward_id }}
      onConnect={vi.fn()} onClose={vi.fn()} />);
    const panel = within(screen.getByRole("dialog"));
    expect(panel.getByText("[::1]:8080")).toBeTruthy();
    expect(panel.queryByRole("button", { name: /Delete|Edit/ })).toBeNull();
    await user.click(panel.getByRole("button", { name: "Stop" }));
    expect(model.change).toHaveBeenCalledWith(target, cli, false);
    expect(model.save).not.toHaveBeenCalled();
    expect(endpoint("[::1]", 80)).toBe("[::1]:80");
  });

  it("refreshes a failed host even when no forwards were returned and keeps other hosts independent", async () => {
    const model = controls();
    model.saved = [dns];
    model.controller.runtime_forwards = [];
    model.controller.hostErrors = new Map([["dev", "Could not check"]]);
    const { user } = setup(model);
    expect(screen.queryByText("Could not check")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Refresh ports on dev.example" }));
    expect(model.refreshHost).toHaveBeenCalledExactlyOnceWith(target);
    expect(model.refreshAll).not.toHaveBeenCalled();
    expect(model.controller.refreshAll).not.toHaveBeenCalled();
    expect(model.controller.refreshTarget).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Refresh ports on other.example" }));
    expect(model.refreshHost).toHaveBeenLastCalledWith(second);
    await user.click(screen.getByRole("button", { name: "Refresh port forwarding" }));
    expect(model.refreshAll).toHaveBeenCalledOnce();
  });

  it("leaves the other refresh action available while one host refreshes", () => {
    const model = controls();
    model.refreshingHosts = new Set(["dev"]);
    setup(model);
    expect(screen.getByRole("button", { name: "Refresh port forwarding" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Refresh ports on dev.example" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Refresh ports on other.example" })).toHaveProperty("disabled", false);
  });

  it("exposes the host warning through hover, keyboard focus and the panel without covering the host actions", () => {
    vi.useFakeTimers();
    const model = controls();
    const warning = "Couldn’t list Tailscale devices.";
    const unavailable = { ...target, unavailable: warning };
    model.targets = [unavailable];
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return new DOMRect(0, 50, this.hasAttribute("data-host-header") ? 240 : 180, 30);
    });
    setup(model);
    const host = screen.getByRole("button", { name: "dev.example" });
    expect(host.getAttribute("aria-description")).toBe(warning);
    expect(screen.queryByText(warning)).toBeNull();
    fireEvent.pointerOver(host);
    act(() => vi.advanceTimersByTime(250));
    expect(within(screen.getByRole("tooltip")).getByText(warning)).toBeTruthy();
    expect(screen.getByRole("tooltip").style.left).toBe("248px");
    fireEvent.pointerOut(host, { relatedTarget: document.body });
    act(() => vi.advanceTimersByTime(150));
    expect(screen.queryByRole("tooltip")).toBeNull();
    act(() => host.focus());
    act(() => vi.advanceTimersByTime(400));
    expect(host.getAttribute("aria-describedby")).toBe(screen.getByRole("tooltip").id);
    fireEvent.keyDown(host, { key: "Escape" });
    expect(screen.queryByRole("tooltip")).toBeNull();
    render(<PortPanel model={model} initial={{ host_id: "dev" }} onConnect={vi.fn()} onClose={vi.fn()} />);
    const panel = within(screen.getByRole("dialog"));
    expect(panel.getByText(warning)).toBeTruthy();
    fireEvent.click(panel.getByRole("button", { name: "Refresh ports on dev.example" }));
    expect(model.refreshHost).toHaveBeenCalledExactlyOnceWith(unavailable);
  });

  it("keeps a forward enabled when the remote listener disappears and comes back", () => {
    const model = controls();
    const checked_at_ms = Date.now();
    model.listenerFor = () => ({ state: "not_listed", checked_at_ms });
    model.controller.runtime_forwards = [];
    const sidebar = () => <PortForwardingSidebar model={model} onAddHost={vi.fn()} onNew={vi.fn()} onOpen={vi.fn()} />;
    const view = render(sidebar());
    const row = within(screen.getByTitle("Manage Database"));
    expect(row.getByText("Not listed on host").title).toMatch(/^Checked /);
    expect(screen.getByRole("switch", { name: "Stop Database", checked: true })).toBeTruthy();
    model.listenerFor = () => ({ state: "listening", checked_at_ms });
    view.rerender(sidebar());
    expect(row.getByText("Forwarding")).toBeTruthy();
    expect(screen.queryByText("Not listed on host")).toBeNull();
    expect(screen.getByRole("switch", { name: "Stop Database", checked: true })).toBeTruthy();
    expect(model.change).not.toHaveBeenCalled();
  });

  it("keeps the full name available when a listener warning competes for space", () => {
    const model = controls();
    const name = "PostgreSQL reporting replica";
    model.saved = [{ ...db, name }];
    model.listenerFor = () => ({ state: "not_listed", checked_at_ms: Date.now() });
    setup(model);
    const row = screen.getByRole("button", { name: /PostgreSQL reporting replica.*Not listed on host/ });
    expect(within(row).getByTitle(name).textContent).toBe(name);
  });

  it("shows the last local use separately from a remote check and keeps relative times current", () => {
    vi.useFakeTimers();
    const model = controls();
    const used = Date.now() - 180_000;
    model.lastUsedAt = (forward) => forward === db ? used : undefined;
    model.listenerFor = () => ({ state: "listening", checked_at_ms: Date.now() });
    setup(model);
    const row = within(screen.getByTitle("Manage Database"));
    expect(row.getByText("3m ago").getAttribute("datetime")).toBe(new Date(used).toISOString());
    expect(within(screen.getByTitle("Manage DNS")).getByTitle("Last used · No usage recorded")).toBeTruthy();
    act(() => vi.advanceTimersByTime(60_000));
    expect(row.getByText("4m ago")).toBeTruthy();
    render(<PortPanel model={model} initial={{ host_id: "dev" }} onConnect={vi.fn()} onClose={vi.fn()} />);
    const panel = within(screen.getByRole("dialog"));
    expect(panel.getByText("Listening")).toBeTruthy();
    expect(panel.getByText(/^Checked /)).toBeTruthy();
    expect(panel.getByText(new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "medium" }).format(used))).toBeTruthy();
  });

  it("distinguishes an unknown listener from a partial TCP/UDP report and a missing listener", () => {
    const model = controls();
    model.saved = [{ ...db, protocol: "any" }];
    model.controller.runtime_forwards = [];
    const panel = () => <PortPanel model={model} initial={{ host_id: "dev" }} onConnect={vi.fn()} onClose={vi.fn()} />;
    const view = render(panel());
    expect(screen.getByText("Unknown")).toBeTruthy();
    expect(screen.getByText("No usage recorded")).toBeTruthy();
    expect(screen.queryByText("Not listed on host")).toBeNull();
    model.listenerFor = () => ({ state: "partial", protocol: "udp", checked_at_ms: Date.now() });
    view.rerender(panel());
    expect(screen.getAllByText("Only UDP listed")).toHaveLength(2);
    expect(screen.getByRole("status").textContent).toBe("Forwarding");
  });

  it("keeps a draft on screen when the first CLI discovery finishes late", async () => {
    const model = controls();
    model.saved = [];
    model.controller.runtime_forwards = [];
    const panel = () => <PortPanel model={model} initial={{ host_id: "dev" }} onConnect={vi.fn()} onClose={vi.fn()} />;
    const view = render(panel());
    const user = userEvent.setup();
    await user.type(screen.getByLabelText("Name"), "Dev preview");
    model.controller.runtime_forwards = [cli];
    view.rerender(panel());
    expect(screen.getByDisplayValue("Dev preview")).toBeTruthy();
    expect(screen.getByTitle("Manage CLI · 8080")).toBeTruthy();
    expect(model.controller.refreshHost).toHaveBeenCalledOnce();
  });

  it("offers to connect without starting a stopped forward on a paused host", async () => {
    const model = controls();
    model.controller.pausedHosts = new Set(["other"]);
    const connect = vi.fn();
    const user = userEvent.setup();
    render(<PortPanel model={model} initial={{ host_id: "other" }} onConnect={connect} onClose={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Connect host" }));
    expect(connect).toHaveBeenCalledWith(second, { host_id: "other", forward_id: "dns" }, false);
    expect(model.change).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("opens the failed rule for editing only after stop succeeds", async () => {
    const model = controls();
    const change = vi.fn().mockResolvedValueOnce(false).mockImplementationOnce(async () => {
      model.saved = [{ ...db, enabled: false }];
      model.controller.statuses = new Map();
      return true;
    });
    model.change = change;
    model.controller.statuses = new Map([[db.forward_id, { forward: db, state: "error", message: "Occupied" }]]);
    const user = userEvent.setup();
    render(<PortPanel model={model} initial={{ host_id: "dev", forward_id: "database" }} onConnect={vi.fn()} onClose={vi.fn()} />);
    const button = screen.getByRole("button", { name: "Stop and edit" });
    await user.click(button);
    expect(change).toHaveBeenCalledWith(target, db, false);
    expect(screen.queryByLabelText("Name")).toBeNull();
    await user.click(button);
    expect(await screen.findByLabelText("Name")).toHaveProperty("value", "Database");
  });

  it.each(["error", "waiting_for_authentication", "absent", "pending"] as const)(
    "agrees on the state and action when a listener is %s", async (state) => {
      const model = controls();
      model.controller.runtime_forwards = [];
      const label = { error: "Failed", waiting_for_authentication: "Waiting for SSH", absent: "Not running", pending: "Stopping…" }[state];
      model.controller.statuses = state === "absent" || state === "pending" ? new Map()
        : new Map([[db.forward_id, { forward: db, state, message: null }]]);
      if (state === "pending") model.controller.pending = new Map([[db.forward_id, "stop"]]);
      const { user } = setup(model);
      const toggle = screen.getByRole("switch", { name: "Stop Database", checked: true });
      if (state === "pending") expect(toggle).toHaveProperty("disabled", true);
      else {
        await user.click(toggle);
        expect(model.change).toHaveBeenCalledExactlyOnceWith(target, db, false);
      }
      const connect = vi.fn();
      render(<PortPanel model={model} initial={{ host_id: "dev" }} onConnect={connect} onClose={vi.fn()} />);
      expect(screen.getAllByText(label)).toHaveLength(3);
      const panel = within(screen.getByRole("dialog"));
      if (state === "waiting_for_authentication") {
        await user.click(panel.getByRole("button", { name: "Connect host" }));
        expect(connect).toHaveBeenCalledWith(target, { host_id: "dev", forward_id: db.forward_id }, false);
      } else if (state === "pending") {
        expect(panel.getByRole("button", { name: "Stop" })).toHaveProperty("disabled", true);
      } else {
        await user.click(panel.getByRole("button", { name: "Retry forward" }));
        expect(model.change).toHaveBeenCalledWith(target, db, true);
      }
    },
  );
});
