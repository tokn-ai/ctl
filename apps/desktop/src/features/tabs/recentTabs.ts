import type { AttachmentViewState, ManagedTask, SessionSummary, ShellStateSummary, TaskTab, WorkspaceHost } from "../../lib/types";
import { translate, type Locale } from "../i18n/messages";
import { sessionKey, targetKey, targetLabel } from "../targets/targets";
import { taskState } from "../tasks/taskModel";
import { hostColor, hostIdColor } from "../workspace/hostColor";
import { workspaceTabKey } from "../workspace/workspaceModel";
import { terminalTabStatus } from "./terminalTabStatus";
import { formatTerminalTitle } from "./terminalTitle";

export interface RecentTabOption {
  tab_key: string;
  kind: "session" | "task";
  title: string;
  host: string;
  directory?: string;
  status?: string;
  host_color?: string;
  keywords?: readonly string[];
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
      keywords: [terminal_title.command ?? "", shell_state?.cwd ?? "",
        ...(target.kind === "ssh" ? [target.destination, target.hostname ?? ""] : [])],
    });
  }

  for (const tab of task_tabs) {
    const tab_key = workspaceTabKey(tab);
    const local = tab.host_id === "local";
    // Only the local task daemon contributes ManagedTask records to this window.
    const task = local ? tasks.find((item) => item.task_id === tab.task_id) : undefined;
    const host = hosts.find((item) => item.host_id === tab.host_id);
    open_tabs.set(tab_key, {
      tab_key,
      kind: "task",
      title: task?.definition.name ?? translate(locale, "shell.saved_task"),
      host: local ? local_label : host?.name ?? tab.host_id,
      directory: task?.definition.working_directory ?? undefined,
      status: translate(locale, `tasks.state_${task ? taskState(task) : "unknown"}`),
      host_color: hostIdColor(tab.host_id, host_colors?.[tab.host_id]),
      keywords: [task?.definition.program ?? "", ...(host?.connection_methods.map((method) => method.target.destination) ?? [])],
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
): RecentTabOption[] {
  const normalized_query = query.normalize("NFKC").trim().toLocaleLowerCase(locale);
  if (!normalized_query) return [...tabs];
  const terms = normalized_query.split(/\s+/);
  return tabs.filter((tab) => {
    const searchable = [tab.title, tab.host, tab.directory, tab.status, ...(tab.keywords ?? [])]
      .join(" ").normalize("NFKC").toLocaleLowerCase(locale);
    return terms.every((term) => searchable.includes(term));
  });
}
