import { describe, expect, it } from "vitest";
import type { ConnectionTarget, SessionSummary, ShellStateSummary, SshConnectionTarget } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { directoryDraftKey, matchingFolders, shellFolders } from "./shellFolders";

const local: ConnectionTarget = { kind: "local" };
const build: SshConnectionTarget = {
  kind: "ssh", host_id: "builder", destination: "route", method_id: "office",
  remote_info: { remote_id: "first", agent_version: "1" },
};

function workspace() {
  const sessions: SessionSummary[] = [];
  const shell_states = new Map<string, ShellStateSummary>();
  function add(target: ConnectionTarget, name: string, cwd: string | null, cwd_display: string | null = null,
    status: SessionSummary["status"] = "unknown", last_seen_at_ms = 0) {
    const session: SessionSummary = {
      target, name, session_id: name, status, next_sequence: "0", last_seen_at_ms,
      terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
    };
    sessions.push(session);
    const key = sessionKey(session);
    shell_states.set(key, { cwd, cwd_display, observed_sequence: "1", revision: "1", prompt_phase: "at_prompt",
      shell_type: "zsh", running_command: null, tui_hint: "inline" });
    return key;
  }
  return { sessions, shell_states, add };
}

describe("working folders from existing sessions", () => {
  it("prioritizes the active session and recent tabs, then the most recently seen sessions", () => {
    const data = workspace();
    data.add(local, "Old", "/old");
    data.add(local, "New", "/new", null, "running", 456);
    const recent = data.add(local, "Build", "/work/project", "~/project");
    const active = data.add(local, "Docs", "/docs");
    data.add(local, "Preview", "/work/project", "~/project");
    const rows = shellFolders(local, { ...data, recent_keys: [recent], active_key: active });
    expect(rows.map(({ display }) => display)).toEqual(["/docs", "~/project", "/new", "/old"]);
    expect(matchingFolders(rows, "preview proJ", "en")).toEqual([
      { name: "Preview", path: "~/project", cwd: "/work/project", count: 2 },
    ]);
    expect(matchingFolders(rows, "/work", "en")[0].path).toBe("/work/project");
  });

  it("keeps other hosts and conflicting known remote identities out of suggestions and drafts", () => {
    const data = workspace();
    const other = { ...build, remote_info: { remote_id: "second", agent_version: "1" } };
    const alternate = { ...build, destination: "alternative", method_id: "home" };
    data.add(build, "First", "/first");
    data.add(alternate, "Second", "/second");
    data.add(other, "Reused ID", "/wrong");
    data.add({ ...build, host_id: "other" }, "Other host", "/elsewhere");
    data.add(local, "Local", "/local");
    expect(shellFolders(build, data).map(({ cwd }) => cwd)).toEqual(["/first", "/second"]);
    expect(directoryDraftKey(other)).not.toBe(directoryDraftKey(build));
    expect(directoryDraftKey(alternate)).toBe(directoryDraftKey(build));
  });

  it("ignores finished, missing and task-owned local terminals and unusable paths", () => {
    const data = workspace();
    data.add(local, "Gone", "/gone", null, "exited");
    data.add(local, "Missing", "/missing", null, "missing");
    data.add(local, "Task", "/task");
    data.add(build, "Task", "/shell");
    data.add(local, "No raw path", null, "~/preview");
    data.add(local, "Multiline", "/line\nbreak");
    data.add(local, "Empty", " ");
    const source = { ...data, managed_ids: new Set(["Task"]) };
    expect(shellFolders(local, source)).toEqual([]);
    expect(shellFolders(build, source)[0].cwd).toBe("/shell");
  });

  it("disambiguates identical display paths and preserves raw path spelling", () => {
    const data = workspace();
    data.add(local, "One", "/first/project", "~/project");
    data.add(local, "Two", "/second/project", "~/project");
    data.add(local, "Spaces", "/project with spaces ");
    expect(shellFolders(local, data).map(({ display }) => display))
      .toEqual(["/first/project", "/second/project", "/project with spaces "]);
  });
});
