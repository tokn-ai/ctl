import { useCallback, useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import { vpnLocalState, vpnNeedsSignIn, vpnRouteReady, vpnRuntimeId, vpnServer, vpnStateLabel, vpnProfileUnavailable, vpn_provider_labels } from "../../features/vpn/status";
import type { VpnTab, VpnUsage } from "../../features/vpn/usage";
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
  tabs?: readonly VpnTab[];
  inspector: HTMLDivElement | null;
  on_select(open: boolean): void;
  reveal?: boolean;
  on_reveal?(): void;
}

export function VpnConnectionItem({ connection, runtime, model, usage, tabs, inspector, on_select, reveal, on_reveal }: Props) {
  const { t, locale, formatText } = useLocale();
  const menu = useActionMenu();
  const details_id = useId();
  const menu_id = useId();
  const summary = useRef<HTMLButtonElement>(null);
  const close_button = useRef<HTMLButtonElement>(null);
  const focus_details = useRef(false);
  const cancel = useRef<HTMLButtonElement>(null);
  const expanded = inspector !== null;
  const [deletion, setDeletion] = useState<{ revision: string | null } | null>(null);
  const vpn_id = runtime ? vpnRuntimeId(runtime) : connection?.connection_id ?? "legacy";
  const action = model.actions.get(vpn_id);
  const connecting = action?.kind === "connect";
  const action_error = model.action_errors.get(vpn_id);
  const state = action?.kind === "stop" ? "stopping" : connecting ? "starting" : vpnLocalState(runtime);
  const name = connection?.name ?? t(state === "connected" ? "vpn.connected_vpn" : "vpn.connection");
  const uncertain = model.uncertain_ids.has(vpn_id);
  // Even after disconnecting, a running container still locks profile edits.
  const active = runtime !== null || uncertain || Boolean(action);
  const checking = (!model.status_loaded || (uncertain && !runtime)) && !action && !model.status_stale;
  const stale = !action && !checking && vpnProfileUnavailable(connection, runtime, model);
  const foreign = runtime?.locally_connected === false && !connecting;
  const needs_sign_in = !foreign && !stale && !checking && state === "starting" && vpnNeedsSignIn(runtime);
  const signing_in = model.signing_in_ids.has(vpn_id);
  const provider = runtime?.provider ?? connection?.provider ?? "openconnect";
  const label = connection?.name ?? (runtime?.hostname || vpnServer(runtime?.vpn_url)?.host || name);
  const can_copy = !action && !stale && !checking && vpnRouteReady(runtime);
  const external_endpoint = !connection && can_copy ? runtime?.endpoint : null;
  const endpoint_id = `${details_id}-endpoint`;
  const identity = connection ? undefined : [`${details_id}-name`, external_endpoint && endpoint_id, `${details_id}-source`].filter(Boolean).join(" ");
  const status_description = identity ? `${identity} ${details_id}-status` : `${details_id}-status`;
  const supported = model.supported_providers.includes(provider);
  const missing_password = connection && "has_password" in connection && !connection.has_password;
  const can_edit = !active && !checking && !stale && !model.profile_busy && !model.catalog_error;
  const can_connect = supported && model.status_loaded && !model.status_stale && !action && !model.profile_busy &&
    !uncertain && !runtime?.status_unavailable && (model.supports_multiple ||
      (model.statuses.length === 0 && model.actions.size === 0 && model.uncertain_ids.size === 0));
  const status_label = stale ? t("vpn.status_unavailable") : checking ? t("vpn.checking")
    : needs_sign_in ? t("vpn.sign_in_required")
    : !active && missing_password ? t("vpn.missing_password") : vpnStateLabel(state, locale);
  const source_note = model.catalog_loading && !model.catalog_loaded ? t("vpn.loading_saved")
    : !model.catalog_loaded || model.catalog_error ? t("vpn.saved_unavailable") : t("vpn.not_saved");
  const confirming = can_edit && deletion !== null && deletion.revision === model.revision;
  const menu_label = t("vpn.actions", { name });

  // A status poll can replace Sign in with Disconnect or Actions with Cancel.
  // Do not transfer keyboard focus to an action with a different effect.
  const actionRef = useCallback((button: HTMLButtonElement | null) => {
    if (!button) return;
    return () => {
      if (document.activeElement === button) summary.current?.focus({ preventScroll: true });
    };
  }, []);

  useLayoutEffect(() => {
    if (!menu.trigger || menu.trigger.isConnected) return;
    menu.dismiss();
    if (document.activeElement === document.body) summary.current?.focus({ preventScroll: true });
  }, [menu.trigger, menu.dismiss, needs_sign_in]);

  const revealProfile = useEffectEvent(() => {
    setDeletion(null);
    on_select(true);
    summary.current?.focus();
    on_reveal?.();
  });

  useEffect(() => {
    if (reveal) revealProfile();
  }, [reveal]);

  useLayoutEffect(() => {
    if (!inspector) return;
    inspector.scrollTop = 0;
    summary.current?.scrollIntoView?.({ block: "nearest" });
    if (focus_details.current) close_button.current?.focus({ preventScroll: true });
    focus_details.current = false;
  }, [inspector]);

  useEffect(() => {
    if (confirming) cancel.current?.focus();
    else setDeletion(null);
  }, [confirming]);

  function closeDelete() {
    setDeletion(null);
    summary.current?.focus();
  }

  function closeDetails() {
    on_select(false);
    summary.current?.focus();
  }

  function toggleDetails(keyboard: boolean) {
    setDeletion(null);
    if (expanded) return closeDetails();
    focus_details.current = keyboard;
    on_select(true);
  }

  const canceling = state === "starting";
  const connected = !foreign && can_copy;
  const unknown = checking || stale;
  const switch_class = unknown ? "vpn-switch unknown" : connected ? "vpn-switch on" : "vpn-switch";
  const tone = stale || needs_sign_in || (!active && missing_password) ? "attention" : connected ? "connected" : "idle";
  const icon = stale ? "info" : needs_sign_in || (!active && missing_password) ? "key"
    : connected ? "shield_check" : checking || state === "starting" || state === "stopping" ? "refresh" : "shield";
  const stop_label = connection ? t("vpn.cancel_or_disconnect", { canceling: String(canceling), name })
    : canceling ? t("vpn.cancel_connection") : t("vpn.disconnect_vpn");
  const stop = active && !foreign ? (
    <button key={canceling ? "cancel" : "disconnect"} ref={actionRef} type="button" disabled={state === "stopping" || !model.supports_multiple}
      className={connected || unknown ? switch_class : needs_sign_in ? "icon-button" : "vpn-action"}
      title={!model.supports_multiple ? t("vpn.safe_disconnect_requires_update") : stop_label}
      onClick={() => void model.stop(vpn_id)}
      aria-describedby={unknown ? status_description : identity}
      aria-label={stop_label}>
      {connected || unknown ? <span aria-hidden="true" /> : needs_sign_in ? <Icon name="close" size={14} />
        : t(state === "stopping" ? "vpn.disconnecting" : canceling ? "vpn.cancel" : "vpn.disconnect")}
    </button>
  ) : null;

  function primaryAction() {
    if (needs_sign_in) return <button key="sign-in" ref={actionRef} type="button" className="vpn-action" disabled={signing_in} title={t("vpn.finish_sign_in_persistent")}
      onClick={() => void model.signIn(vpn_id)} aria-label={t("vpn.sign_in_named", { name: connection?.name ?? "Tailscale" })}>
      {t(signing_in ? "vpn.opening_browser" : "vpn.sign_in")}
    </button>;
    if (stop) return stop;
    if (runtime && stale) return <button key="refresh" ref={actionRef} type="button" className="icon-button" disabled={model.status_loading}
      onClick={() => void model.refresh()} aria-label={t("vpn.refresh_status")} title={t("vpn.refresh_status")}><Icon name="refresh" /></button>;
    if (!connection || state === "stopping") return null;
    if (missing_password) return <button key="setup" ref={actionRef} type="button" disabled={!can_edit} onClick={() => model.editConnection(connection)}
      aria-label={t("vpn.setup_named", { name })}>{t("vpn.setup")}</button>;
    const label = t(foreign ? "vpn.join_named" : action_error ? "vpn.try_connect" : "vpn.connect_named", { name });
    const retry = action_error && !unknown;
    return <button key="connect" ref={actionRef} type="button" className={retry ? "vpn-action" : switch_class} disabled={!can_connect}
      onClick={() => void model.connect(connection.connection_id)} aria-label={label} title={label} aria-describedby={unknown ? status_description : undefined}>
      {retry ? t(foreign ? "vpn.join" : "vpn.retry") : <span aria-hidden="true" />}
    </button>;
  }

  const details_label = t("vpn.details", { name });
  return <section className={`vpn-connection${expanded || confirming ? " expanded" : ""}`} data-tone={tone} aria-label={name} aria-describedby={identity}
    onKeyDown={(event) => {
      if (expanded && event.key === "Escape" && !event.defaultPrevented) {
        event.stopPropagation();
        closeDetails();
      }
    }}>
    <div className="vpn-connection-heading">
      <button type="button" className="vpn-summary" ref={summary} aria-label={details_label}
        aria-describedby={status_description}
        aria-expanded={expanded} aria-controls={expanded ? details_id : undefined} onClick={(event) => toggleDetails(event.detail === 0)}>
        <Icon name={icon} size={18} class_name={icon === "refresh" ? "vpn-refreshing" : undefined} />
        <span className="vpn-title">
          <strong id={`${details_id}-name`} title={label}>{label}</strong>
          {usage ? <span className="vpn-host-count">{t("vpn.host_count", { count: usage.host_count })}</span> : null}
        </span>
      </button>
      {!confirming ? primaryAction() : null}
      {needs_sign_in ? stop : connection ? <button key="menu" ref={actionRef} className="icon-button" type="button" onClick={menu.toggle} aria-label={menu_label}
        aria-haspopup="menu" aria-controls={menu.trigger ? menu_id : undefined} aria-expanded={Boolean(menu.trigger)} title={menu_label}>
        <Icon name="more" size={16} />
      </button> : null}
      {menu.trigger && connection && !needs_sign_in ? createPortal(<ActionMenu id={menu_id} trigger={menu.trigger} label={menu_label} align="end" on_close={menu.dismiss} actions={[
        { title: expanded ? t("vpn.close_details") : details_label, icon: "info", run: () => toggleDetails(true) },
        { title: t("vpn.edit_action"), label: t("vpn.edit_named", { name }), disabled: !can_edit, icon: "edit",
          tooltip: !can_edit ? t(active ? "vpn.edit_wait" : "vpn.refresh_before_edit") : undefined, run: () => model.editConnection(connection) },
        { title: t("vpn.delete"), label: t("vpn.delete_named", { name }), disabled: !can_edit, icon: "trash", danger: true,
          run: () => { on_select(false); setDeletion({ revision: model.revision }); } },
      ]} />, document.body) : null}
      <div className="vpn-connection-status" id={`${details_id}-status`}>
        <span>{vpn_provider_labels[provider]}</span>
        <span aria-live="polite">{status_label}</span>
      </div>
    </div>
    {!connection ? <small>
      {external_endpoint && !expanded ? <code id={endpoint_id}>{external_endpoint}</code> : null}
      <span id={`${details_id}-source`}>{source_note}</span>
    </small> : null}
    {runtime && stale && model.status_loaded ? <small>{t("vpn.last_known_state", { state: vpnStateLabel(state, locale) })}</small> : null}
    {runtime?.message && !runtime.auth_url && (runtime.status_unavailable || (!stale && !foreign)) ? <small>{runtime.message}</small> : null}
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
    {inspector && createPortal(<div className="vpn-inspector-content" id={details_id} role="group" aria-label={details_label}>
      <header>
        <strong title={label}>{label}</strong>
        <button ref={close_button} className="icon-button" type="button" aria-label={t("vpn.close_details")} title={t("vpn.close_details")} onClick={closeDetails}>
          <Icon name="close" size={14} />
        </button>
      </header>
      {needs_sign_in ? <small>{t("vpn.finish_sign_in_persistent")}</small> : null}
      <VpnConnectionDetails connection={connection} runtime={runtime} usage={usage} tabs={tabs}
        endpoint_id={endpoint_id} can_copy={can_copy} show_endpoint={foreign ? can_copy : active} />
    </div>, inspector)}
  </section>;
}
