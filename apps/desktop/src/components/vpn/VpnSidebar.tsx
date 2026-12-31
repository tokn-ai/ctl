import { useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import { vpnRuntimeId } from "../../features/vpn/status";
import { vpnOpenTabs, vpnUsage } from "../../features/vpn/usage";
import type { VpnController } from "../../features/vpn/useVpn";
import type { SessionSummary, WorkspaceHost, WorkspacePortForward, WorkspaceSshGateway } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { guardButtonPress } from "../ui/keyRelease";
import { VpnConnectionEditor } from "./VpnConnectionEditor";
import { VpnConnectionItem } from "./VpnConnectionItem";
import { InlineFeedback } from "../feedback/InlineFeedback";
import "./vpn.css";

interface Props {
  model: VpnController;
  hosts?: readonly WorkspaceHost[];
  gateways?: readonly WorkspaceSshGateway[];
  forwards?: readonly WorkspacePortForward[];
  tabs?: readonly SessionSummary[];
  reveal?: { connection_id: string } | null;
  on_reveal?(): void;
}

export function VpnSidebar({ model, hosts, gateways, forwards, tabs, reveal, on_reveal }: Props) {
  const usage = useMemo(() => vpnUsage(hosts ?? [], gateways ?? [], forwards ?? []), [hosts, gateways, forwards]);
  const open_tabs = useMemo(() => vpnOpenTabs(tabs ?? []), [tabs]);
  const [inspector, setInspector] = useState<HTMLDivElement | null>(null);
  const [selection, setSelection] = useState<string | null>();
  const { t, intl, formatText } = useLocale();
  const edited = model.editor?.connection;
  const changed = edited != null && model.editor?.expected_revision !== model.revision;
  const latest = changed ? model.connections.find((item) => item.connection_id === edited.connection_id) : undefined;
  const saved = new Set(model.connections.map((connection) => connection.connection_id));
  const by_id = new Map(model.statuses.map((runtime) => [runtime.connection_id, runtime]));
  const external = model.statuses.filter(({ connection_id }) => connection_id === null ||
    (connection_id !== model.enrollment_connection_id && !saved.has(connection_id)));
  const rows = [
    ...external.map((runtime) => ({ key: `runtime:${vpnRuntimeId(runtime)}`, connection: null, runtime })),
    ...model.connections.map((connection) => ({
      key: `saved:${connection.connection_id}`, connection, runtime: by_id.get(connection.connection_id) ?? null,
    })),
  ];
  // A single external connection has no saved name, so show its identity on first inspection.
  const selected = selection === undefined && external.length === 1 ? rows[0].key : selection;
  const assigned_ids = new Set([...saved, ...model.statuses.map(vpnRuntimeId)]);
  const detached_errors = [...model.action_errors].filter(([vpn_id]) => !assigned_ids.has(vpn_id));
  const refreshing = model.catalog_loading || model.status_loading;
  const refresh = () => void model.refresh();
  const monitoring_errors = [...new Set([model.status_error, ...model.discovery_warnings, model.catalog_error].filter((message): message is string => Boolean(message)))];
  const monitoring_details = monitoring_errors.map((message) => <p key={message}>{message}</p>);
  const inventory_warning = rows.length > 0 && model.discovery_warnings.length > 0 &&
    !model.status_stale && !model.status_error && !model.catalog_error;
  const monitoring_title = model.status_error || model.status_stale || model.discovery_warnings.length > 0 && model.statuses.length === 0
    ? t("vpn.sidebar_unavailable") : model.discovery_warnings.length > 0 ? t("vpn.sidebar_partial")
      : model.catalog_loaded ? t("vpn.sidebar_could_not_refresh") : t("vpn.sidebar_saved_unavailable");

  return (
    <>
      <aside className="vpn-sidebar" aria-label={t("vpn.connections")} onKeyDownCapture={guardButtonPress}>
        <header className="sidebar-header">
          <strong>{t("vpn.connections")} <span className="vpn-count">{intl.formatNumber(rows.length)}</span></strong>
          <button className="icon-button" type="button" onClick={refresh} disabled={refreshing} aria-label={t("vpn.refresh")} title={t("vpn.refresh")}>
            <Icon name="refresh" class_name={refreshing ? "vpn-refreshing" : undefined} />
          </button>
          <button className="icon-button" type="button" onClick={model.addConnection} disabled={!model.catalog_loaded || model.profile_busy} aria-label={t("vpn.add_connection")} title={t("vpn.add_connection")}>
            <Icon name="plus" />
          </button>
        </header>
        <div className="vpn-sidebar-body">
          {model.statuses.length === 0 && !model.status_loaded && monitoring_errors.length === 0 ? (
            <div className="vpn-notice">
              <p role="status">{t("vpn.checking_sidebar")}</p>
            </div>
          ) : null}
          {model.status_loaded && !model.supports_multiple ? (
            <p className="vpn-notice">{t("vpn.multiple_requires_update")}</p>
          ) : null}
          {!inventory_warning && (monitoring_errors.length > 0 || model.status_stale) ? <InlineFeedback severity="warning" action={{ label: t("vpn.retry_check"), on_click: refresh, disabled: refreshing }}>
            <strong>{monitoring_title}</strong>
            {monitoring_details}
            {model.catalog_loaded && !model.catalog_error ? <p>{t("vpn.offline_add")}</p> : null}
            {model.catalog_error && model.catalog_loaded ? <p>{t("vpn.saved_previous")}</p> : null}
          </InlineFeedback> : null}
          {reveal && model.catalog_loaded && !model.catalog_loading && !model.connections.some((item) => item.connection_id === reveal.connection_id)
            ? <InlineFeedback severity="warning" action={{ label: t("vpn.close"), on_click: () => on_reveal?.() }}>{t("vpn.missing_profile")}</InlineFeedback> : null}
          {detached_errors.map(([vpn_id, message]) => <InlineFeedback key={vpn_id}>{formatText(message)}</InlineFeedback>)}
          {model.catalog_loading && !model.catalog_loaded && external.length === 0 ? <p className="vpn-loading" role="status">{t("vpn.loading_saved")}</p> : null}
          <div className="vpn-connection-list">
            {rows.map(({ key, connection, runtime }) => (
              <VpnConnectionItem
                key={key}
                connection={connection}
                usage={connection ? usage.get(connection.connection_id) : undefined}
                tabs={connection ? open_tabs.get(connection.connection_id) : undefined}
                reveal={Boolean(connection && reveal?.connection_id === connection.connection_id)}
                on_reveal={on_reveal}
                inspector={key === selected ? inspector : null}
                on_select={(open) => setSelection(open ? key : null)}
                runtime={runtime}
                model={model}
              />
            ))}
          </div>
          {model.catalog_loaded && model.status_loaded && !model.status_stale && model.discovery_warnings.length === 0 && rows.length === 0 ? (
            <div className="sidebar-state vpn-empty">
              <Icon name="vpn" size={28} class_name="empty-glyph" />
              <p>{t("vpn.empty")}</p>
              <button type="button" onClick={model.addConnection} disabled={model.profile_busy}>{t("vpn.add")}</button>
            </div>
          ) : null}
        </div>
        <div className="vpn-inspector" ref={setInspector} />
        <footer className="vpn-footer">
          {inventory_warning ? <InlineFeedback severity="warning">
            <details>
              <summary>{monitoring_title}</summary>
              {monitoring_details}
              <button type="button" onClick={refresh} disabled={refreshing}>{t("vpn.retry_check")}</button>
            </details>
          </InlineFeedback> : null}
          <small>{model.last_checked_at === null ? t("vpn.unchecked") : t("vpn.check_time", { stale: String(model.status_stale), time: intl.formatTime(model.last_checked_at, { hour: "2-digit", minute: "2-digit" }) })}</small>
        </footer>
      </aside>
      {model.editor ? createPortal(
        <VpnConnectionEditor
          key={model.editor.editor_id}
          connection={model.editor.connection}
          connections={model.connections}
          saving={model.editor_saving}
          error={model.editor_error}
          on_save={model.saveConnection}
          changed={changed}
          on_reload={latest ? () => model.editConnection(latest) : undefined}
          enrollment_supported={model.supports_tailscale_enrollment}
          on_enrollment_change={model.setEnrollmentConnectionId}
          on_save_enrollment={model.saveEnrollment}
          on_close={model.closeEditor}
        />,
        document.body,
      ) : null}
    </>
  );
}
