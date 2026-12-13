import { describe, expect, it } from "vitest";
import { terminalPaneTitle } from "../../lib/shellState";
import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { buildRecentTabs, filterRecentTabs } from "./recentTabs";
import { tabShellPresentation } from "./tabShellPresentation";
import { formatTerminalTitle } from "./terminalTitle";

const session: SessionSummary = {
  session_id: "workspace", name: "Work", target: { kind: "local" }, view_id: "layout", terminal_id: "editor",
  next_sequence: "90", status: "running", terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null },
};
const key = sessionKey(session);
const primary: ShellStateSummary = {
  shell_type: "zsh", cwd: "/work/editor", cwd_display: "~/editor", prompt_phase: "running",
  running_command: "vim", tui_hint: "alternate_screen", revision: "80", observed_sequence: "90",
};
const secondary: ShellStateSummary = {
  ...primary, cwd: "/work/build", cwd_display: "~/build", running_command: "cargo check", tui_hint: "inline",
  revision: "1", observed_sequence: "2",
};
const focused_pane = { session_key: key, view_id: session.view_id, terminal_id: "build", shell_state: secondary };
const source = {
  active_tab: session, selected_key: key, focused_pane, session, shell_state: primary,
  tab_cache: new Map([[key, primary]]), session_cache: new Map([[key, primary]]),
};

describe("active tab shell information", () => {
  it("uses each pane's own revision and searches the visible command without overwriting the primary session", () => {
    const view = tabShellPresentation(source);
    expect(view.directory).toEqual({ session_key: key, cwd: secondary.cwd, display: secondary.cwd_display });
    expect(view.status_shell).toBe(secondary);
    expect(formatTerminalTitle(session, view.active_shell_state).text).toBe("~/build — cargo check");
    const tabs = buildRecentTabs({
      tabs: [session], shell_states: view.displayed_tabs, tab_order: [key],
      hosts: [], attachment_states: new Map(), recent_keys: [key], task_tabs: [], tasks: [],
    });
    expect(filterRecentTabs(tabs, "cargo /work/build")).toMatchObject([{ title: "Work", directory: "~/build" }]);
    expect(filterRecentTabs(tabs, "vim")).toHaveLength(0);
    expect(view.displayed_sessions.get(key)).toBe(secondary);
    expect(source.tab_cache.get(key)).toBe(primary);
    expect(source.session_cache.get(key)).toBe(primary);
    const restored = tabShellPresentation({ ...source, focused_pane: null });
    expect(restored.displayed_tabs.get(key)).toBe(primary);
    expect(restored.displayed_sessions.get(key)).toBe(primary);
  });

  it("limits the focused command and folder to the current session even with identical IDs on another host", () => {
    const other = sessionKey({ ...session, target: { kind: "ssh", host_id: "other", destination: "route" } });
    const session_cache = new Map([[key, primary], [other, primary]]);
    const view = tabShellPresentation({ ...source, session_cache });
    expect(view.displayed_sessions.get(other)).toBe(primary);
    expect(view.displayed_sessions.get(key)).toBe(secondary);
    expect(session_cache.get(key)).toBe(primary);
  });

  it("keeps the last known primary folder in the sidebar when the live shell is unavailable", () => {
    const view = tabShellPresentation({
      ...source, shell_state: null,
      focused_pane: { ...focused_pane, terminal_id: session.terminal_id, shell_state: null },
    });
    expect(view.displayed_sessions.get(key)).toBe(primary);
    expect(view.displayed_tabs.has(key)).toBe(false);
    expect(view.directory).toBeNull();
    expect(view.status_shell).toBeNull();
  });

  it("keeps an exited split's last folder available for review without enabling quick creation", () => {
    const focused = { ...focused_pane, shell_state: null, exited_shell: secondary };
    const view = tabShellPresentation({ ...source, focused_pane: focused });
    expect(view.status_shell).toBe(secondary);
    expect(view.focused_exit).toBe(true);
    expect(view.directory).toBeNull();
    expect(view.displayed_tabs.has(key)).toBe(false);
    expect(view.displayed_sessions.has(key)).toBe(false);
    const stale = tabShellPresentation({ ...source, focused_pane: { ...focused, view_id: "old" } });
    expect(stale.status_shell).toBe(primary);
    expect(stale.focused_exit).toBe(false);
  });

  it("keeps the session name when a focused secondary pane has no shell data", () => {
    const view = tabShellPresentation({ ...source, focused_pane: { ...focused_pane, shell_state: null } });
    expect(view.directory).toBeNull();
    expect(view.status_shell).toBeNull();
    expect(view.displayed_tabs.has(key)).toBe(false);
    expect(view.displayed_sessions.has(key)).toBe(false);
    expect(formatTerminalTitle(session, view.active_shell_state).text).toBe("Work");
  });

  it("can describe a command without offering an unknown directory or keeping a completed command", () => {
    const shell_state = { ...secondary, cwd: null, cwd_display: null };
    const view = tabShellPresentation({ ...source, focused_pane: { ...focused_pane, shell_state } });
    expect(view.directory).toBeNull();
    expect(formatTerminalTitle(session, view.active_shell_state).text).toBe("Work — cargo check");
    const prompt = { ...secondary, prompt_phase: "at_prompt" } as const;
    expect(terminalPaneTitle(prompt)).toBe("zsh · ~/build");
    expect(formatTerminalTitle(session, prompt).command).toBe("zsh");
  });

  it.each([
    { selected_key: "other" },
    { active_tab: { ...session, session_id: "other" } },
    { focused_pane: { ...focused_pane, view_id: "replaced" } },
    { focused_pane: { ...focused_pane, session_key: "other" } },
  ])("does not use another tab or view's focus (%#)", (change) => {
    const view = tabShellPresentation({ ...source, ...change });
    expect(view.directory).toBeNull();
    expect(view.displayed_tabs.get(key)).toBe(primary);
    expect(view.displayed_sessions.get(key)).toBe(primary);
  });

  it("rejects identical tab keys from a replaced remote", () => {
    const remote = (remote_id: string): SessionSummary => ({
      ...session, target: { kind: "ssh", destination: "route", host_id: "build", remote_info: { remote_id, agent_version: "1" } },
    });
    const active_tab = remote("before");
    const selected_key = sessionKey(active_tab);
    const view = tabShellPresentation({ ...source, selected_key, active_tab, session: remote("after"),
      focused_pane: { ...focused_pane, session_key: selected_key } });
    expect(view.attached_key).toBeNull();
    expect(view.active_shell_state).toBeNull();
    expect(view.displayed_sessions.has(selected_key)).toBe(false);
    expect(view.directory).toBeNull();
    expect(view.status_shell).toBeNull();
  });
});
