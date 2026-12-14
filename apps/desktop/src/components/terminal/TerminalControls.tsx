import { useId } from "react";
import { isResizeControlNotice } from "../../features/attachment/attachmentState";
import { useLocale } from "../../features/i18n/LocaleContext";
import { usePaneDimming, useTerminalTextSize } from "../../features/terminal/TerminalAppearanceContext";
import { MAX_TEXT_SIZE, MIN_TEXT_SIZE } from "../../features/terminal/terminalTextSize";
import type { ViewportMode } from "../../features/terminal/useViewportModes";
import type { GridFitControl } from "../../features/terminal/useGridFit";
import { ControlPopover } from "../ui/ControlPopover";
import { Icon } from "../ui/Icon";
import type { AttachmentViewState, TerminalSize } from "../../lib/types";
import type { ResizeControlStatus } from "../../features/attachment/componentActions";
import { InlineFeedback } from "../feedback/InlineFeedback";
import "./TerminalControls.css";

interface TerminalControlsProps {
  on_resume?(): void;
  state: AttachmentViewState;
  live_grid_size: TerminalSize | null;
  grid_fit?: GridFitControl;
  viewport_mode: ViewportMode;
  onSelectViewportMode(mode: ViewportMode): void;
  resize_control_status: ResizeControlStatus;
  onRequestResizeControl(acquire: boolean): void;
}

export function TerminalControls({
  on_resume,
  state,
  live_grid_size,
  grid_fit,
  viewport_mode,
  onSelectViewportMode,
  resize_control_status,
  onRequestResizeControl,
}: TerminalControlsProps) {
  const { t, formatText } = useLocale();
  const { dim_inactive, setDimInactive } = usePaneDimming();
  const attached = state.phase === "attached";
  const owner = attached ? resize_control_status : "unavailable";
  const resizeOwned = owner === "owned";
  const held_hint_id = useId();
  const held_elsewhere = owner === "held_elsewhere";
  const waiting = state.resize_with_window && owner === "available";
  const layout_message = state.message_kind === "layout" &&
    !(held_elsewhere && isResizeControlNotice(state.message)) ? state.message : null;
  const resizeLabel = resizeOwned ? t("layout.owned_here") : waiting ? t("layout.waiting")
    : owner === "available" ? t("layout.available")
    : held_elsewhere ? t("layout.held_elsewhere") : t("layout.unavailable");
  const modes = {
    fixed: { label: t("layout.fixed"), hint: t("layout.fixed_hint") },
    scale: { label: t("layout.scale"), hint: t("layout.scale_hint") },
    resize: { label: t("layout.resize"), hint: t("layout.resize_hint") },
  };
  const layout_summary = waiting || owner === "unavailable" ? resizeLabel : modes[viewport_mode].label;

  return (
    <div className="terminal-controls">
      <ControlPopover label={t("layout.summary", { summary: layout_summary })} trigger_content={<Icon name="monitor" />}
        on_pointer_resume={on_resume}>
        <div className="terminal-grid-heading">
          <span>{t("layout.shared_grid")}</span>
          {live_grid_size && (
            <span className="terminal-grid-size" title={t("layout.dimensions", { columns: live_grid_size.columns, rows: live_grid_size.rows })}>
              {live_grid_size.columns} × {live_grid_size.rows}
            </span>
          )}
        </div>
        <div className="terminal-grid-modes" role="group" aria-label={t("layout.shared_grid")}>
          {(["fixed", "scale", "resize"] as const).map((mode) => (
            <button key={mode} type="button"
              disabled={mode === "resize" ? owner === "unavailable" || held_elsewhere || waiting : !live_grid_size}
              aria-pressed={viewport_mode === mode} title={modes[mode].hint}
              onClick={() => onSelectViewportMode(mode)}>
              {modes[mode].label}
            </button>
          ))}
        </div>
        <span className="terminal-grid-hint">{modes[viewport_mode].hint}</span>
        <div className="terminal-grid-owner">
          <span aria-label={t("layout.resize_status_label")} data-owner={owner}>{resizeLabel}</span>
          <button type="button" disabled={owner === "unavailable"} onClick={() => onRequestResizeControl(!resizeOwned)}
            aria-describedby={held_elsewhere ? held_hint_id : undefined}
            title={resizeOwned ? t("layout.release_hint") : owner === "available" ? t("layout.take_hint")
              : held_elsewhere ? undefined : t("layout.attach_hint")}>
            {resizeOwned ? t("layout.release") : t("layout.take")}
          </button>
        </div>
        {held_elsewhere && <span id={held_hint_id} className="terminal-grid-hint">{t("command.resize_held")}</span>}
        {layout_message &&
          <InlineFeedback severity="warning">{formatText(layout_message)}</InlineFeedback>}
        <TerminalTextSizeControl grid_fit={grid_fit} />
        {grid_fit?.enabled && grid_fit.clipped &&
          <span className="terminal-grid-hint" role="status">{t("layout.minimum_text_size")}</span>}
        <label className="terminal-display-option">
          <span>{t("layout.dim_inactive_panes")}</span>
          <input type="checkbox" checked={dim_inactive} onChange={(event) => setDimInactive(event.target.checked)} />
        </label>
      </ControlPopover>
      {layout_message ? <span className="status-item status-tone-warning" role="status" title={formatText(layout_message)}>{t("layout.attention")}</span> : null}
    </div>
  );
}

function TerminalTextSizeControl({ grid_fit }: { grid_fit?: GridFitControl }) {
  const { t } = useLocale();
  const text = useTerminalTextSize();
  const { size, adjust } = grid_fit ?? text;
  const decrease = t("command.decrease_text_size");
  const increase = t("command.increase_text_size");
  const reset = t("command.reset_text_size");
  return (
    <div className="terminal-text-size">
      <span>{t("layout.text_size")}</span>
      <div className="terminal-text-size-buttons">
        <button type="button" title={decrease} aria-label={decrease} disabled={size === MIN_TEXT_SIZE}
          onClick={() => adjust("decrease")}>
          <Icon name="minus" size={14} />
        </button>
        <button type="button" title={reset} aria-label={reset} onClick={() => adjust("reset")}>
          <span aria-live="polite">{t("layout.text_size_px", { size })}</span>
        </button>
        <button type="button" title={increase} aria-label={increase} disabled={size === MAX_TEXT_SIZE}
          onClick={() => adjust("increase")}>
          <Icon name="plus" size={14} />
        </button>
      </div>
    </div>
  );
}
