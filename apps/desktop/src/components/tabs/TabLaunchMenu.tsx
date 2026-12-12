import { useCallback, useId, useState, useSyncExternalStore } from "react";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useCommandEnvironment, useEffectiveCommands, type CommandEnvironment } from "../../features/commands/CommandContext";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import { ActionMenu } from "../ui/ActionMenu";

const actions = [
  [COMMAND_IDS.newShell, "terminal"],
  [COMMAND_IDS.addExistingSession, "plug"],
  [COMMAND_IDS.reopenClosedTab, "undo"],
] as const;

function LaunchItems({ environment, on_select }: { environment: CommandEnvironment; on_select(id: string): void }) {
  const commands = useEffectiveCommands(environment.dispatcher);
  const platform = detectShortcutPlatform();
  return actions.map(([id, icon]) => {
    const command = commands.find((item) => item.id === id);
    if (!command) return null;
    const binding = environment.keybinding(id);
    const detail = id === COMMAND_IDS.reopenClosedTab && command.enabled ? command.detail : undefined;
    return (
      <button
        key={id}
        type="button"
        role="menuitem"
        tabIndex={-1}
        className="terminal-tab-launch-item"
        aria-label={command.title}
        aria-description={detail}
        title={command.enabled ? detail : command.disabledReason}
        disabled={!command.enabled}
        onClick={() => on_select(id)}
      >
        <Icon name={icon} size={15} />
        <span>{command.title}{detail && <small>{detail}</small>}</span>
        {binding && <kbd>{formatKeybinding(binding, platform)}</kbd>}
      </button>
    );
  });
}

interface LaunchProps {
  empty: boolean;
  current_directory?: string | null;
}

function LaunchButton({ empty, current_directory, dispatcher }: LaunchProps & Pick<CommandEnvironment, "dispatcher">) {
  const { t } = useLocale();
  // A saved or connecting tab can have no cwd. It still owns the folder
  // action, so only an empty strip falls back to choosing a host.
  const command = empty ? COMMAND_IDS.newShell : COMMAND_IDS.newTab;
  const enabled = useSyncExternalStore(dispatcher.subscribe, () => dispatcher.canExecute(command), () => false);
  const label = t(empty ? "sidebar.new_shell" : "tabs.new_tab");
  const hint = empty ? t("new_shell.pick_host")
    : current_directory ? `${label} · ${current_directory}` : t("command.working_dir_unknown");

  return <button
    className="terminal-tab-new"
    type="button"
    aria-label={label}
    aria-haspopup={empty ? "dialog" : undefined}
    title={hint}
    disabled={!enabled}
    onClick={(event) => {
      // WebKit does not focus clicked buttons. Preserve the chooser origin.
      if (empty) event.currentTarget.focus({ preventScroll: true });
      dispatcher.execute(command);
    }}
  >
    <Icon name="plus" />
  </button>;
}

export function TabLaunchMenu(props: LaunchProps) {
  const { t } = useLocale();
  const environment = useCommandEnvironment();
  const label = t("tabs.more_options");
  const id = useId();
  const [anchor, setAnchor] = useState<{ trigger: HTMLButtonElement; initial_focus: "first" | "last" } | null>(null);
  const close = useCallback(() => setAnchor(null), []);
  if (!environment) return null;
  return <div className="terminal-tab-create">
    <LaunchButton {...props} dispatcher={environment.dispatcher} />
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
      <ActionMenu id={id} label={label} {...anchor} align="end" on_close={close}>
        <LaunchItems environment={environment} on_select={(command_id) => {
          close();
          anchor.trigger.focus({ preventScroll: true });
          environment.dispatcher.execute(command_id);
        }} />
      </ActionMenu>
    )}
  </div>;
}
