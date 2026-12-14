import { expect, it } from "vitest";
import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { addWorkspaceSessions, availableImports } from "./sessionImport";
import { emptyWorkspaceView } from "./workspaceModel";

function session(session_id: string): SessionSummary {
  return {
    target: { kind: "local" }, session_id, name: session_id, status: "running", next_sequence: "0",
    terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
  };
}

const shell: ShellStateSummary = {
  shell_type: "zsh", cwd: null, running_command: null, prompt_phase: "at_prompt",
  tui_hint: "unknown", revision: "10", observed_sequence: "0",
};

it("offers each discovered session once, excluding remembered and ended sessions on that host", () => {
  const local = session("shared");
  const remote: SessionSummary = { ...local, target: { kind: "ssh", host_id: "build", destination: "build" } };
  const known = session("known");
  const other = session("other");
  expect(availableImports({
    sessions: [known, local, { ...local, name: "duplicate" }, { ...session("gone"), status: "missing" },
      { ...session("finished"), status: "exited" }, other],
    shell_states: { shared: shell },
  }, [known, remote])).toEqual([{ session: local, shell_state: shell }, { session: other, shell_state: null }]);
});

it("prepends new sessions in discovery order without disturbing tabs or newer shell snapshots", () => {
  const [first, known, last] = ["first", "known", "last"].map(session);
  const active = sessionKey(known);
  const before = {
    ...emptyWorkspaceView(), sessions: [known], tabs: [known], tab_order: [active], active_tab_key: active,
    shell_states: new Map([[active, shell], [sessionKey(last), shell]]),
  };
  const entries = [
    { session: first, shell_state: shell },
    { session: { ...known, name: "old name" }, shell_state: { ...shell, revision: "11" } },
    { session: last, shell_state: { ...shell, revision: "9" } },
  ];
  const next = addWorkspaceSessions(before, entries);
  expect(next.sessions).toEqual([first, last, known]);
  expect(next.tabs).toBe(before.tabs);
  expect(next.tab_order).toBe(before.tab_order);
  expect(next.active_tab_key).toBe(active);
  expect(next.shell_states.get(sessionKey(first))).toEqual(shell);
  expect(next.shell_states.get(active)).toEqual(shell);
  expect(next.shell_states.get(sessionKey(last))).toEqual(shell);
  expect(before.shell_states.has(sessionKey(first))).toBe(false);
  expect(addWorkspaceSessions(next, entries)).toBe(next);
});
