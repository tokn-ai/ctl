import { searchTerms } from "../../lib/searchTerms";
import type {
  ConnectionTarget,
  ManagedTask,
  SessionSummary,
  ShellStateSummary,
  SshConnectionTarget,
  WorkspaceHost,
} from "../../lib/types";
import type { Locale } from "../i18n/messages";
import { LOCAL_TARGET, sessionKey, targetKey, targetLabel } from "../targets/targets";

interface SidebarSources {
  targets: readonly ConnectionTarget[];
  hosts: readonly WorkspaceHost[];
  sessions: readonly SessionSummary[];
  interactive_tasks: readonly ManagedTask[];
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  query: string;
  locale: Locale;
}

interface SidebarGroup {
  target: ConnectionTarget;
  host?: WorkspaceHost;
  sessions: SessionSummary[];
}

function sshFields(target: SshConnectionTarget) {
  return [target.destination, target.hostname, target.ssh_config_alias];
}

function hostText(target: ConnectionTarget, host: WorkspaceHost | undefined, locale: Locale) {
  return [
    targetLabel(target, locale), host?.name,
    ...(target.kind === "ssh" ? sshFields(target) : []),
    ...(host?.connection_methods.flatMap((method) => [
      method.name, method.ssh_config_alias, ...sshFields(method.target),
    ]) ?? []),
  ].join(" ");
}

export function buildSidebarSessions({
  targets, hosts, sessions, interactive_tasks, shell_states, query, locale,
}: SidebarSources) {
  const matches = searchTerms(query, locale);
  const task_sessions: ManagedTask[] = [];
  const task_session_ids = new Set<string>();
  for (const task of interactive_tasks) {
    const { definition } = task;
    const terminal = task.active_run?.interactive;
    if (definition.execution_mode !== "interactive" || !terminal?.session_id || terminal.released) continue;
    // A hidden task still owns its local terminal. Never list it as an ordinary session.
    task_session_ids.add(terminal.session_id);
    if (!matches || matches(targetLabel(LOCAL_TARGET, locale), task.task_id, terminal.session_id,
      definition.name, definition.program, definition.working_directory)) {
      task_sessions.push(task);
    }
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
    let rows = by_target.get(targetKey(target)) ?? [];
    if (matches) {
      const text = hostText(target, host, locale);
      if (!matches(text)) {
        rows = rows.filter((session) => {
          const shell = shell_states.get(sessionKey(session));
          return matches(text, session.name, session.session_id, shell?.cwd, shell?.cwd_display,
            shell?.prompt_phase === "running" ? shell.running_command : null);
        });
        if (!rows.length) continue;
      }
    }
    groups.push({ target, host, sessions: rows });
  }
  return { task_sessions, groups };
}
