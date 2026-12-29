import { useLocale } from "../../features/i18n/LocaleContext";
import { portRows, type PortRow } from "../../features/portForwarding/portRows";
import type { PortControls } from "../../features/portForwarding/usePortControls";
import { isObservationTime, useLastSeenClock } from "../../features/sessions/lastSeen";
import { targetLabel } from "../../features/targets/targets";
import type { PortForwardTarget } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { HostDetailsCard } from "../sessions/HostDetailsCard";
import { Icon } from "../ui/Icon";
import { guardButtonPress } from "../ui/keyRelease";
import { PortHostRefresh } from "./PortHostRefresh";
import { PortSummary } from "./PortSummary";
import "./portForwarding.css";

interface Props {
  model: PortControls;
  onNew(target?: PortForwardTarget): void;
  onOpen(target: PortForwardTarget, id?: string): void;
  onAddHost(): void;
}

export function PortForwardingSidebar({ model, onNew, onOpen, onAddHost }: Props) {
  const { t, locale, formatText } = useLocale();
  const { controller, targets } = model;
  const refreshing = model.refreshingHosts.size > 0 || controller.refreshing;
  const groups = targets.map((target) => ({
    target, rows: portRows(model, target), error: controller.hostErrors.get(target.host_id!) ?? (target.kind === "ssh" ? target.unavailable : undefined),
  })).filter(({ rows, error }) => rows.length || error);
  const now_ms = useLastSeenClock(groups.some(({ rows }) => rows.some((row) => isObservationTime(row.last_used_at_ms))));
  const refreshHint = controller.lastRefreshedAt === null ? t("ports.unchecked")
    : t("ports.update_time", { time: new Date(controller.lastRefreshedAt).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" }) });
  const enabled = model.saved.filter((forward) => forward.enabled).length;
  const add = targets.length ? () => onNew() : onAddHost;
  const addLabel = t(targets.length ? "ports.new" : "ports.add_host");

  return <aside className="port-sidebar" aria-label={t("ports.title")} onKeyDownCapture={guardButtonPress}>
    <header className="sidebar-header">
      <strong>{t("ports.short_title")} <span>{t("ports.enabled_count", { count: enabled })}</span></strong>
      <button className="icon-button" type="button" disabled={refreshing} onClick={() => void model.refreshAll()}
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
        <small>{t(targets.some((item) => item.kind === "local_wsl") ? "ports.wsl_empty_hint" : targets.length ? "ports.empty_hint" : "ports.no_host")}</small>
        <button type="button" onClick={add}>{addLabel}</button>
      </div>}
      {groups.map(({ target, rows, error }) => {
        const host = targetLabel(target, locale);
        const warning = error ? formatText(error) : undefined;
        return <section className="port-group" key={target.host_id} aria-label={t("ports.host_forwards", { host })}>
          <header data-host-header>
            <HostDetailsCard host_name={host} label={t("ports.partial")} tone="warning" description={warning}
              details={[]} suppressed={!warning}>
              {(props) => <button {...props} type="button" className="port-host" onClick={() => onOpen(target)}
                aria-description={warning} title={warning ? undefined : host}>
                <Icon name="server" size={14} /><span>{host}</span>
              </button>}
            </HostDetailsCard>
            <PortHostRefresh model={model} target={target} />
            <button type="button" className="icon-button" aria-label={t("ports.new_for", { host })}
              title={t("ports.new_for", { host })} onClick={() => onNew(target)}>
              <Icon name="plus" size={14} />
            </button>
          </header>
          {rows.map((row) => <div className="port-row" key={row.forward.forward_id}>
            <PortSummary row={row} now_ms={now_ms} onClick={() => onOpen(target, row.forward.forward_id)} />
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
  const { forward, external, busy } = row;
  if (external) {
    const label = t("ports.inspect_named", { name: forward.name });
    return <button type="button" className="icon-button port-action" aria-label={label} title={label}
      disabled={busy} onClick={onInspect}>
      <Icon name="chevron_right" size={15} />
    </button>;
  }
  const label = t(forward.enabled ? "ports.stop_named" : "ports.start_named", { name: forward.name });
  return <button type="button" className="port-switch" role="switch" aria-checked={forward.enabled}
    disabled={busy || (!forward.enabled && (row.paused || row.unavailable))}
    aria-label={label} title={label} onClick={() => onChange(!forward.enabled)}>
    <span />
  </button>;
}
