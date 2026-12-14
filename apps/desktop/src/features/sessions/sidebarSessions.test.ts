import { describe, expect, it } from "vitest";
import type {
  ManagedTask, SessionSummary, ShellStateSummary, SshConnectionTarget, WorkspaceHost,
} from "../../lib/types";
import { LOCAL_TARGET, sessionKey } from "../targets/targets";
import { buildSidebarSessions } from "./sidebarSessions";

const remote: SshConnectionTarget = {
  kind: "ssh", host_id: "build", host_name: "Build lab", destination: "direct",
  hostname: "build.example", ssh_config_alias: "builder",
};
const host: WorkspaceHost = {
  host_id: "build", name: "Testing cluster", preferred_method_id: null,
  connection_methods: [{
    method_id: "secondary", name: "Backup route", ssh_config_alias: "alternate",
    target: { kind: "ssh", destination: "via-tunnel", hostname: "backup.example", ssh_config_alias: "proxy" },
  }],
};
const empty: SshConnectionTarget = { kind: "ssh", destination: "empty" };
const local: SessionSummary = {
  target: LOCAL_TARGET, session_id: "one", name: "Editor", status: "running",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null }, next_sequence: "0",
};
const editor = { ...local, target: remote };
const saved: SessionSummary = { ...editor, name: "Logs", session_id: "two", status: "unknown" };
const shell: ShellStateSummary = {
  shell_type: "zsh", prompt_phase: "running", running_command: "cargo check",
  cwd: "workspace/packages", cwd_display: "~/packages", tui_hint: "inline", revision: "1", observed_sequence: "1",
};
const task: ManagedTask = {
  task_id: "task-1", desired_state: "running", last_run: null,
  definition: {
    name: "Watch tests", execution_mode: "interactive", program: "pnpm", arguments: [], working_directory: "src/ui",
  },
  active_run: {
    run_id: "run", state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null,
    interactive: { session_id: local.session_id, instance_id: "instance", ctmux_socket: "socket", released: false },
  },
};
const data = {
  targets: [remote, empty, LOCAL_TARGET],
  hosts: [host],
  sessions: [local, saved, editor],
  interactive_tasks: [],
  selected_key: null,
  shell_states: new Map([[sessionKey(editor), shell]]),
  locale: "en" as const,
};

describe("sidebar sessions", () => {
  it("keeps host order, session order, saved sessions and empty groups for blank input", () => {
    expect(buildSidebarSessions({ ...data, query: "  \t " })).toEqual({
      task_sessions: [],
      groups: [
        { target: remote, host, sessions: [saved, editor] },
        { target: empty, sessions: [] },
        { target: LOCAL_TARGET, sessions: [local] },
      ],
    });
  });

  it.each(["lab", "direct", "build.example", "builder", "cluster", "route", "alternate", "via-tunnel",
    "backup.example", "proxy"])("includes all sessions for host or method %s", (query) => {
    expect(buildSidebarSessions({ ...data, query }).groups).toEqual([{ target: remote, host, sessions: [saved, editor] }]);
  });

  it("keeps matching hosts with no sessions and supports localized labels", () => {
    expect(buildSidebarSessions({ ...data, query: "empty" }).groups).toEqual([{ target: empty, sessions: [] }]);
    expect(buildSidebarSessions({ ...data, query: "本机", locale: "zh-Hans" }).groups)
      .toEqual([{ target: LOCAL_TARGET, sessions: [local] }]);
  });

  it.each(["ｌａｂ EDITOR", "alternate ~/packages", "cargo workspace", "CHECK one"])(
    "matches terms across host, session and shell fields for %s", (query) => {
      expect(buildSidebarSessions({ ...data, query }).groups).toEqual([{ target: remote, host, sessions: [editor] }]);
    },
  );

  it("matches a foreground process when the command summary is unavailable", () => {
    const shell_states = new Map([[sessionKey(editor), {
      ...shell, prompt_phase: "unknown" as const, running_command: null, foreground_process_name: "nvim",
    }]]);
    expect(buildSidebarSessions({ ...data, shell_states, query: "nvim" }).groups)
      .toEqual([{ target: remote, host, sessions: [editor] }]);
  });

  it("finds a saved session by ID and ignores stale commands at the prompt", () => {
    expect(buildSidebarSessions({ ...data, query: "two" }).groups).toEqual([{ target: remote, host, sessions: [saved] }]);
    const shell_states = new Map([[sessionKey(editor), { ...shell, prompt_phase: "at_prompt" as const }]]);
    expect(buildSidebarSessions({ ...data, shell_states, query: "cargo" }).groups).toEqual([]);
  });

  it("excludes hidden tasks' local terminals while retaining remote sessions with the same ID", () => {
    const source = { ...data, interactive_tasks: [task] };
    expect(buildSidebarSessions({ ...source, query: "editor" })).toEqual({
      task_sessions: [], groups: [{ target: remote, host, sessions: [editor] }],
    });
    expect(buildSidebarSessions({ ...source, query: "local WATCH pnpm src/ui" })).toEqual({
      task_sessions: [task], groups: [],
    });
  });

  it("restores local sessions after the task releases its terminal", () => {
    const released = { ...task, active_run: {
      ...task.active_run!, interactive: { ...task.active_run!.interactive!, released: true },
    } };
    expect(buildSidebarSessions({ ...data, interactive_tasks: [released], query: "local" })).toEqual({
      task_sessions: [], groups: [{ target: LOCAL_TARGET, sessions: [local] }],
    });
  });
});
