// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WorkspaceSidebar } from "./WorkspaceSidebar";

afterEach(cleanup);

describe("workspace sidebar", () => {
  it("returns from navigation on Escape and lets Settings close first", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    render(<WorkspaceSidebar selected="sessions" onSelect={vi.fn()} on_return_to_tab={resume}
      sessions={null} tasks={null} ports={null} vpn={null} />);
    const tasks = screen.getByRole("button", { name: "Tasks" });
    tasks.focus();
    expect(fireEvent.keyDown(tasks, { key: "Escape", repeat: true })).toBe(true);
    expect(resume).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(resume).toHaveBeenCalledOnce();

    const settings = screen.getByRole("button", { name: "Settings" });
    await user.click(settings);
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(settings);
    expect(resume).toHaveBeenCalledOnce();
    await user.keyboard("{Escape}");
    expect(resume).toHaveBeenCalledTimes(2);
  });

  it("keeps typing in the focused split when clicking sidebar tools and preserves keyboard navigation", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    render(<>
      <WorkspaceSidebar selected="sessions" onSelect={onSelect}
        sessions={<input aria-label="Other control" />} tasks={null} ports={null} vpn={null} />
      <div className="terminal-container"><textarea aria-label="Primary input" /></div>
      <div className="terminal-container"><textarea aria-label="Split input" /></div>
    </>);
    const input = screen.getByLabelText("Split input");
    input.focus();
    for (const name of ["Tasks", "Ports", "VPN", "Sessions"]) {
      await user.click(screen.getByRole("button", { name }));
      expect(onSelect).toHaveBeenLastCalledWith(name.toLowerCase());
      expect(document.activeElement).toBe(input);
    }
    await user.keyboard("pwd");
    expect(input).toHaveProperty("value", "pwd");
    expect(screen.getByLabelText("Primary input")).toHaveProperty("value", "");

    const tasks = screen.getByRole("button", { name: "Tasks" });
    expect(fireEvent.mouseDown(tasks, { button: 2 })).toBe(true);
    screen.getByLabelText("Other control").focus();
    await user.click(tasks);
    expect(document.activeElement).toBe(tasks);
    await user.tab();
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Ports" }));
    expect(onSelect).toHaveBeenLastCalledWith("ports");
  });

  it("shows current VPN activity even when another panel is selected", () => {
    const panel = render(
      <WorkspaceSidebar
        selected="sessions" onSelect={vi.fn()}
        sessions={null} tasks={null} ports={null} vpn={null}
        vpn_state="connected"
      />,
    );
    const tab = screen.getByRole("button", { name: "VPN" });
    expect(tab.getAttribute("aria-pressed")).toBe("false");
    expect(tab.getAttribute("aria-description")).toBe("Connected");
    expect(tab.querySelector(".vpn-activity-indicator.connected")).toBeTruthy();
    panel.rerender(
      <WorkspaceSidebar
        selected="sessions" onSelect={vi.fn()}
        sessions={null} tasks={null} ports={null} vpn={null}
        vpn_state="connected" vpn_status_stale
      />,
    );
    expect(tab.getAttribute("aria-description")).toBe("Status unavailable");
    expect(tab.querySelector(".vpn-activity-indicator.connected")).toBeNull();
    panel.rerender(
      <WorkspaceSidebar
        selected="sessions" onSelect={vi.fn()}
        sessions={null} tasks={null} ports={null} vpn={null}
        vpn_state="stopped"
      />,
    );
    expect(tab.getAttribute("aria-description")).toBe("Disconnected");
    expect(tab.querySelector(".vpn-activity-indicator")).toBeNull();
  });

  it("reports the number of active VPNs and marks stale counts unavailable", () => {
    const props = {
      selected: "sessions" as const, onSelect: vi.fn(),
      sessions: null, tasks: null, ports: null, vpn: null, error: null,
      vpn_state: "connected" as const, vpn_active_count: 2,
    };
    const panel = render(<WorkspaceSidebar {...props} />);
    const tab = screen.getByRole("button", { name: "VPN" });
    expect(tab.getAttribute("aria-description")).toBe("2 active VPNs");
    panel.rerender(<WorkspaceSidebar {...props} vpn_status_stale />);
    expect(tab.getAttribute("aria-description")).toBe("Status unavailable");
  });

  it("does not claim disconnection for incomplete inventory while preserving confirmed activity", () => {
    const props = {
      selected: "sessions" as const, onSelect: vi.fn(),
      sessions: null, tasks: null, ports: null, vpn: null, vpn_inventory_incomplete: true,
    };
    const panel = render(<WorkspaceSidebar {...props} vpn_state="stopped" vpn_active_count={0} />);
    const tab = screen.getByRole("button", { name: "VPN" });
    expect(tab.getAttribute("aria-description")).toBe("Status unavailable");
    expect(tab.querySelector(".vpn-activity-indicator.stale")).toBeTruthy();
    panel.rerender(<WorkspaceSidebar {...props} vpn_state="connected" vpn_active_count={1} />);
    expect(tab.getAttribute("aria-description")).toBe("Connected · Inventory incomplete");
    expect(tab.querySelector(".vpn-activity-indicator.connected")).toBeTruthy();
    panel.rerender(<WorkspaceSidebar {...props} vpn_state="connected" vpn_active_count={2} />);
    expect(tab.getAttribute("aria-description")).toBe("2 active VPNs · Inventory incomplete");
  });

  it("selects the ports panel from workspace navigation", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    render(
      <WorkspaceSidebar
        selected="sessions"
        onSelect={onSelect}
        sessions={<span>Sessions panel</span>} tasks={null}
        ports={<span>Ports panel</span>}
        vpn={<span>VPN panel</span>}
      />,
    );

    const tools = screen.getByRole("navigation").querySelectorAll("button");
    expect(Array.from(tools, (tool) => tool.textContent)).toEqual(["Sessions", "Tasks", "Ports", "VPN"]);
    await user.click(screen.getByRole("button", { name: "Ports" }));
    expect(onSelect).toHaveBeenCalledWith("ports");
  });

  it("switches the sidebar to tasks and keeps the selected destination on repeated clicks", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    render(<WorkspaceSidebar selected="tasks" onSelect={onSelect}
      sessions={<button>Open local shell</button>} tasks={<span>Task definitions</span>} ports={null} vpn={null} running_task_count={2} />);
    expect(screen.queryByRole("button", { name: "Open local shell" })).toBeNull();
    expect(screen.getByText("Task definitions")).toBeTruthy();
    const tasks = screen.getByRole("button", { name: "Tasks" });
    expect(tasks.getAttribute("aria-pressed")).toBe("true");
    expect(tasks.title).toContain("2 running");
    await user.click(tasks);
    expect(onSelect).toHaveBeenCalledWith("tasks");
  });
});
