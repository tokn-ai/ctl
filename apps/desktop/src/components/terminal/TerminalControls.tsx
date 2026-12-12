import { useLocale } from "../../features/i18n/LocaleContext";
import { useTerminalTextSize } from "../../features/terminal/TerminalTextSizeContext";
import { MAX_TEXT_SIZE, MIN_TEXT_SIZE } from "../../features/terminal/terminalTextSize";
import { ControlPopover } from "../ui/ControlPopover";
import { Icon } from "../ui/Icon";
import type { AttachmentViewState } from "../../lib/types";
import type { ResizeControlStatus } from "../../features/attachment/componentActions";
import { InlineFeedback } from "../feedback/InlineFeedback";

interface TerminalControlsProps {
  state: AttachmentViewState;
  onToggleResizeWithWindow(): void;
  resize_control_status: ResizeControlStatus;
  onRequestResizeControl(acquire: boolean): void;
}

export function TerminalControls({
  state,
  onToggleResizeWithWindow,
  resize_control_status,
  onRequestResizeControl,
}: TerminalControlsProps) {
  const { t, formatText } = useLocale();
  const attached = state.phase === "attached";
  const resizeOwned = resize_control_status === "owned";
  const resizeActive = state.resize_with_window && resizeOwned;
  const resizeAvailable = resize_control_status === "available";
  const layout_message = state.message_kind === "layout" ? state.message : null;
  const layout_summary = !attached || resize_control_status === "unavailable" ? t("layout.unavailable")
    : resize_control_status === "held_elsewhere" ? t("layout.held_elsewhere")
    : resizeActive ? t("layout.auto_resize") : state.resize_with_window ? t("layout.waiting") : t("layout.fixed_size");
  const resizeLabel = resizeOwned ? t("layout.owned_here") : resizeAvailable ? t("layout.available")
    : resize_control_status === "held_elsewhere" ? t("layout.held_elsewhere") : t("layout.unavailable");

  return (
    <div className="terminal-controls">
      <ControlPopover label={t("layout.summary", { summary: layout_summary })} trigger_content={<Icon name="monitor" size={14} />}>
        <span aria-label={t("layout.resize_status_label")}>{t("layout.resize_status", { status: resizeLabel })}</span>
        {layout_message ? <InlineFeedback severity="warning">{formatText(layout_message)}</InlineFeedback> : null}
        <button
          type="button"
          onClick={() => onRequestResizeControl(!resizeOwned)}
          disabled={!attached || resize_control_status === "unavailable"}
          className={resizeOwned ? "active-control" : ""}
          aria-pressed={resizeOwned}
          title={resizeOwned ? t("layout.release_hint") : resizeAvailable
            ? t("layout.take_hint")
            : resize_control_status === "held_elsewhere" ? t("layout.request_hint") : t("layout.attach_hint")}
        >
          <Icon name="monitor" size={14} />
          {resizeOwned ? t("layout.release") : t("layout.take")}
        </button>
        <button
          type="button"
          onClick={onToggleResizeWithWindow}
          disabled={!attached}
          className={resizeActive ? "active-control" : ""}
          aria-pressed={state.resize_with_window}
          aria-label={state.resize_with_window ? t("layout.use_fixed") : t("layout.resize_with_window")}
          title={state.resize_with_window ? t("layout.stop_following_window") : t("layout.follow_window")}
        >
          <Icon name="monitor" size={14} />
          {state.resize_with_window ? t("layout.auto_resize") : t("layout.fixed_size")}
        </button>
        <TerminalTextSizeControl />
      </ControlPopover>
      {layout_message ? <span className="status-item status-tone-warning" role="status" title={formatText(layout_message)}>{t("layout.attention")}</span> : null}
    </div>
  );
}

function TerminalTextSizeControl() {
  const { t } = useLocale();
  const { size, adjust } = useTerminalTextSize();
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
