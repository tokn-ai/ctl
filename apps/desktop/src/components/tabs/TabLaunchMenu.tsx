import { useCallback, useId, useState, useSyncExternalStore } from "react";
import type { TabLaunchSource } from "../../features/commands/terminalCommands";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useCommandEnvironment, useEffectiveCommands, type CommandEnvironment } from "../../features/commands/CommandContext";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import type { WorkspaceTabSummary } from "../../features/workspace/workspaceTabs";
import { useLocale } from "../../features/i18n/LocaleContext";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { ActionMenu } from "../ui/ActionMenu";

const actions = [
  [COMMAND_IDS.newShell, "terminal"],
  [COMMAND_IDS.addExistingSession, "plug"],
  [COMMAND_IDS.reopenClosedTab, "undo"],
] as const;

interface LaunchButtonProps {
  launch_source?: TabLaunchSource | null;
}

export interface TabLaunchMenuProps extends LaunchButtonProps {
  get_recently_closed?(): readonly WorkspaceTabSummary[];
}

interface LaunchItemsProps extends Pick<TabLaunchMenuProps, "get_recently_closed"> {
  environment: CommandEnvironment;
  on_select(id: string, tab_key?: string): void;
}

function LaunchItems({ environment, get_recently_closed, on_select }: LaunchItemsProps) {
  const { t } = useLocale();
  const commands = useEffectiveCommands(environment.dispatcher);
  const platform = detectShortcutPlatform();
  // Keep targets stationary under the pointer until dismissal. The dispatcher
  // still checks each key against the live workspace before enabling or opening it.
  const [closed] = useState(() => get_recently_closed?.() ?? []);
  return actions.map(([id, icon]) => {
    const command = commands.find((item) => item.id === id);
    if (!command) return null;
    const binding = environment.keybinding(id);
    const shortcut = binding && formatKeybinding(binding, platform);
    const reopen = id === COMMAND_IDS.reopenClosedTab;
    if (reopen && closed.length > 1) {
      return <ClosedTabItems key={id} tabs={closed} shortcut={shortcut}
        dispatcher={environment.dispatcher} on_select={on_select} />;
    }
    const target = reopen ? closed[0] : undefined;
    const enabled = target ? environment.dispatcher.canExecute(id, { tab_key: target.tab_key }) : command.enabled;
    const detail = target ? t("tabs.title", { title: target.name, host: target.host }) : command.detail;
    return (
      <button
        key={id}
        type="button"
        role="menuitem"
        tabIndex={-1}
        className="terminal-tab-launch-item"
        aria-label={command.title}
        aria-description={detail}
        title={enabled ? detail : command.disabledReason}
        disabled={!enabled}
        onClick={() => on_select(id, target?.tab_key)}
      >
        <Icon name={icon} size={15} />
        <span>{command.title}</span>
        {shortcut && <kbd>{shortcut}</kbd>}
        {detail && <small>{detail}</small>}
      </button>
    );
  });
}

interface ClosedTabItemsProps extends Pick<CommandEnvironment, "dispatcher"> {
  tabs: readonly WorkspaceTabSummary[];
  shortcut?: string;
  on_select: LaunchItemsProps["on_select"];
}

function ClosedTabItems({ tabs, shortcut, dispatcher, on_select }: ClosedTabItemsProps) {
  const { t } = useLocale();
  const label = useId();
  const command = COMMAND_IDS.reopenClosedTab;
  return <>
    <div id={label} className="terminal-tab-history-title">{t("workspace.recently_closed")}</div>
    <div className="terminal-tab-history" role="group" aria-labelledby={label}>
      {tabs.map(({ tab_key, name, host, kind, pinned, directory }, index) => {
        const title = t("tabs.title", { title: name, host });
        const detail = [kind === "task" && t("shell.saved_task"), pinned && t("tabs.pinned"), directory]
          .filter(Boolean).join(" · ");
        return (
          <button key={tab_key} type="button" role="menuitem" tabIndex={-1}
            className="terminal-tab-launch-item"
            aria-label={title} aria-description={detail || undefined}
            title={detail ? `${title}\n${detail}` : title}
            disabled={!dispatcher.canExecute(command, { tab_key })}
            onClick={() => on_select(command, tab_key)}
          >
            <Icon name={kind === "task" ? "tasks" : kind === "local" ? "monitor" : "server"} size={15} />
            <span className="terminal-tab-history-name">{pinned && <Icon name="pin" size={13} />}{name}</span>
            {index === 0 && shortcut && <kbd>{shortcut}</kbd>}
            <small><span>{host}</span>{directory && <> · <DirectoryLabel directory={directory} /></>}</small>
          </button>
        );
      })}
    </div>
  </>;
}

function LaunchButton({ launch_source: source, environment }: LaunchButtonProps & { environment: CommandEnvironment }) {
  const { t } = useLocale();
  const { dispatcher } = environment;
  const command = COMMAND_IDS.newTab;
  const enabled = useSyncExternalStore(dispatcher.subscribe, () => dispatcher.canExecute(command), () => false);
  const binding = environment.keybinding(command);
  const opens_dialog = !!source && source.kind !== "current";
  const label = source?.kind === "empty" ? t("sidebar.new_shell")
    : source?.kind === "host" ? t("tabs.new_shell_on_host", { host: source.host })
    : source?.kind === "folder" ? t(source.origin === "ended" ? "new_shell.in_last_folder" : "tabs.new_shell_saved_folder")
    : t("tabs.new_tab");
  const detail = source?.kind === "folder" ? `${source.host} · ${source.display}`
    : source?.kind === "current" ? source.display : undefined;
  const hint = !source ? t("command.working_dir_unknown")
    : source.kind === "empty" ? t("new_shell.pick_host")
    : detail ? `${label} · ${detail}` : label;

  return <button
    className="terminal-tab-new"
    type="button"
    aria-label={label}
    aria-description={detail}
    aria-haspopup={opens_dialog ? "dialog" : undefined}
    title={enabled && binding ? t("tabs.switcher_shortcut", { title: hint, shortcut: formatKeybinding(binding, detectShortcutPlatform()) }) : hint}
    disabled={!enabled}
    onClick={(event) => {
      // WebKit does not focus clicked buttons. Preserve the chooser origin.
      if (opens_dialog) event.currentTarget.focus({ preventScroll: true });
      dispatcher.execute(command);
    }}
  >
    <Icon name="plus" />
  </button>;
}

export function TabLaunchMenu({ get_recently_closed, ...props }: TabLaunchMenuProps) {
  const { t } = useLocale();
  const environment = useCommandEnvironment();
  const label = t("tabs.more_options");
  const id = useId();
  const [anchor, setAnchor] = useState<{ trigger: HTMLButtonElement; initial_focus: "first" | "last" } | null>(null);
  const close = useCallback(() => setAnchor(null), []);
  if (!environment) return null;
  return <div className="terminal-tab-create">
    <LaunchButton {...props} environment={environment} />
    <button
      type="button"
      className="terminal-tab-new terminal-tab-launch"
      aria-label={label}
      title={label}
      aria-haspopup="menu"
      aria-expanded={!!anchor}
      aria-controls={anchor ? id : undefined}
      onClick={(event) => setAnchor(anchor ? null : { trigger: event.currentTarget, initial_focus: "first" })}
      onKeyDown={(event) => {
        if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
        event.preventDefault();
        setAnchor({ trigger: event.currentTarget, initial_focus: event.key === "ArrowUp" ? "last" : "first" });
      }}
    >
      <Icon name="chevron_down" size={14} />
    </button>
    {anchor && (
      <ActionMenu id={id} class_name="terminal-tab-launch-menu" label={label} {...anchor} align="end" on_close={close}>
        <LaunchItems environment={environment} get_recently_closed={get_recently_closed} on_select={(command_id, tab_key) => {
          close();
          anchor.trigger.focus({ preventScroll: true });
          environment.dispatcher.execute(command_id, tab_key === undefined ? {} : { tab_key });
        }} />
      </ActionMenu>
    )}
  </div>;
}
