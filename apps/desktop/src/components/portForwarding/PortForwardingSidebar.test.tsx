// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { endpoint } from "../../features/portForwarding/portRows";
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
    controller: {
      hostErrors: new Map(), refreshing: false, lastRefreshedAt: null, runtime_forwards: [cli],
      pausedHosts: new Set(), checkedHosts: new Set(["dev", "other"]), pending: new Map(), busy: new Set(),
      statuses: new Map([db, cli].map((forward) => [forward.forward_id, { forward, state: "active", message: null }])),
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

afterEach(cleanup);

describe("Ports", () => {
  it("creates on a chosen host and preserves the selected rule across entry points", async () => {
    const { user, model, onNew, onOpen } = setup();
    expect(screen.getByText("2 active")).toBeTruthy();
    expect(screen.getByText("127.0.0.1:5432")).toBeTruthy();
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

  it("keeps a host retry local even when no forwards were returned", async () => {
    const model = controls();
    model.saved = [dns];
    model.controller.runtime_forwards = [];
    model.controller.hostErrors = new Map([["dev", "Could not check"]]);
    const { user } = setup(model);
    await user.click(screen.getByRole("button", { name: "Retry forwarding check" }));
    expect(model.controller.refreshHost).toHaveBeenCalledWith(target);
    expect(model.controller.refreshAll).not.toHaveBeenCalled();
    expect(model.controller.refreshTarget).not.toHaveBeenCalled();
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
