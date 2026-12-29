import { useEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { DisplayText } from "../../features/i18n/messages";
import { endpoint, portRows, type PortRow } from "../../features/portForwarding/portRows";
import { portForwardProtocolLabel } from "../../features/portForwarding/protocol";
import type { PortControls } from "../../features/portForwarding/usePortControls";
import { isObservationTime, useLastSeenClock } from "../../features/sessions/lastSeen";
import { targetLabel } from "../../features/targets/targets";
import { localizedErrorText } from "../../lib/errors";
import type { SshConnectionTarget } from "../../lib/types";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { Icon } from "../ui/Icon";
import { PortActivity } from "./PortActivity";
import { PortForwardEditor, type PortDraft } from "./PortForwardEditor";
import { PortHostRefresh } from "./PortHostRefresh";
import { LocalAddress, PortSummary } from "./PortSummary";
import "./portForwarding.css";

export interface PortSelection {
  host_id: string;
  forward_id?: string;
  mode?: "new" | "edit";
  draft?: PortDraft;
}

interface Props {
  model: PortControls;
  initial: PortSelection;
  onConnect(target: SshConnectionTarget, selection: PortSelection, update: boolean): void;
  onClose(): void;
}

export function PortPanel({ model, initial, onConnect, onClose }: Props) {
  const { t, locale, formatText } = useLocale();
  const [selection, setSelection] = useState(initial);
  const { controller } = model;
  const { host_id, forward_id, mode } = selection;
  const target = model.targets.find((item) => item.host_id === host_id);
  const rows = target ? portRows(model, target) : [];
  const now_ms = useLastSeenClock(rows.some((row) => isObservationTime(row.last_used_at_ms)));
  const selected = rows.find((row) => row.forward.forward_id === forward_id) ?? rows[0];
  const editing = mode === "edit" && !!selected && selected.forward.forward_id === forward_id && !selected.canStop;
  const creating = mode === "new" || !selected;
  // An inventory response can arrive after typing has begun. Pin the editor
  // independently of runtime rows so it cannot turn into a CLI detail view.
  useEffect(() => {
    if (!selected && mode !== "new") setSelection({ host_id, mode: "new" });
  }, [host_id, mode, selected]);
  const error = controller.hostErrors.get(host_id) ?? (target?.kind === "ssh" ? target.unavailable : undefined);
  const saving = [...model.pending.values()].some((action) => action === "save" || action === "delete");
  const inspector = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (target) void controller.refreshHost(target);
  }, [host_id, controller.refreshHost]);

  useEffect(() => {
    const panel = inspector.current;
    if (panel && !panel.contains(document.activeElement)) {
      (panel.querySelector<HTMLElement>("input") ?? panel).focus();
    }
  }, [mode, creating ? undefined : selected?.forward.forward_id, host_id]);

  const dismiss = () => { if (!saving) onClose(); };
  const cancel = () => selected ? setSelection({ host_id, forward_id: selected.forward.forward_id }) : dismiss();
  return <QuickInputFrame title={t("ports.title")} className="port-panel" onDismiss={dismiss}
    onKeyDown={(event) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      if (!saving && (editing || creating)) cancel();
      else dismiss();
    }}>
    <header className="port-panel-header">
      <Icon name="ports" size={18} />
      <strong>{t("ports.title")}</strong>
      <select aria-label={t(model.targets.some((host) => host.kind === "local_wsl") ? "ports.host" : "ports.ssh_host")} value={host_id} disabled={saving}
        onChange={(event) => setSelection({ host_id: event.target.value, mode: creating ? "new" : undefined })}>
        {!target && <option value={host_id}>{t("ports.host_missing")}</option>}
        {model.targets.map((item) => <option key={item.host_id} value={item.host_id}>{targetLabel(item, locale)}</option>)}
      </select>
      {target && <PortHostRefresh model={model} target={target} disabled={saving} />}
      <button type="button" className="icon-button" disabled={saving} aria-label={t("ports.close")} onClick={dismiss}>
        <Icon name="close" />
      </button>
    </header>
    {!target ? <InlineFeedback>{t("ports.host_missing")}</InlineFeedback> : <div className="port-panel-body">
      <nav className="port-nav" aria-label={t("ports.host_forwards", { host: targetLabel(target, locale) })}>
        <button type="button" className="port-new" aria-current={creating} disabled={saving}
          onClick={() => setSelection({ host_id, mode: "new", forward_id: selected?.forward.forward_id })}>
          <Icon name="plus" size={15} />{t("ports.new")}
        </button>
        {rows.map((row) => <PortSummary key={row.forward.forward_id} row={row} now_ms={now_ms}
          selected={!creating && selected === row}
          onClick={() => { if (!saving) setSelection({ host_id, forward_id: row.forward.forward_id }); }} />)}
        {!rows.length && <p>{t("ports.no_host_forwards")}</p>}
      </nav>
      <div className="port-inspector" ref={inspector} tabIndex={-1} key={host_id + (creating ? ":new" : ":" + selected.forward.forward_id)}>
        {error && <InlineFeedback severity="warning">{formatText(error)}</InlineFeedback>}
        {creating || editing ? <>
          <h2>{t(editing ? "ports.edit" : "ports.new")}</h2>
          <PortForwardEditor target={target} forward={editing ? selected.forward : undefined}
            draft={selection.draft} paused={controller.pausedHosts.has(host_id)} onCancel={cancel}
            onDiscover={() => model.verify(target)}
            onUpdateAgent={(draft) => target.kind === "ssh" && onConnect(target, { ...selection, draft }, true)}
            onSave={async (forward, start) => {
              await model.save(target, editing ? selected.forward : undefined, forward, start);
              setSelection({ host_id, forward_id: forward.forward_id });
            }} />
        </> : <PortDetails row={selected}
          onChange={(enabled) => void model.change(target, selected.forward, enabled)}
          onEdit={async () => {
            if (selected.canStop && !await model.change(target, selected.forward, false)) return;
            setSelection((current) => current === selection
              ? { host_id, forward_id: selected.forward.forward_id, mode: "edit" } : current);
          }}
          onConnect={() => target.kind === "ssh" && onConnect(target, { host_id, forward_id: selected.forward.forward_id }, false)}
          onDelete={async () => {
            await model.remove(target, selected.forward);
            setSelection({ host_id });
          }} />}
      </div>
    </div>}
  </QuickInputFrame>;
}

function PortDetails({ row, onChange, onEdit, onConnect, onDelete }: {
  row: PortRow;
  onChange(enabled: boolean): void;
  onEdit(): void;
  onConnect(): void;
  onDelete(): Promise<void>;
}) {
  const { t, formatText } = useLocale();
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState<DisplayText | null>(null);
  const { state, forward, busy, external, canStop, failure } = row;
  const retry = !external && !row.unavailable && (state === "error" || state === "retry_needed");
  const connect = !external && !row.unavailable && (row.paused || state === "waiting_ssh");
  const secondaryStop = canStop && (retry || connect);
  const diagnostic = error ?? failure ?? row.detail;
  const explanation = external ? "ports.temporary" : !forward.enabled ? "ports.restore_off"
    : row.remote ? "ports.restore_on" : "ports.restore_wsl";
  return <div className="port-details" onKeyDown={(event) => {
    if (event.key === "Escape" && confirm) {
      event.preventDefault();
      setConfirm(false);
    }
  }}>
    <div className="port-details-title"><h2>{forward.name}</h2>
      <span role="status" className={`port-state ${state}`}>{t(`ports.${state}`)}</span>
    </div>
    <dl className="port-endpoints">
      <div>
        <dt><Icon name="monitor" size={16} />{t("ports.local_address")}</dt>
        <dd><LocalAddress row={row} /></dd>
      </div>
      <div>
        <dt><Icon name="server" size={16} />{t("ports.remote_service")}</dt>
        <dd><code>{endpoint(forward.remote_host, forward.remote_port)}</code>
          <small>{portForwardProtocolLabel(forward.protocol)}</small></dd>
      </div>
      <PortActivity row={row} />
    </dl>
    <p>{t(explanation)}</p>
    {row.paused && !canStop && <InlineFeedback severity="warning">{t("ports.connect_first")}</InlineFeedback>}
    {diagnostic && <InlineFeedback severity={state === "error" || error || failure ? "error" : "warning"}>
      {formatText(diagnostic)}
    </InlineFeedback>}
    {confirm ? <div className="port-confirm">
      <p>{t(canStop ? "ports.confirm_stop_delete" : "ports.confirm_delete", { name: forward.name })}</p>
      <div className="port-actions">
        <button autoFocus type="button" disabled={busy} onClick={() => setConfirm(false)}>{t("ports.cancel")}</button>
        <button type="button" className="port-danger" disabled={busy} onClick={async () => {
          setError(null);
          try { await onDelete(); } catch (cause) { setError(localizedErrorText(cause)); }
        }}>{t(canStop ? "ports.stop_delete" : "ports.delete")}</button>
      </div>
    </div> : <div className="port-actions">
      <button type="button" className="port-primary" disabled={busy || (!canStop && row.unavailable)}
        onClick={() => connect ? onConnect() : onChange(retry || !canStop)}>
        {t(connect ? "ports.connect" : retry ? "ports.retry_forward" : canStop ? "ports.stop" : "ports.start")}
      </button>
      {secondaryStop && <button type="button" disabled={busy} onClick={() => onChange(false)}>{t("ports.stop")}</button>}
      {!external && (!canStop || retry) && <button type="button" disabled={busy} onClick={onEdit}>
        {t(canStop ? "ports.stop_edit" : "ports.edit")}
      </button>}
      {!external && <button type="button" className="port-delete" disabled={busy}
        aria-label={t("ports.delete_forward", { name: forward.name })}
        onClick={() => { setError(null); setConfirm(true); }}>
        <Icon name="trash" size={14} />{t("ports.delete")}
      </button>}
    </div>}
  </div>;
}
