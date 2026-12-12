import { COMMAND_IDS } from "../../features/commands/commandIds";
import type { CommandArguments } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";

export interface WorkspaceTabActionsProps {
  palette_shortcut_label: string;
  switch_tab_shortcut_label: string;
  can_switch_tab: boolean;
  unseen_output_keys?: ReadonlySet<string>;
  execute_command(id: string, args?: CommandArguments): void;
}

/** The same navigation controls move into the status bar in Focus Mode. */
export function WorkspaceTabActions({
  palette_shortcut_label, switch_tab_shortcut_label, can_switch_tab, unseen_output_keys, execute_command,
}: WorkspaceTabActionsProps) {
  const { t, intl } = useLocale();
  const switch_tab_label = t("tabs.switcher_title");
  const switch_hint = switch_tab_shortcut_label
    ? t("tabs.switcher_shortcut", { title: switch_tab_label, shortcut: switch_tab_shortcut_label })
    : switch_tab_label;
  const unseen = unseen_output_keys?.size ?? 0;
  const activity = unseen ? t("tabs.unseen_count", { count: unseen }) : undefined;

  return <>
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
  </>;
}
