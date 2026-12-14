import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { displayWorkingDirectory, folderState } from "../../lib/shellState";
import { sessionHasEnded } from "../sessions/sessionObservation";
import { sameShellHost } from "../sessions/shellFolders";
import { hasNewerRevision, type ShellStateCache } from "../shell/shellStateCache";
import { sessionKey } from "../targets/targets";
import type { FocusedPane } from "../terminal/useFocusedPane";

interface TabShellSources {
  sessions: readonly SessionSummary[];
  active_tab: SessionSummary | null;
  selected_key: string | null;
  focused_pane: FocusedPane | null;
  session: SessionSummary | null;
  shell_state: ShellStateSummary | null;
  session_cache: ShellStateCache;
  tab_cache: ShellStateCache;
}

export function tabShellPresentation({
  sessions, active_tab, selected_key, focused_pane, session, shell_state, session_cache, tab_cache,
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

  // Inspection can report a missing shell without sending a final snapshot.
  // Keep its folder for display, without reviving an old command or prompt.
  for (const saved of sessions) {
    if (!sessionHasEnded(saved)) continue;
    const key = sessionKey(saved);
    for (const display of [displayed_sessions, displayed_tabs]) {
      const cached = display.get(key);
      if (cached) display.set(key, folderState(cached.cwd, cached.cwd_display));
    }
  }

  // Keep the primary row's last folder through disconnects. A retained
  // pane, including the primary, owns its final folder in both lists.
  const focused_exit = active_pane?.exited_shell !== undefined;
  if (active_pane) {
    const { session_key, shell_state, terminal_id, exited_shell } = active_pane;
    // A saved session can be reported missing before the host supplies
    // a view. Keep its saved label, but never fill in a named pane's path.
    const saved = focused_exit && !active_pane.view_id && !terminal_id ? session_cache.get(session_key) : null;
    const last = exited_shell ?? saved;
    const shown = last ? folderState(last.cwd, last.cwd_display) : shell_state;
    const displays = !focused_exit && terminal_id === session?.terminal_id ? [displayed_tabs] : [displayed_tabs, displayed_sessions];
    for (const display of displays) {
      if (shown) display.set(session_key, shown);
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
    status_shell, has_focused_pane: !!active_pane, focused_exit, secondary: active_pane?.secondary };
}
