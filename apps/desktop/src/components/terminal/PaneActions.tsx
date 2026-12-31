import { useSyncExternalStore, type ReactNode } from "react";
import { shortcutHint } from "../../features/commands/keybindings";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { paneProgramLabel } from "../../features/terminal/programLabels";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { displayWorkingDirectory, shellActivity, terminalPaneTitle } from "../../lib/shellState";
import type { ShellStateSummary, ViewLayout } from "../../lib/types";
import { SessionIcon } from "../sessions/SessionIcon";
import { ControlPopover } from "../ui/ControlPopover";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon, type IconName } from "../ui/Icon";
import type { PaneEditShortcuts } from "./paneEditShortcuts";
import "./PaneActions.css";

interface PaneActionsProps {
  shell_state?: ShellStateSummary | null;
  input_control: ReactNode;
  multiple: boolean;
  position?: { layout: ViewLayout; terminal_id: string; index: number; count: number };
  zoomed: boolean;
  zoom_hint?: string;
  can_zoom: boolean;
  can_find: boolean;
  on_select?: () => void;
  on_switch_zoom?: () => void;
  on_previous?: () => void;
  shortcut(action: string): string | undefined;
  edit_keys: PaneEditShortcuts;
  can_change: boolean;
  on_find(): void;
  copy_source?: Pick<XtermRenderer, "canCopySelection" | "subscribeSelection" | "copySelection">;
  on_select_all?(): void;
  on_latest?(): void;
  on_resume(): void;
  on_take_resize?(): void;
  on_zoom(): void;
  on_split(axis: "horizontal" | "vertical"): void;
  on_promote(): void;
  on_arrange?(): void;
  on_terminate?(): void;
}

function PaneAction({ icon, label, shortcut, aria_key, hint, disabled, on_click, terminate, dialog }: {
  icon: IconName;
  label: string;
  shortcut?: string;
  aria_key?: string;
  hint?: string;
  disabled?: boolean;
  terminate?: boolean;
  dialog?: boolean;
  on_click(): void;
}) {
  return <button type="button" disabled={disabled} onClick={on_click} title={hint}
    className={terminate ? "terminate-pane" : undefined} aria-haspopup={dialog || terminate ? "dialog" : undefined}
    aria-label={label} aria-description={shortcut} aria-keyshortcuts={aria_key}>
    <Icon name={icon} size={15} />
    <span>{label}</span>
    {shortcut && <kbd>{shortcutHint(shortcut)}</kbd>}
  </button>;
}

const noSelection = () => false;
const noSubscription = () => () => {};

export function PaneActions({
  shell_state, input_control, multiple, position, zoomed, zoom_hint, can_zoom, can_find, can_change,
  on_find, copy_source, on_select_all, on_latest, on_resume, on_select, on_switch_zoom, on_previous, shortcut, edit_keys, on_take_resize, on_zoom, on_split, on_promote, on_arrange, on_terminate,
}: PaneActionsProps) {
  const { t, locale } = useLocale();
  const can_copy = useSyncExternalStore(
    copy_source?.subscribeSelection ?? noSubscription,
    copy_source?.canCopySelection ?? noSelection,
  );
  const label = terminalPaneTitle(shell_state, locale);
  const directory = shell_state && displayWorkingDirectory(shell_state);
  const program = paneProgramLabel(shell_state?.program_status, locale);
  const zoom_status = zoomed && !can_zoom ? t("pane.zoomed") : undefined;
  const pane_number = position && t("pane.number_of", { index: position.index, count: position.count });
  const description = [pane_number, zoom_status, zoom_status && zoom_hint].filter(Boolean).join(" · ");
  return (
    <div className="view-pane-toolbar" onKeyDown={edit_keys?.onKeyDown}>
      {input_control}
      {zoomed && can_zoom && (
        <button type="button" className="restore-panes" title={t("pane.restore_hint")} onClick={on_zoom}>
          <Icon name="collapse" size={14} />
          {t("pane.restore")}
        </button>
      )}
      <ControlPopover label={t("pane.action_menu")} description={description || undefined}
        trigger_content={<>
          {position
            ? <SessionIcon layout={position.layout} focused_terminal_id={position.terminal_id} decorative />
            : <Icon name="panes" />}
          {zoom_status && <span className="pane-zoomed">{zoom_status}</span>}
        </>}
        arrow_navigation close_on_select on_pointer_resume={on_resume}>
        <span className="pane-action-context" title={label}>
          <bdi>{shellActivity(shell_state) ?? t("session.terminal")}</bdi>
          {directory && <DirectoryLabel directory={directory} />}
          {program && <bdi title={program}>{program}</bdi>}
        </span>
        <PaneAction icon="split_right" label={t("pane.split_right_button")} shortcut={shortcut("pane.split_right")}
          hint={t("pane.split_right_hint")} disabled={!can_change} on_click={() => on_split("horizontal")} />
        <PaneAction icon="split_below" label={t("pane.split_below_button")} shortcut={shortcut("pane.split_below")}
          hint={t("pane.split_below_hint")} disabled={!can_change} on_click={() => on_split("vertical")} />
        <div role="separator" />
        {on_select && <PaneAction icon="panes" label={t("pane.select")} shortcut={shortcut("pane.select")} dialog on_click={on_select} />}
        {on_switch_zoom && <PaneAction icon="panes" label={t("pane.switch_zoom_action")}
          hint={t("pane.switch_zoom_hint")} dialog on_click={on_switch_zoom} />}
        {on_previous && <PaneAction icon="return_left" label={t("pane.previous")} shortcut={shortcut("pane.previous")} on_click={on_previous} />}
        {multiple && !zoomed && (
          <PaneAction icon="expand" label={t("pane.zoom")} shortcut={shortcut("pane.zoom")}
            hint={zoom_hint ?? t("pane.zoom_hint")} disabled={!can_zoom} on_click={on_zoom} />
        )}
        {on_take_resize
          ? <PaneAction icon="monitor" label={t("layout.take")} shortcut={shortcut(COMMAND_IDS.toggleResizeControl)}
              hint={zoomed ? t("pane.restore_control_hint") : t("layout.take_hint")} on_click={on_take_resize} />
          : zoom_hint && <span className="pane-zoom-hint">{zoom_hint}</span>}
        {on_arrange && <PaneAction icon="panes" label={t("pane.arrange")} dialog on_click={on_arrange} />}
        {multiple && <PaneAction icon="arrow_right" label={t("pane.promote")} shortcut={shortcut("pane.promote")}
          disabled={!can_change} on_click={on_promote} />}
        {on_latest && <PaneAction icon="locate" label={t("terminal.return_to_latest_output")}
          shortcut={shortcut(COMMAND_IDS.latestOutput)} on_click={on_latest} />}
        {can_copy && copy_source && <PaneAction icon="copy" label={t("terminal.copy_selection")}
          shortcut={edit_keys?.copy?.label} aria_key={edit_keys?.copy?.aria} on_click={() => {
            copy_source.copySelection();
            on_resume();
          }} />}
        {on_select_all && <PaneAction icon="select_all" label={t("terminal.select_all")}
          shortcut={edit_keys?.select_all?.label} aria_key={edit_keys?.select_all?.aria} on_click={on_select_all} />}
        <PaneAction icon="search" label={t("terminal.find_label")} shortcut={shortcut(COMMAND_IDS.findTerminal)}
          disabled={!can_find} on_click={on_find} />
        <div role="separator" />
        <PaneAction icon="stop" label={t("pane.terminate_action")} shortcut={shortcut("pane.terminate")}
          terminate disabled={!on_terminate} on_click={() => on_terminate?.()} />
      </ControlPopover>
    </div>
  );
}
