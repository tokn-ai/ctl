import type { ReactNode } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { ControlPopover } from "../ui/ControlPopover";
import { Icon } from "../ui/Icon";
import "./PaneActions.css";

interface PaneActionsProps {
  label: string;
  input_control: ReactNode;
  multiple: boolean;
  zoomed: boolean;
  zoom_hint?: string;
  can_zoom: boolean;
  can_find: boolean;
  on_select?: () => void;
  select_shortcut?: string;
  on_previous?: () => void;
  previous_shortcut?: string;
  can_change: boolean;
  on_find(): void;
  on_zoom(): void;
  on_split(axis: "horizontal" | "vertical"): void;
  on_promote(): void;
  on_terminate?(): void;
}

export function PaneActions({
  label, input_control, multiple, zoomed, zoom_hint, can_zoom, can_find, can_change,
  on_find, on_select, select_shortcut, on_previous, previous_shortcut, on_zoom, on_split, on_promote, on_terminate,
}: PaneActionsProps) {
  const { t } = useLocale();
  return (
    <div className="view-pane-toolbar">
      {input_control}
      {zoomed && (
        <button type="button" className="restore-panes" disabled={!can_zoom}
          title={zoom_hint ?? t("pane.restore_hint")} onClick={on_zoom}>
          <Icon name="collapse" size={14} />
          {t("pane.restore")}
        </button>
      )}
      <ControlPopover label={t("pane.action_menu")} trigger_content={<Icon name="panes" />} close_on_select>
        <span>{label}</span>
        <button type="button" disabled={!can_find} onClick={on_find}>
          <Icon name="search" size={15} />{t("terminal.find_label")}
        </button>
        {on_select && (
          <button type="button" onClick={on_select} aria-label={t("pane.select")} aria-description={select_shortcut}>
            <Icon name="panes" size={15} />{t("pane.select")}
            {select_shortcut && <kbd>{select_shortcut}</kbd>}
          </button>
        )}
        {on_previous && (
          <button type="button" onClick={on_previous} aria-label={t("pane.previous")} aria-description={previous_shortcut}>
            <Icon name="return_left" size={15} />{t("pane.previous")}
            {previous_shortcut && <kbd>{previous_shortcut}</kbd>}
          </button>
        )}
        {multiple && !zoomed && (
          <button type="button" disabled={!can_zoom} title={zoom_hint ?? t("pane.zoom_hint")} onClick={on_zoom}>
            <Icon name="expand" size={15} />{t("pane.zoom")}
          </button>
        )}
        {zoom_hint && <span className="pane-zoom-hint">{zoom_hint}</span>}
        <button type="button" disabled={!can_change} title={t("pane.split_right_hint")} onClick={() => on_split("horizontal")}>
          <Icon name="split_right" size={15} />{t("pane.split_right_button")}
        </button>
        <button type="button" disabled={!can_change} title={t("pane.split_below_hint")} onClick={() => on_split("vertical")}>
          <Icon name="split_below" size={15} />{t("pane.split_below_button")}
        </button>
        {multiple && (
          <button type="button" disabled={!can_change} onClick={on_promote}>
            <Icon name="arrow_right" size={15} />{t("pane.promote")}
          </button>
        )}
        <button type="button" className="terminate-pane" aria-haspopup="dialog" disabled={!on_terminate} onClick={on_terminate}>
          <Icon name="stop" size={15} />{t("pane.terminate_action")}
        </button>
      </ControlPopover>
    </div>
  );
}
