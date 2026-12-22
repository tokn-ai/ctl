import { useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { DisplayText } from "../../features/i18n/messages";
import { vpnNeedsSignIn, vpnRouteDetail, vpnUnavailable } from "../../features/vpn/status";
import { localizedErrorText } from "../../lib/errors";
import { connectVpn, openVpnSignIn, stopVpn, vpnStatus } from "../../lib/tauri";
import type { SshConnectionTarget, VpnConnection, VpnStatus } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";

interface Observation {
  target: SshConnectionTarget;
  supported: boolean;
  can_stop: boolean;
  inventory: "checked" | "daemon_stopped" | "unavailable";
  warnings: string[];
  status: VpnStatus | null;
}

/** Mount per route and profile. Opening details never initiates an SSH connection. */
export function RemoteVpnControls({ connection, owner, owner_label }: {
  connection: VpnConnection;
  owner: SshConnectionTarget;
  owner_label: string;
}) {
  const { t, locale, formatText } = useLocale();
  const [observation, setObservation] = useState<Observation | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<DisplayText | null>(null);
  const status = observation?.status;
  const target = observation?.target ?? owner;
  const verified = Boolean(target.remote_info?.remote_id.trim());
  const known = observation?.inventory === "checked" && !vpnUnavailable(status);
  const cold_start = observation?.inventory === "daemon_stopped";
  const stopped = !status || status.state === "stopped";
  const shared = !stopped && status.locally_connected === false;
  const needs_sign_in = !shared && vpnNeedsSignIn(status);
  const can_start = verified && observation?.supported &&
    (cold_start || (known && (stopped || (shared && status.state !== "stopping"))));
  const can_release = known && verified && !shared && !stopped && status.state !== "stopping";
  const detail = !known ? t("route.status_unavailable") : stopped ? t("route.vpn_stopped")
    : shared && status.state !== "stopping" ? t("vpn.disconnected")
    : needs_sign_in ? t("vpn.sign_in_required") : vpnRouteDetail(connection, [status], locale);

  async function perform(action: "status" | "stop" | "sign_in" | "connect") {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      if (action === "status") {
        const snapshot = await vpnStatus(target);
        const matching = snapshot.connections.filter((item) => item.connection_id === connection.connection_id);
        const warnings = snapshot.discovery_warnings ?? [];
        // A standalone SSH gateway may not have a saved account identity.
        // Bind subsequent actions to the exact account observed by this check.
        const remote_info = target.remote_info ?? snapshot.remote_info;
        setObservation({
          target: remote_info ? { ...target, remote_info } : target,
          can_stop: snapshot.supports_multiple,
          supported: (snapshot.supported_providers ?? ["openconnect"]).includes(connection.provider ?? "openconnect"),
          warnings,
          status: matching.length === 1 ? matching[0] : null,
          inventory: snapshot.remote_daemon_stopped && !snapshot.connections.length ? "daemon_stopped"
            : matching.length > 1 || (!matching.length && warnings.length > 0) ? "unavailable" : "checked",
        });
      } else if (action === "connect" && can_start) {
        const result = await connectVpn(connection.connection_id, target);
        setObservation({
          ...observation, status: result, inventory: "checked",
          warnings: cold_start ? [] : observation.warnings,
        });
      } else if (can_release) {
        const id = status?.vpn_id ?? connection.connection_id;
        if (action === "sign_in" && needs_sign_in) await openVpnSignIn(id, target);
        else if (action === "stop" && observation.can_stop) {
          setObservation({ ...observation, status: await stopVpn(id, target) });
        }
      }
    } catch (failure) {
      setError(localizedErrorText(failure));
      if (action !== "sign_in") setObservation({
        target, status: null, inventory: "unavailable", supported: false, can_stop: false, warnings: [],
      });
    } finally {
      setBusy(false);
    }
  }

  return <div className="gateway-remote-vpn">
    {observation ? <small>{t("route.vpn_owner_status", { owner: owner_label, status: detail })}</small> : null}
    {observation?.warnings.length ? <InlineFeedback severity="warning">{t("route.remote_inventory_partial", { detail: observation.warnings.join(" ") })}</InlineFeedback> : null}
    {(known || cold_start) && !observation.supported && stopped ? <small>{t("vpn.remote_update")}</small> : null}
    {(known || cold_start) && !verified ? <small>{t("vpn.verify_owner")}</small> : null}
    <div className="gateway-route-controls">
      <button type="button" disabled={busy} onClick={() => void perform("status")}>{t("route.check_vpn")}</button>
      {can_start ? <button type="button" disabled={busy} onClick={() => void perform("connect")}>{t(shared ? "vpn.join" : "vpn.connect")}</button> : null}
      {can_release && needs_sign_in ? <button type="button" disabled={busy} onClick={() => void perform("sign_in")}>{t("route.sign_in_vpn")}</button> : null}
      {can_release ? <button type="button" title={observation.can_stop ? undefined : t("vpn.safe_disconnect_requires_update")}
        disabled={busy || !observation.can_stop} onClick={() => void perform("stop")}>
        {t(status.state === "starting" ? "vpn.cancel_connection" : "route.disconnect_vpn")}
      </button> : null}
    </div>
    {error ? <InlineFeedback>{formatText(error)}</InlineFeedback> : null}
  </div>;
}
