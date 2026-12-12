import { useMemo, type ComponentProps } from "react";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import type { CommandArguments } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey } from "../../features/targets/targets";
import { managedTaskFor, taskState } from "../../features/tasks/taskModel";
import { workspaceTabKey } from "../../features/workspace/workspaceModel";
import type { ManagedTask, TaskTab, WorkspaceHost } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { TerminalTabs } from "./TerminalTabs";

interface WorkspaceTabsProps extends Pick<ComponentProps<typeof TerminalTabs>,
  "tabs" | "tab_order" | "host_colors" | "shellStates" | "session_layouts" | "activeSessionKey" | "canCreate" | "attachment_states"
  | "on_browse" | "on_reorder" | "unseen_output_keys" | "pinned_tab_keys" | "on_toggle_pin"
> {
  hosts: readonly WorkspaceHost[];
  task_tabs: readonly TaskTab[];
  tasks: readonly ManagedTask[];
  sidebar_visible: boolean;
  palette_shortcut_label: string;
  switch_tab_shortcut_label: string;
  can_switch_tab: boolean;
  on_toggle_sidebar(): void;
  on_open_task(tab: TaskTab): void;
  on_close_task(key: string): void;
  execute_command(id: string, args?: CommandArguments): void;
}

export function WorkspaceTabs({
  hosts,
  task_tabs,
  tasks,
  sidebar_visible,
  palette_shortcut_label,
  switch_tab_shortcut_label,
  can_switch_tab,
  on_toggle_sidebar,
  on_open_task,
  on_close_task,
  execute_command,
  ...terminal_tabs
}: WorkspaceTabsProps) {
  const { t, intl } = useLocale();
  const sidebar_label = sidebar_visible ? t("shell.hide_sidebar") : t("shell.show_sidebar");
  const switch_tab_label = t("tabs.switcher_title");
  const switch_hint = switch_tab_shortcut_label
    ? t("tabs.switcher_shortcut", { title: switch_tab_label, shortcut: switch_tab_shortcut_label })
    : switch_tab_label;
  const unseen = terminal_tabs.unseen_output_keys?.size ?? 0;
  const activity = unseen ? t("tabs.unseen_count", { count: unseen }) : undefined;
  const extra_tabs = useMemo(() => task_tabs.map((tab) => {
    const task = managedTaskFor(tasks, tab);
    return {
      tab_key: workspaceTabKey(tab),
      title: task?.definition.name ?? t("shell.saved_task"),
      host: tab.host_id === "local"
        ? t("shell.local")
        : hosts.find((host) => host.host_id === tab.host_id)?.name ?? tab.host_id,
      host_id: tab.host_id,
      status: task ? taskState(task) : "unknown" as const,
    };
  }), [task_tabs, tasks, hosts, t]);

  return <TerminalTabs
    {...terminal_tabs}
    leading_actions={(
      <button
        type="button"
        id="workspace-sidebar-toggle"
        className="terminal-tab-new"
        aria-label={sidebar_label}
        title={sidebar_label}
        aria-expanded={sidebar_visible}
        aria-controls="workspace-sidebar"
        onClick={on_toggle_sidebar}
      >
        <Icon name="panel_left" />
      </button>
    )}
    trailing_actions={<>
      <button
        type="button"
        className="terminal-tab-new terminal-tab-switch"
        aria-label={switch_tab_label}
        aria-description={activity}
        title={activity ? `${switch_hint}\n${activity}` : switch_hint}
        aria-haspopup="dialog"
        disabled={!can_switch_tab}
        onClick={() => execute_command(COMMAND_IDS.switchTab)}
      >
        <Icon name="search" />
        {unseen > 0 && (
          <span className="terminal-tab-count" aria-hidden="true">{unseen > 9 ? "9+" : intl.formatNumber(unseen)}</span>
        )}
      </button>
      <button
        type="button"
        className="terminal-tab-new"
        aria-label={t("command.category_commands")}
        title={t("shell.commands_shortcut", { v1: palette_shortcut_label })}
        onClick={() => execute_command(COMMAND_IDS.showPalette)}
      >
        <Icon name="command" />
      </button>
    </>}
    extra_tabs={extra_tabs}
    on_select_extra={(key) => {
      const tab = task_tabs.find((item) => workspaceTabKey(item) === key);
      if (tab) on_open_task(tab);
    }}
    on_close_extra={on_close_task}
    onSelect={(session) => execute_command(COMMAND_IDS.selectSession, { session_key: sessionKey(session) })}
    onClose={(session) => execute_command(COMMAND_IDS.disconnect, { session_key: sessionKey(session) })}
    on_rename={(session) => execute_command(COMMAND_IDS.renameSession, { session_key: sessionKey(session) })}
    onCreate={() => execute_command(COMMAND_IDS.newTab)}
  />;
}
