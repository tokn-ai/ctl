import { foldSearchText, searchWords } from "../../lib/searchTerms";
import type { AttachmentViewState, ManagedTask, SessionSummary, ShellStateSummary, SshConnectionTarget, TaskTab, WorkspaceHost } from "../../lib/types";
import { translate, type Locale } from "../i18n/messages";
import { sessionKey, targetKey, targetLabel } from "../targets/targets";
import { managedTaskFor, taskState } from "../tasks/taskModel";
import { hostColor, hostIdColor } from "../workspace/hostColor";
import { workspaceTabKey } from "../workspace/workspaceModel";
import { terminalTabStatus } from "./terminalTabStatus";
import { formatTerminalTitle } from "./terminalTitle";

const context_fields = ["command", "program", "path", "host"] as const;
type ContextField = (typeof context_fields)[number];

export interface RecentTabOption {
  tab_key: string;
  kind: "session" | "task";
  title: string;
  host: string;
  directory?: string;
  status?: string;
  host_color?: string;
  search_context?: Partial<Record<ContextField, string | null>>;
}

interface TabResult extends RecentTabOption {
  matches?: { field: ContextField; terms: string }[];
}

function sshNames(target: SshConnectionTarget) {
  return [target.destination, target.hostname, target.ssh_config_alias].join(" ");
}

interface RecentTabSources {
  tabs: readonly SessionSummary[];
  task_tabs: readonly TaskTab[];
  tasks: readonly ManagedTask[];
  hosts: readonly WorkspaceHost[];
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  attachment_states: ReadonlyMap<string, AttachmentViewState>;
  tab_order: readonly string[];
  recent_keys: readonly string[];
  host_colors?: Readonly<Record<string, string>>;
  locale?: Locale;
}

export function rememberRecentTab(keys: readonly string[], active_key: string | null): readonly string[] {
  if (active_key === null || keys[0] === active_key) return keys;
  return [active_key, ...keys.filter((key) => key !== active_key)];
}

export function buildRecentTabs({
  tabs, task_tabs, tasks, hosts, shell_states, attachment_states, tab_order, recent_keys,
  host_colors, locale = "en",
}: RecentTabSources): RecentTabOption[] {
  const open_tabs = new Map<string, RecentTabOption>();
  const local_label = translate(locale, "shell.local");

  for (const tab of tabs) {
    const tab_key = sessionKey(tab);
    const { target } = tab;
    const shell_state = shell_states.get(tab_key) ?? null;
    const terminal_title = formatTerminalTitle(tab, shell_state);
    const title = tab.name || terminal_title.path;
    const host_id = target.kind === "local" ? "local" : target.host_id ?? targetKey(target);
    open_tabs.set(tab_key, {
      tab_key,
      kind: "session",
      title,
      host: target.kind === "local" ? local_label : targetLabel(target, locale),
      directory: terminal_title.path !== title ? terminal_title.path : undefined,
      status: translate(locale, terminalTabStatus(tab, attachment_states.get(tab_key)).label_id),
      host_color: hostColor(target, host_colors?.[host_id]),
      search_context: {
        command: terminal_title.command,
        path: shell_state?.cwd,
        host: target.kind === "ssh" ? sshNames(target) : undefined,
      },
    });
  }

  for (const tab of task_tabs) {
    const tab_key = workspaceTabKey(tab);
    const local = tab.host_id === "local";
    const task = managedTaskFor(tasks, tab);
    const host = hosts.find((item) => item.host_id === tab.host_id);
    open_tabs.set(tab_key, {
      tab_key,
      kind: "task",
      title: task?.definition.name ?? translate(locale, "shell.saved_task"),
      host: local ? local_label : host?.name ?? tab.host_id,
      directory: task?.definition.working_directory ?? undefined,
      status: translate(locale, `tasks.state_${task ? taskState(task) : "unknown"}`),
      host_color: hostIdColor(tab.host_id, host_colors?.[tab.host_id]),
      search_context: {
        program: task?.definition.program,
        host: host?.connection_methods.map((method) => sshNames(method.target)).join(" "),
      },
    });
  }

  const ordered_keys = new Set([...recent_keys, ...tab_order, ...open_tabs.keys()]);
  return Array.from(ordered_keys).flatMap((key) => {
    const tab = open_tabs.get(key);
    return tab ? [tab] : [];
  });
}

export function filterRecentTabs(
  tabs: readonly RecentTabOption[],
  query: string,
  locale?: Locale,
): TabResult[] {
  const words = searchWords(query, locale);
  if (!words.size) return [...tabs];
  const results: TabResult[] = [];
  for (const tab of tabs) {
    const visible = foldSearchText([tab.title, tab.host, tab.directory, tab.status].join(" "), locale);
    const missing = new Map(words);
    for (const term of missing.keys()) {
      if (visible.includes(term)) missing.delete(term);
    }
    if (!missing.size) {
      results.push(tab);
      continue;
    }

    // Report only words the user typed, never the surrounding command or SSH details.
    const matches: NonNullable<TabResult["matches"]> = [];
    for (const field of context_fields) {
      const value = tab.search_context?.[field];
      if (!value) continue;
      const text = foldSearchText(value, locale);
      const found: string[] = [];
      for (const [term, original] of missing) {
        if (!text.includes(term)) continue;
        missing.delete(term);
        found.push(original);
      }
      if (found.length) matches.push({ field, terms: found.join(" ") });
      if (!missing.size) break;
    }
    if (!missing.size) results.push({ ...tab, matches });
  }
  return results;
}
