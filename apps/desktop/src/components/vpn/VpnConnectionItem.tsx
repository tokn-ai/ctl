import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import { vpnNeedsSignIn, vpnRuntimeId, vpnStateLabel, vpnProfileUnavailable, vpn_provider_labels } from "../../features/vpn/status";
import type { VpnUsage } from "../../features/vpn/usage";
import type { VpnController } from "../../features/vpn/useVpn";
import type { VpnConnection, VpnStatus } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { ActionMenu } from "../ui/ActionMenu";
import { Icon } from "../ui/Icon";
import { useActionMenu } from "../ui/useActionMenu";
import { VpnConnectionDetails, VpnDependencies } from "./VpnConnectionDetails";

interface Props {
  connection: VpnConnection | null;
  runtime: VpnStatus | null;
  model: VpnController;
  usage?: VpnUsage;
  reveal?: boolean;
  on_reveal?(): void;
}

export function VpnConnectionItem({ connection, runtime, model, usage, reveal, on_reveal }: Props) {
  const { t, locale, formatText } = useLocale();
  const menu = useActionMenu();
  const details_id = useId();
  const summary = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const [expanded, setExpanded] = useState(!connection);
  const [deletion, setDeletion] = useState<{ revision: string | null } | null>(null);
  const vpn_id = runtime ? vpnRuntimeId(runtime) : connection?.connection_id ?? "legacy";
  const action = model.actions.get(vpn_id);
  const connecting = action?.kind === "connect";
  const action_error = model.action_errors.get(vpn_id);
  const state = action?.kind === "stop" ? "stopping" : connecting ? "starting" : runtime?.state ?? "stopped";
  const name = connection?.name ?? t(state === "connected" ? "vpn.connected_vpn" : "vpn.connection");
  const uncertain = model.uncertain_ids.has(vpn_id);
  const active = runtime !== null || uncertain || Boolean(action);
  const checking = (!model.status_loaded || (uncertain && !runtime)) && !action && !model.status_stale;
  const stale = !action && !checking && vpnProfileUnavailable(connection, runtime, model);
  const foreign = runtime?.locally_connected === false && !connecting;
  const needs_sign_in = !foreign && !stale && !checking && state === "starting" && vpnNeedsSignIn(runtime);
  const signing_in = model.signing_in_ids.has(vpn_id);
  const provider = runtime?.provider ?? connection?.provider ?? "openconnect";
  const supported = model.supported_providers.includes(provider);
  const missing_password = connection && "has_password" in connection && !connection.has_password;
  const can_edit = !active && !checking && !stale && !model.profile_busy && !model.catalog_error;
  const can_connect = supported && model.status_loaded && !model.status_stale && !action && !model.profile_busy &&
    !uncertain && !runtime?.status_unavailable && (model.supports_multiple ||
      (model.statuses.length === 0 && model.actions.size === 0 && model.uncertain_ids.size === 0));
  const status_label = stale ? t("vpn.status_unavailable") : checking ? t("vpn.checking")
    : needs_sign_in ? t("vpn.sign_in_required") : foreign && (state === "connected" || state === "starting") ? t(connection ? "vpn.shared_available" : "vpn.shared")
    : !active && missing_password ? t("vpn.missing_password") : vpnStateLabel(state, locale);
  const source_note = model.catalog_loading && !model.catalog_loaded ? t("vpn.loading_saved")
    : !model.catalog_loaded || model.catalog_error ? t("vpn.saved_unavailable") : t("vpn.not_saved");
  const confirming = can_edit && deletion !== null && deletion.revision === model.revision;
  const menu_label = t("vpn.actions", { name });

  useEffect(() => {
    if (!reveal) return;
    setExpanded(true);
    summary.current?.focus();
    summary.current?.scrollIntoView?.({ block: "nearest" });
    on_reveal?.();
  }, [reveal, on_reveal]);

  useEffect(() => {
    if (confirming) cancel.current?.focus();
    else setDeletion(null);
  }, [confirming]);

  function closeDelete() {
    setDeletion(null);
    summary.current?.focus();
  }

  const canceling = state === "starting";
  const stop = active && !foreign ? (
    <button type="button" disabled={state === "stopping" || !model.supports_multiple}
      title={!model.supports_multiple ? t("vpn.safe_disconnect_requires_update") : undefined}
      onClick={() => void model.stop(vpn_id)}
      aria-label={connection ? t("vpn.cancel_or_disconnect", { canceling: String(canceling), name })
        : canceling ? t("vpn.cancel_connection") : t("vpn.disconnect_vpn")}>
      {t(state === "stopping" ? "vpn.disconnecting" : canceling ? "vpn.cancel" : "vpn.disconnect")}
    </button>
  ) : null;

  function primaryAction() {
    if (needs_sign_in) return <button type="button" disabled={signing_in}
      onClick={() => void model.signIn(vpn_id)} aria-label={t("vpn.sign_in_named", { name: connection?.name ?? "Tailscale" })}>
      {t(signing_in ? "vpn.opening_browser" : "vpn.sign_in")}
    </button>;
    if (stop) return stop;
    if (model.status_stale || (runtime && stale)) return <button type="button" disabled={model.status_loading}
      onClick={() => void model.refresh()} aria-label={t("vpn.refresh_status")}>{t("vpn.retry")}</button>;
    if (!connection || (foreign && state !== "connected" && state !== "starting")) return null;
    if (missing_password) return <button type="button" disabled={!can_edit} onClick={() => model.editConnection(connection)}
      aria-label={t("vpn.setup_named", { name })}>{t("vpn.setup")}</button>;
    return <button type="button" disabled={!can_connect} onClick={() => void model.connect(connection.connection_id)}
      aria-label={t(foreign ? "vpn.join_named" : action_error ? "vpn.try_connect" : "vpn.connect_named", { name })}>
      {t(foreign ? "vpn.join" : action_error ? "vpn.retry" : "vpn.connect")}
    </button>;
  }

  return <section className={`vpn-connection${expanded || confirming ? " expanded" : ""}`} aria-label={name}>
    <div className="vpn-connection-heading">
      <button type="button" className="vpn-summary" ref={summary} aria-label={t("vpn.details", { name })}
        aria-expanded={expanded} aria-controls={details_id} onClick={() => { setDeletion(null); setExpanded(!expanded); }}>
        <span className={`vpn-indicator ${stale ? "stale" : checking || foreign ? "unknown" : state}`} aria-hidden="true" />
        <strong title={name}>{name}</strong>
        <Icon name={expanded ? "chevron_down" : "chevron_right"} size={12} />
      </button>
      {!confirming ? primaryAction() : null}
      {connection ? <button className="icon-button" type="button" onClick={menu.toggle} aria-label={menu_label}
        aria-haspopup="menu" aria-expanded={Boolean(menu.trigger)} title={menu_label}>
        <Icon name="more" size={16} />
      </button> : null}
      {menu.trigger && connection ? createPortal(<ActionMenu trigger={menu.trigger} label={menu_label} align="end" on_close={menu.dismiss} actions={[
        { title: t("vpn.edit_action"), label: t("vpn.edit_named", { name }), disabled: !can_edit, icon: "edit",
          tooltip: !can_edit ? t(active ? "vpn.edit_wait" : "vpn.refresh_before_edit") : undefined, run: () => model.editConnection(connection) },
        { title: t("vpn.delete"), label: t("vpn.delete_named", { name }), disabled: !can_edit, icon: "trash", danger: true,
          run: () => { setExpanded(false); setDeletion({ revision: model.revision }); } },
      ]} />, document.body) : null}
    </div>
    <div className="vpn-connection-status">
      <span aria-live="polite">{status_label}</span>
      <span>{vpn_provider_labels[provider]}</span>
    </div>
    {!connection ? <small>{source_note}</small> : null}
    {runtime && stale && model.status_loaded ? <small>{t("vpn.last_known_state", { state: vpnStateLabel(runtime.state, locale) })}</small> : null}
    {needs_sign_in ? <div className="vpn-login"><small>{t("vpn.finish_sign_in_persistent")}</small>{stop}</div> : null}
    {runtime?.message && !runtime.auth_url && (!stale || runtime.status_unavailable) ? <small>{runtime.message}</small> : null}
    {connection && !supported && model.status_loaded ? <small>{t("vpn.provider_requires_update", { provider: vpn_provider_labels[provider] })}</small> : null}
    {action_error ? <InlineFeedback>{formatText(action_error)}</InlineFeedback> : null}
    {confirming && connection ? <div className="vpn-delete" onKeyDown={(event) => {
      if (event.key === "Escape") { event.stopPropagation(); closeDelete(); }
    }}>
      <p role="alert">{usage ? t("vpn.delete_in_use") : t(provider === "tailscale" ? "vpn.confirm_device" : "vpn.confirm_delete", { name })}</p>
      {usage ? <VpnDependencies usage={usage} /> : null}
      <div className="vpn-connection-actions">
        <button type="button" ref={cancel} onClick={closeDelete}>{t("vpn.cancel")}</button>
        {!usage ? <button type="button" className="vpn-delete-confirm" aria-label={t("vpn.delete_named", { name })}
          onClick={() => { closeDelete(); void model.deleteConnection(connection.connection_id); }}>{t("vpn.delete")}</button> : null}
      </div>
    </div> : null}
    <div className="vpn-expanded" id={details_id} hidden={!expanded}>
      {expanded ? <VpnConnectionDetails connection={connection} runtime={runtime} active={active} usage={usage}
        can_copy={!stale && !checking && state === "connected"} /> : null}
    </div>
  </section>;
}
