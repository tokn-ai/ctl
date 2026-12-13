import { useLocale } from "../../features/i18n/LocaleContext";
import { resizeControlHint } from "../../features/attachment/useResizeControl";
import { useDividerDrag, type DividerDragOptions } from "../../features/terminal/useDividerDrag";
import { balancedDividerPosition, dividerPosition, paneRect, viewDividers } from "../../features/terminal/viewLayout";

/** Keep hit areas over the daemon's gaps; only confirmed views resize panes. */
export function ViewDividers(props: DividerDragOptions) {
  const { t } = useLocale();
  const { view, cell, enabled } = props;
  const { handlers, preview, resize_control } = useDividerDrag(props);
  if (!view || view.zoomed_terminal_id) return null;
  const interactive = enabled && resize_control === "owned";
  const control_hint = enabled && resizeControlHint(resize_control);
  const panes = view.panes.map(paneRect);
  return viewDividers(view.layout, panes).map((divider, index) => {
    const extent = divider.vertical ? view.canvas_size.columns : view.canvas_size.rows;
    const position = dividerPosition(divider);
    const active = preview?.path === divider.path;
    const sizes = t(divider.vertical ? "session.divider_columns" : "session.divider_rows",
      { before: divider.before, after: divider.after });
    const can_balance = interactive && balancedDividerPosition(divider) !== null;
    const hint = control_hint ? t(control_hint) : can_balance ? t("session.balance_divider") : undefined;
    const keys = t(divider.vertical ? "session.resize_columns_keys" : "session.resize_rows_keys");
    const finish = t(can_balance ? "session.balance_or_resume" : "session.resume_divider");
    const center_x = (divider.left + (divider.vertical ? 0 : divider.length / 2)) * cell.width;
    const center_y = (divider.top + (divider.vertical ? divider.length / 2 : 0)) * cell.height;
    // A fixed 8px target can intercept selection in the next pane at small fonts.
    const thickness = Math.min(8, divider.vertical ? cell.width : cell.height);
    return <div className="view-divider-layer" key={divider.path}>
      <div {...handlers(divider)} className="view-divider-handle resize-handle" data-divider-path={divider.path}
        data-vertical={divider.vertical} data-active={active} role="separator"
        aria-label={t("session.resize_divider", { index: index + 1 })} aria-orientation={divider.vertical ? "vertical" : "horizontal"}
        aria-valuenow={position} aria-valuemin={0} aria-valuemax={extent - 1}
        aria-valuetext={sizes} aria-description={interactive ? `${keys} · ${finish}` : hint}
        aria-keyshortcuts={can_balance ? "Enter" : undefined}
        aria-disabled={!interactive} tabIndex={interactive ? 0 : -1}
        style={{ left: divider.left * cell.width - (divider.vertical ? thickness / 2 : 0),
          top: divider.top * cell.height - (divider.vertical ? 0 : thickness / 2),
          width: divider.vertical ? thickness : divider.length * cell.width,
          height: divider.vertical ? divider.length * cell.height : thickness }} />
      {(interactive || control_hint) && !preview && <div className="view-divider-hint" aria-hidden="true"
        style={{ left: `clamp(min(126px, 50%), ${center_x}px, 100% - 126px)`,
          top: `clamp(min(38px, 50%), ${center_y - 42}px, 100% - 38px)` }}>
        <strong>{sizes}</strong>
        {hint && <span className="divider-pointer-hint">{hint}</span>}
        {interactive && <span className="divider-key-hint">{keys}<br />{finish}</span>}
      </div>}
      {active && <div className="view-divider-preview" aria-hidden="true"
        style={{ left: divider.vertical ? (preview.position + 0.5) * cell.width : divider.left * cell.width,
          top: divider.vertical ? divider.top * cell.height : (preview.position + 0.5) * cell.height,
          width: divider.vertical ? 1 : divider.length * cell.width,
          height: divider.vertical ? divider.length * cell.height : 1 }} />}
    </div>;
  });
}
