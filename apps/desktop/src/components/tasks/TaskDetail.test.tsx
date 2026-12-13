// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TaskWorkspace } from "../../features/tasks/useTaskWorkspace";
import type { ManagedTask, SavedTaskDefinition } from "../../lib/types";
import { TaskDetail } from "./TaskDetail";

vi.mock("../../features/tasks/useTaskLogs", () => ({
  useTaskLogs: () => ({ lines: [], error: null, truncated: false, clear: vi.fn(), retry: vi.fn() }),
}));

afterEach(cleanup);

const stopped: ManagedTask = {
  task_id: "server", desired_state: "stopped", active_run: null, last_run: null,
  definition: {
    name: "Server", program: "cargo", arguments: ["run", "--bin", "api server"],
    working_directory: null, execution_mode: "background",
  },
};
const running: ManagedTask = {
  ...stopped, desired_state: "running",
  active_run: { run_id: "run-1", state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null },
};
const changed: SavedTaskDefinition = {
  definition_id: "server", revision: "updated", definition: { ...stopped.definition, arguments: ["test"] },
};

function renderDetail(task: ManagedTask, saved?: SavedTaskDefinition) {
  const action = vi.fn<TaskWorkspace["action"]>();
  function view(activeTask: ManagedTask, busy = false) {
    const model: Partial<TaskWorkspace> = { activeTask, busy, action };
    return <TaskDetail model={model as TaskWorkspace} saved={saved} />;
  }
  const { rerender } = render(view(task));
  return { action, update: (next: ManagedTask, busy = false) => rerender(view(next, busy)) };
}

describe("TaskDetail", () => {
  it("keeps empty output from overwriting the clipboard and returns focus on Escape", () => {
    const { action } = renderDetail(stopped);
    for (const name of ["Copy", "Clear view"]) {
      expect(screen.getByRole("button", { name })).toHaveProperty("disabled", true);
    }
    const remove = screen.getByRole("button", { name: "Remove task…" });
    fireEvent.click(remove);
    const cancel = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(document.activeElement).toBe(remove);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(action).not.toHaveBeenCalled();
  });

  it.each([
    { saved: undefined, start: "Start", restart: "Restart" },
    { saved: changed, start: "Start registered command", restart: "Restart registered command" },
  ])("offers $start while stopped and switches to Stop and $restart during a run", ({ saved, start, restart }) => {
    const { action, update } = renderDetail(stopped, saved);
    expect(screen.getByText("cargo run --bin 'api server'")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^(Stop|Restart)/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: start }));
    expect(action).toHaveBeenCalledExactlyOnceWith(stopped, "start_task");

    update(running);
    expect(screen.queryByRole("button", { name: /^Start/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove task…" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: restart }));
    expect(action).toHaveBeenLastCalledWith(running, "restart_task");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(action).toHaveBeenLastCalledWith(running, "stop_task");

    update(running, true);
    for (const name of ["Stop", restart]) {
      expect(screen.getByRole("button", { name })).toHaveProperty("disabled", true);
    }
  });

  it("dismisses a pending removal when the task starts and requires a fresh confirmation after it stops", () => {
    const { action, update } = renderDetail(stopped);
    const requestRemoval = () => fireEvent.click(screen.getByRole("button", { name: "Remove task…" }));
    requestRemoval();
    expect(screen.getByRole("dialog", { name: "Remove task" })).toBeTruthy();
    update(running);
    expect(screen.queryByRole("dialog")).toBeNull();
    update(stopped);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(action).not.toHaveBeenCalled();
    requestRemoval();
    fireEvent.click(screen.getByRole("button", { name: "Remove task" }));
    expect(action).toHaveBeenCalledExactlyOnceWith(stopped, "remove_task");
  });
});
