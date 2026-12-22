import { useLocale } from "../../features/i18n/LocaleContext";
import { portRows, type PortRow } from "../../features/portForwarding/portRows";
import type { PortControls } from "../../features/portForwarding/usePortControls";
import { targetLabel } from "../../features/targets/targets";
import type { SshConnectionTarget } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { Icon } from "../ui/Icon";
import { guardButtonPress } from "../ui/keyRelease";
import { PortSummary } from "./PortSummary";
import "./portForwarding.css";

interface Props {
  model: PortControls;
  onNew(target?: SshConnectionTarget): void;
  onOpen(target: SshConnectionTarget, id?: string): void;
  onAddHost(): void;
}

export function PortForwardingSidebar({ model, onNew, onOpen, onAddHost }: Props) {
  const { t, locale, formatText } = useLocale();
  const { controller, targets } = model;
  const { refreshing, hostErrors } = controller;
  const groups = targets.map((target) => ({
    target, rows: portRows(model, target), error: hostErrors.get(target.host_id!),
  })).filter(({ rows, error }) => rows.length || error);
  const refreshHint = controller.lastRefreshedAt === null ? t("ports.unchecked")
    : t("ports.update_time", { time: new Date(controller.lastRefreshedAt).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" }) });
  const active = groups.reduce((n, group) => n + group.rows.filter((row) => row.state === "active").length, 0);
  const add = targets.length ? () => onNew() : onAddHost;
  const addLabel = t(targets.length ? "ports.new" : "ports.add_host");

  return <aside className="port-sidebar" aria-label={t("ports.title")} onKeyDownCapture={guardButtonPress}>
    <header className="sidebar-header">
      <strong>{t("ports.short_title")} <span>{hostErrors.size ? t("ports.partial") : t("ports.active_count", { count: active })}</span></strong>
      <button className="icon-button" type="button" disabled={refreshing} onClick={() => void controller.refreshAll()}
        aria-label={t("ports.refresh_status")} title={refreshHint}>
        <Icon name="refresh" class_name={refreshing ? "port-refreshing" : undefined} />
      </button>
      <button className="icon-button" type="button" onClick={add} title={addLabel} aria-label={addLabel}>
        <Icon name="plus" />
      </button>
    </header>
    <div className="port-sidebar-list">
      {!groups.length && <div className="sidebar-state">
        <Icon name="ports" size={30} class_name="empty-glyph" />
        <p>{t("ports.empty_title")}</p>
        <small>{t(targets.length ? "ports.empty_hint" : "ports.no_host")}</small>
        <button type="button" onClick={add}>{addLabel}</button>
      </div>}
      {groups.map(({ target, rows, error }) => {
        const host = targetLabel(target, locale);
        return <section className="port-group" key={target.host_id} aria-label={t("ports.host_forwards", { host })}>
          <header>
            <button type="button" className="port-host" onClick={() => onOpen(target)} title={host}>
              <Icon name="server" size={14} /><span>{host}</span>
            </button>
            <button type="button" className="icon-button" aria-label={t("ports.new_for", { host })}
              title={t("ports.new_for", { host })} onClick={() => onNew(target)}>
              <Icon name="plus" size={14} />
            </button>
          </header>
          {error && <InlineFeedback severity="warning" action={{
            label: t("ports.retry_host"), on_click: () => void controller.refreshHost(target), disabled: refreshing,
          }}>{formatText(error)}</InlineFeedback>}
          {rows.map((row) => <div className="port-row" key={row.forward.forward_id}>
            <PortSummary row={row} onClick={() => onOpen(target, row.forward.forward_id)} />
            <RowAction row={row} onChange={(enabled) => void model.change(target, row.forward, enabled)}
              onInspect={() => onOpen(target, row.forward.forward_id)} />
            {row.failure && <InlineFeedback>{formatText(row.failure)}</InlineFeedback>}
          </div>)}
        </section>;
      })}
    </div>
  </aside>;
}

function RowAction({ row, onChange, onInspect }: {
  row: PortRow;
  onChange(enabled: boolean): void;
  onInspect(): void;
}) {
  const { t } = useLocale();
  const { forward, state, external, canStop, busy } = row;
  const action = external || row.paused || row.unavailable ? "inspect" : state === "error" || state === "retry_needed" ? "retry"
    : state === "unavailable" || state === "waiting_ssh" ? "inspect" : null;
  const label = t(`ports.${action ?? (canStop ? "stop" : "start")}_named`, { name: forward.name });
  if (action) {
    return <button type="button" className="icon-button port-action" aria-label={label} title={label}
      disabled={busy} onClick={() => action === "inspect" ? onInspect() : onChange(action === "retry")}>
      <Icon name={action === "inspect" ? "chevron_right" : action === "retry" ? "refresh" : "stop"} size={15} />
    </button>;
  }
  return <button type="button" className="port-switch" role="switch" aria-checked={state === "active" || state === "stopping"}
    disabled={busy || state === "checking"} aria-label={label} title={label} onClick={() => onChange(!canStop)}>
    <span />
  </button>;
}
