import { describe, expect, it } from "vitest";
import type { ManagedTask, SessionSummary, ShellStateSummary, TaskTab } from "../../lib/types";
import { initialAttachmentState } from "../attachment/attachmentState";
import { sessionKey } from "../targets/targets";
import { workspaceTabKey } from "../workspace/workspaceModel";
import { buildRecentTabs, filterRecentTabs, rememberRecentTab } from "./recentTabs";

const local: SessionSummary = {
  target: { kind: "local" },
  session_id: "api",
  name: "api",
  status: "running",
  next_sequence: "0",
  terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
};
const development: SessionSummary = {
  ...local,
  target: { kind: "ssh", host_id: "development", host_name: "Development Lab", destination: "testing.example", ssh_config_alias: "build-pool" },
};
const shell_state: ShellStateSummary = {
  shell_type: "zsh",
  cwd: "/workspace/services/api",
  cwd_display: "~/services/api",
  prompt_phase: "running",
  running_command: "cargo test",
  tui_hint: "inline",
  revision: "1",
  observed_sequence: "1",
};
const local_task: TaskTab = { kind: "task", host_id: "local", task_id: "checks" };
const remote_task: TaskTab = { ...local_task, host_id: "development" };
const checks: ManagedTask = {
  task_id: "checks",
  definition: { name: "Checks", program: "pnpm", arguments: ["test"], working_directory: "/workspace", execution_mode: "background" },
  desired_state: "running",
  active_run: { run_id: "1", state: "running", started_at_ms: 1, ended_at_ms: null, exit_code: null },
  last_run: null,
};
const sources = {
  tabs: [local, development],
  task_tabs: [local_task],
  tasks: [checks],
  hosts: [{ host_id: "development", name: "Development Lab", preferred_method_id: null, connection_methods: [] }],
  shell_states: new Map([[sessionKey(local), shell_state], [sessionKey(development), shell_state]]),
  attachment_states: new Map([[sessionKey(development), { ...initialAttachmentState(), phase: "attached" as const }]]),
  tab_order: [sessionKey(development), workspaceTabKey(local_task), sessionKey(local)],
  recent_keys: [],
};

describe("recent tabs", () => {
  it("moves the active tab to the front without duplicating keys", () => {
    const keys = [sessionKey(local), workspaceTabKey(local_task)];
    expect(rememberRecentTab(keys, null)).toBe(keys);
    expect(rememberRecentTab(keys, keys[0])).toBe(keys);
    expect(rememberRecentTab(keys, keys[1])).toEqual([keys[1], keys[0]]);
  });

  it("orders current tabs by recency, then strip order, then unindexed tabs", () => {
    const closed_key = workspaceTabKey(remote_task);
    const recent_keys = [closed_key, workspaceTabKey(local_task), workspaceTabKey(local_task)];
    const tab_order = [closed_key, sessionKey(development)];
    const rows = buildRecentTabs({ ...sources, recent_keys, tab_order });
    expect(rows.map((row) => row.tab_key)).toEqual([
      workspaceTabKey(local_task), sessionKey(development), sessionKey(local),
    ]);
    expect(buildRecentTabs({ ...sources, tabs: [local], recent_keys }).map((row) => row.tab_key))
      .toEqual([workspaceTabKey(local_task), sessionKey(local)]);
  });

  it("matches host, directory, and activity across otherwise identical session tabs", () => {
    const rows = buildRecentTabs({ ...sources, host_colors: { development: "#c39aeb" } });
    expect(rows.slice(0, 1)).toMatchObject([{
      title: "api", host: "Development Lab", directory: "~/services/api", status: "Live", host_color: "#c39aeb",
    }]);
    expect(filterRecentTabs(rows, "   ")).toEqual(rows);
    expect(filterRecentTabs(rows, "services/api").map((row) => row.tab_key))
      .toEqual([sessionKey(development), sessionKey(local)]);
    expect(filterRecentTabs(rows, "ｌａｂ CARGO /workspace").map((row) => row.tab_key))
      .toEqual([sessionKey(development)]);
    expect(filterRecentTabs(rows, "testing.example api").map((row) => row.tab_key))
      .toEqual([sessionKey(development)]);
    expect(filterRecentTabs(rows, "ｌａｂ CARGO ｃａｒｇｏ /workspace build-pool services/api")).toMatchObject([{
      tab_key: sessionKey(development),
      matches: [
        { field: "command", terms: "CARGO" },
        { field: "path", terms: "/workspace" },
        { field: "host", terms: "build-pool" },
      ],
    }]);
    expect(filterRecentTabs(rows, "cargo build-pool unmatched")).toEqual([]);
  });

  it("keeps task tabs scoped to their host when their task IDs match", () => {
    const rows = buildRecentTabs({
      ...sources,
      task_tabs: [local_task, remote_task],
      recent_keys: [workspaceTabKey(remote_task)],
    });
    expect(rows[0]).toMatchObject({
      tab_key: workspaceTabKey(remote_task), kind: "task", title: "Saved task", host: "Development Lab",
    });
    expect(filterRecentTabs(rows, "local pnpm /workspace")).toMatchObject([{
      tab_key: workspaceTabKey(local_task), kind: "task", title: "Checks", directory: "/workspace", status: "running",
      matches: [{ field: "program", terms: "pnpm" }],
    }]);
  });
});
