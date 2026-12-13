import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { displayWorkingDirectory } from "../../lib/shellState";
import { sameShellHost } from "../sessions/shellFolders";
import { hasNewerRevision, type ShellStateCache } from "../shell/shellStateCache";
import { sessionKey } from "../targets/targets";
import type { FocusedPane } from "../terminal/useFocusedPane";

interface TabShellSources {
  active_tab: SessionSummary | null;
  selected_key: string | null;
  focused_pane: FocusedPane | null;
  session: SessionSummary | null;
  shell_state: ShellStateSummary | null;
  session_cache: ShellStateCache;
  tab_cache: ShellStateCache;
}

export function tabShellPresentation({
  active_tab, selected_key, focused_pane, session, shell_state, session_cache, tab_cache,
}: TabShellSources) {
  const active_key = active_tab && sessionKey(active_tab);
  const observed_key = session && sessionKey(session);
  const attached_key = session && active_tab && observed_key === active_key && !sameShellHost(active_tab.target, session.target)
    ? null : observed_key;
  const active_pane = session && attached_key === active_key && selected_key === active_key &&
    focused_pane?.session_key === active_key && focused_pane.view_id === session.view_id ? focused_pane : null;

  const displayed_sessions = new Map(session_cache);
  const displayed_tabs = new Map([...session_cache, ...tab_cache]);
  if (attached_key && shell_state) {
    displayed_sessions.set(attached_key, shell_state);
    const cached = displayed_tabs.get(attached_key);
    if (!cached || !hasNewerRevision(cached, shell_state)) displayed_tabs.set(attached_key, shell_state);
  }

  // Keep the primary row's last known folder through disconnects. A focused
  // split has its own revisions and must never inherit the primary folder.
  if (active_pane) {
    const { session_key, shell_state, terminal_id } = active_pane;
    const displays = terminal_id === session?.terminal_id ? [displayed_tabs] : [displayed_tabs, displayed_sessions];
    for (const display of displays) {
      if (shell_state) display.set(session_key, shell_state);
      else display.delete(session_key);
    }
  }
  const active_shell_state = active_key ? displayed_tabs.get(active_key) ?? null : null;
  const directory = active_pane && active_pane.shell_state?.cwd ? {
    session_key: active_pane.session_key,
    cwd: active_pane.shell_state.cwd,
    display: displayWorkingDirectory(active_pane.shell_state) || active_pane.shell_state.cwd,
  } : null;
  const status_shell = active_pane ? active_pane.shell_state ?? active_pane.exited_shell ?? null : attached_key ? shell_state : null;
  return { attached_key, directory, active_shell_state, displayed_sessions, displayed_tabs,
    status_shell, has_focused_pane: !!active_pane, focused_exit: !!active_pane?.exited_shell, secondary: active_pane?.secondary };
}
