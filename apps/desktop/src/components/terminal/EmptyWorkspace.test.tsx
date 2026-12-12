// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import type { CommandArguments } from "../../features/commands/types";
import { sessionKey } from "../../features/targets/targets";
import type { SessionSummary, ShellStateSummary, WorkspaceHost } from "../../lib/types";
import { EmptyWorkspace } from "./EmptyWorkspace";

afterEach(cleanup);

const local: SessionSummary = {
  target: { kind: "local" }, session_id: "shell-1", name: "build", status: "unknown",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0",
};
const remote: SessionSummary = {
  ...local, target: { kind: "ssh", host_id: "dev", destination: "dev-box" }, last_seen_at_ms: 1000,
};
const host: WorkspaceHost = {
  host_id: "dev", name: "Development", connection_methods: [], preferred_method_id: null,
};
const shell: ShellStateSummary = {
  cwd: "/workspace/app", cwd_display: "~/app", shell_type: "unknown", prompt_phase: "unknown",
  running_command: null, tui_hint: "unknown", observed_sequence: "0", revision: "0",
};

function setup(sessions: SessionSummary[] = [], enabled: (id: string, args: CommandArguments) => boolean = () => true) {
  const dispatcher = new CommandDispatcher();
  const run = vi.fn();
  dispatcher.update([COMMAND_IDS.newShell, COMMAND_IDS.addExistingSession, COMMAND_IDS.selectSession].map((id) => ({
    id, title: id, category: "", enabled: true, isEnabled: (args) => enabled(id, args), run: (args) => run(id, args),
  })), true, (failure) => { throw failure; });
  return { props: {
    sessions, hosts: [host], connectable_host_keys: new Set(["host:dev"]),
    shell_states: new Map([[sessionKey(remote), shell]]), dispatcher,
  }, run };
}

describe("EmptyWorkspace", () => {
  it("offers shell creation and discovery without starting either on display", () => {
    const { props, run } = setup();
    render(<EmptyWorkspace {...props} />);
    expect(screen.queryByRole("list")).toBeNull();
    expect(run).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "New Shell" }));
    fireEvent.click(screen.getByRole("button", { name: "Add existing session" }));
    expect(run.mock.calls).toEqual([[COMMAND_IDS.newShell, {}], [COMMAND_IDS.addExistingSession, {}]]);
  });

  it("opens the exact remembered session from its host and saved directory in workspace order", () => {
    const { props, run } = setup([local, remote]);
    render(<EmptyWorkspace {...props} />);
    const list = screen.getByRole("list", { name: "Remembered sessions" });
    const rows = within(list).getAllByRole("button");
    expect(rows.map((row) => row.getAttribute("type"))).toEqual(["button", "button"]);
    expect(within(rows[0]).getByText("Local")).toBeTruthy();
    expect(within(rows[1]).getByText("Development")).toBeTruthy();
    expect(within(list).getByRole("button", { name: "build Development ~/app" })).toBe(rows[1]);
    expect(within(rows[1]).getByTitle("~/app").textContent).toBe("~/app");
    expect(list.textContent).not.toContain("/workspace/app");
    fireEvent.click(rows[1]);
    expect(run).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.selectSession, { session_key: sessionKey(remote) });
  });

  it("omits ended and unavailable sessions and respects current command availability", () => {
    const { props, run } = setup([
      local, remote,
      { ...local, session_id: "ended", status: "exited" },
      { ...local, session_id: "gone", status: "missing" },
      { ...local, target: { kind: "ssh", destination: "away", unavailable: "unavailable" } },
      { ...local, target: { kind: "ssh", host_id: "absent", destination: "absent" } },
    ], (id, args) => id === COMMAND_IDS.addExistingSession || args.session_key === sessionKey(local));
    render(<EmptyWorkspace {...props} hosts={[host, { ...host, host_id: "absent", source: "unavailable" }]} />);
    const rows = within(screen.getByRole("list")).getAllByRole<HTMLButtonElement>("button");
    expect(rows).toHaveLength(2);
    expect(rows[0].disabled).toBe(false);
    expect(rows[1].disabled).toBe(true);
    const create = screen.getByRole<HTMLButtonElement>("button", { name: "New Shell" });
    expect(create.disabled).toBe(true);
    fireEvent.click(create);
    fireEvent.click(rows[1]);
    expect(run).not.toHaveBeenCalled();

    const flow = Symbol("modal flow");
    act(() => props.dispatcher.setScope(flow, { commands: [] }));
    expect(rows[0].disabled).toBe(true);
    act(() => props.dispatcher.removeScope(flow));
    expect(rows[0].disabled).toBe(false);
  });
});
