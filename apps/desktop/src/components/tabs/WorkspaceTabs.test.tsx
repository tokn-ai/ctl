// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { workspaceTabKey } from "../../features/workspace/workspaceModel";
import type { ManagedTask, TaskTab } from "../../lib/types";
import { WorkspaceTabs } from "./WorkspaceTabs";

afterEach(cleanup);

it("keeps typing in the same pane through pointer toggles and retains keyboard focus on the toggle", async () => {
  const user = userEvent.setup();
  function Workspace() {
    const [visible, setVisible] = useState(true);
    return <>
      <WorkspaceTabs tabs={[]} task_tabs={[]} tasks={[]} hosts={[]} activeSessionKey={null}
        attachment_states={new Map()} shellStates={new Map()}
        sidebar_visible={visible} on_toggle_sidebar={() => setVisible(!visible)}
        can_switch_tab={false} palette_shortcut_label="" switch_tab_shortcut_label=""
        on_open_task={vi.fn()} on_close_task={vi.fn()} on_browse={vi.fn()} execute_command={vi.fn()} />
      <div className="terminal-container"><textarea aria-label="Split input" /></div>
      <input aria-label="Other control" />
    </>;
  }
  render(<Workspace />);
  const input = screen.getByLabelText("Split input");
  const toggle = screen.getByRole("button", { name: "Hide sidebar" });
  input.focus();
  await user.click(toggle);
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(input);
  await user.click(toggle);
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  await user.keyboard("a");
  expect(input).toHaveProperty("value", "a");

  screen.getByLabelText("Other control").focus();
  await user.click(toggle);
  expect(document.activeElement).toBe(toggle);
  await user.keyboard("{Enter}");
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement).toBe(toggle);
});

it("keeps the local task name and run state off a saved remote tab with the same task ID", () => {
  const local: TaskTab = { kind: "task", host_id: "local", task_id: "checks" };
  const remote: TaskTab = { ...local, host_id: "development" };
  const task: ManagedTask = {
    task_id: local.task_id,
    definition: {
      name: "Checks", program: "pnpm", arguments: ["test"], working_directory: null, execution_mode: "background",
    },
    desired_state: "running",
    active_run: { run_id: "run-1", state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null },
    last_run: null,
  };
  const on_open_task = vi.fn();
  render(<WorkspaceTabs
    tabs={[]} task_tabs={[local, remote]} tasks={[task]}
    hosts={[{ host_id: remote.host_id, name: "Development Lab", preferred_method_id: null, connection_methods: [] }]}
    activeSessionKey={workspaceTabKey(local)}
    attachment_states={new Map()} shellStates={new Map()}
    sidebar_visible can_switch_tab
    palette_shortcut_label="" switch_tab_shortcut_label=""
    on_open_task={on_open_task} on_close_task={vi.fn()}
    on_browse={vi.fn()} on_toggle_sidebar={vi.fn()} execute_command={vi.fn()}
  />);

  const running = screen.getByRole("tab", { name: "Checks on Local", selected: true });
  const saved = screen.getByRole("tab", { name: "Saved task on Development Lab", selected: false });
  expect(within(running).getByText("running")).toBeTruthy();
  expect(within(saved).getByText("unknown")).toBeTruthy();
  expect(running.closest("[data-tab-key]")?.getAttribute("data-tab-key")).toBe(workspaceTabKey(local));
  expect(saved.closest("[data-tab-key]")?.getAttribute("data-tab-key")).toBe(workspaceTabKey(remote));

  fireEvent.click(saved);
  fireEvent.click(running);
  expect(on_open_task.mock.calls).toEqual([[remote], [local]]);
});
