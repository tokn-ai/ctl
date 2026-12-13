// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { watchTaskLogs } from "../../lib/tauri";
import type { ManagedTask, TaskLogEvent } from "../../lib/types";
import { TaskOutput } from "./TaskOutput";

vi.mock("../../lib/tauri", () => ({
  watchTaskLogs: vi.fn(async () => "subscription"),
  cancelTaskLogs: vi.fn(async () => {}),
}));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

function running(run_id = "first"): ManagedTask {
  return {
    task_id: "build", desired_state: "running", last_run: null,
    definition: {
      name: "Build", program: "cargo", arguments: ["build"],
      execution_mode: "background", working_directory: null,
    },
    active_run: { run_id, state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null },
  };
}

function currentStream() {
  const calls = vi.mocked(watchTaskLogs).mock.calls;
  const [, , onEvent] = calls[calls.length - 1];
  return (event: TaskLogEvent) => act(() => onEvent(event));
}

function log(text: string, run_id = "first"): Extract<TaskLogEvent, { event_type: "log" }> {
  return {
    event_type: "log", subscription_id: "subscription", run_id,
    sequence: "1", stream: "stdout", data: Array.from(new TextEncoder().encode(text)),
  };
}

const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

describe("TaskOutput", () => {
  it("clears the view and copy feedback while keeping the same stream open", async () => {
    vi.stubGlobal("navigator", { clipboard: { writeText: vi.fn(async () => {}) } });
    render(<TaskOutput task={running()} />);
    const emit = currentStream();
    expect(screen.getByText("Waiting for output…")).toBeTruthy();
    emit(log("before"));
    click("Copy");
    await screen.findByText("Copied");
    click("Clear view");
    expect(screen.getByText("View cleared.")).toBeTruthy();
    expect(screen.queryByText("Copied")).toBeNull();
    emit(log("after"));
    expect(screen.getByLabelText("Task output").textContent).toBe("after");
    expect(watchTaskLogs).toHaveBeenCalledTimes(1);
  });

  it("distinguishes fetching an earlier run from a finished stream with no output", () => {
    const task: ManagedTask = {
      ...running(), desired_state: "stopped", active_run: null,
      last_run: { run_id: "first", state: "completed", started_at_ms: 1, ended_at_ms: 2, exit_code: 0 },
    };
    render(<TaskOutput task={task} />);
    expect(screen.getByText("Loading output…")).toBeTruthy();
    currentStream()({ event_type: "finished" });
    expect(screen.getByText("No output is available for this run.")).toBeTruthy();
  });

  it("does not wait for background logs from a previous interactive run", () => {
    const { definition } = running();
    render(<TaskOutput task={{
      ...running(), desired_state: "stopped", active_run: null,
      last_run: {
        run_id: "previous", state: "completed", started_at_ms: 1, ended_at_ms: 2, exit_code: 0,
        definition: { ...definition, execution_mode: "interactive" },
      },
    }} />);
    expect(watchTaskLogs).not.toHaveBeenCalled();
    expect(screen.getByText("No output is available for this run.")).toBeTruthy();
  });

  it("keeps the latest 512K characters across streams and decodes split characters", () => {
    render(<TaskOutput task={running()} />);
    const emit = currentStream();
    const limit = 512 * 1024;
    emit(log("old"));
    emit({ ...log(""), stream: "stderr", data: Array<number>(limit).fill(97) });
    emit({ ...log(""), data: [0xe2, 0x82] });
    emit({ ...log(""), data: [0xac] });
    emit({ event_type: "finished" });
    const output = screen.getByLabelText("Task output");
    expect(output.textContent).toBe("a".repeat(limit - 1) + "€");
    expect(output.querySelector(".stderr")?.textContent).toHaveLength(limit - 1);
  });

  it("replaces the waiting hint with the stream error until retry", () => {
    render(<TaskOutput task={running()} />);
    currentStream()({ event_type: "error", message: "Stream closed" });
    expect(screen.getByRole("alert").textContent).toContain("Stream closed");
    expect(screen.queryByText("Waiting for output…")).toBeNull();
    click("Retry logs");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("Waiting for output…")).toBeTruthy();
  });

  it.each(["clear", "restart"])("ignores a pending copy after %s and preserves Follow", async (action) => {
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    const writeText = vi.fn(() => pending);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const { rerender } = render(<TaskOutput task={running()} />);
    const follow = () => screen.getByRole("checkbox", { name: "Follow" });
    fireEvent.click(follow());
    const first = currentStream();
    first(log("old output"));
    click("Copy");
    expect(writeText).toHaveBeenCalledExactlyOnceWith("old output");
    if (action === "clear") {
      click("Clear view");
      first(log("new output"));
    } else {
      rerender(<TaskOutput task={running("second")} />);
      expect(screen.getByText("Waiting for output…")).toBeTruthy();
      first(log("late output"));
      currentStream()(log("new output", "second"));
    }
    await act(async () => { finish(); await pending; });
    expect(screen.queryByText("Copied")).toBeNull();
    expect(screen.getByLabelText("Task output").textContent).toBe("new output");
    expect(follow()).toHaveProperty("checked", false);
  });
});
