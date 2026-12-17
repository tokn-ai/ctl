import { searchTerms } from "../../lib/searchTerms";
import { runningActivity } from "../../lib/shellState";
import type {
  ConnectionTarget,
  ManagedTask,
  SessionSummary,
  ShellStateSummary,
  WorkspaceHost,
} from "../../lib/types";
import type { Locale } from "../i18n/messages";
import { hostSearchText } from "../targets/hostSearch";
import { interactiveSessionId } from "../tasks/taskModel";
import { LOCAL_TARGET, sessionKey, targetKey, targetKeyFromSessionKey, targetLabel } from "../targets/targets";
import { workspaceTabKey } from "../workspace/workspaceModel";

interface SidebarSources {
  targets: readonly ConnectionTarget[];
  hosts: readonly WorkspaceHost[];
  sessions: readonly SessionSummary[];
  interactive_tasks: readonly ManagedTask[];
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  query: string;
  selected_key: string | null;
  locale: Locale;
}

export interface SidebarGroup {
  target: ConnectionTarget;
  host?: WorkspaceHost;
  sessions: SessionSummary[];
}

export function sidebarTaskKey(task: ManagedTask) {
  return workspaceTabKey({ kind: "task", host_id: "local", task_id: task.task_id });
}

export function buildSidebarSessions({
  targets, hosts, sessions, interactive_tasks, shell_states, query, locale, selected_key,
}: SidebarSources) {
  const matches = searchTerms(query, locale);
  const selected_host = selected_key ? targetKeyFromSessionKey(selected_key) : null;
  let selection: { name: string; host_key: string | null; filtered_out: boolean } | undefined;
  const task_sessions: ManagedTask[] = [];
  const task_session_ids = new Set<string>();
  for (const task of interactive_tasks) {
    const { definition } = task;
    const session_id = interactiveSessionId(task);
    if (!session_id) continue;
    // A hidden task still owns its local terminal. Never list it as an ordinary session.
    task_session_ids.add(session_id);
    const visible = !matches || matches(targetLabel(LOCAL_TARGET, locale), task.task_id, session_id,
      definition.name, definition.program, definition.working_directory);
    if (selected_key === sidebarTaskKey(task)) selection = { name: definition.name, host_key: null, filtered_out: !visible };
    if (visible) task_sessions.push(task);
  }

  const by_target = new Map<string, SessionSummary[]>();
  for (const session of sessions) {
    if (session.target.kind === "local" && task_session_ids.has(session.session_id)) continue;
    const key = targetKey(session.target);
    const rows = by_target.get(key);
    if (rows) rows.push(session);
    else by_target.set(key, [session]);
  }

  const by_id = new Map(hosts.map((host) => [host.host_id, host]));
  const groups: SidebarGroup[] = [];
  for (const target of targets) {
    const host_id = target.kind === "local" ? "local" : target.host_id;
    const host = host_id ? by_id.get(host_id) : undefined;
    const key = targetKey(target);
    let rows = by_target.get(key) ?? [];
    // Locate the selected row before filtering so that an absent session
    // and a session hidden by the current search stay distinguishable.
    const active = key === selected_host && rows.find((session) => sessionKey(session) === selected_key);
    const text = matches ? hostSearchText(target, host, locale) : "";
    const filter_rows = matches && !matches(text);
    if (filter_rows) {
      rows = rows.filter((session) => {
        const shell = shell_states.get(sessionKey(session));
        return matches(text, session.name, session.session_id, shell?.cwd, shell?.cwd_display, runningActivity(shell));
      });
    }
    if (active) selection = { name: active.name, host_key: key, filtered_out: !!filter_rows && !rows.includes(active) };
    if (!filter_rows || rows.length) groups.push({ target, host, sessions: rows });
  }
  return { task_sessions, groups, selection };
}
