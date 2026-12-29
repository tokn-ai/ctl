import { useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { LocalizedError, message } from "../../features/i18n/messages";
import { useNotificationEnvironment } from "../../features/notifications/NotificationContext";
import { isWindowsClient, LOCAL_WSL_TARGET, targetLabel } from "../../features/targets/targets";
import { vpnRuntimeId, vpnServer } from "../../features/vpn/status";
import type { VpnTab, VpnUsage } from "../../features/vpn/usage";
import { localizedErrorText } from "../../lib/errors";
import type { VpnConnection, VpnProvider, VpnStatus } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { RemoteVpnControls } from "./RemoteVpnControls";

export function VpnSetup({ provider }: { provider: VpnProvider }) {
  const { t } = useLocale();
  return <details className="vpn-setup">
    <summary>{t("vpn.engine_help")}</summary>
    {isWindowsClient() ? <p>{t("vpn.engine_windows")}</p> : null}
    {provider === "tailscale" ? <p>{t("vpn.tailscale_setup")}</p> : <>
      <p>{t("vpn.engine_note")}</p>
      <code>./docker/{provider}/run.sh build</code>
    </>}
  </details>;
}

export function VpnDependencies({ usage }: { usage: VpnUsage }) {
  const { t } = useLocale();
  return <div className="vpn-dependencies">
    <strong>{t("vpn.saved_routes")}</strong>
    <ul>{usage.methods.map(({ host, method, forwards }, index) => (
      <li key={index}><Icon name="server" size={14} />{host} · {method}
        {forwards.length > 0 ? <small>{t("vpn.forwards", { names: forwards.join(", ") })}</small> : null}
      </li>
    ))}</ul>
  </div>;
}

interface Props {
  connection: VpnConnection | null;
  runtime: VpnStatus | null;
  usage?: VpnUsage;
  tabs?: readonly VpnTab[];
  endpoint_id: string;
  can_copy: boolean;
  show_endpoint: boolean;
}

export function VpnConnectionDetails({ connection, runtime, usage, tabs, endpoint_id, can_copy, show_endpoint }: Props) {
  const { t, locale } = useLocale();
  const wsl = connection && isWindowsClient() ? targetLabel(LOCAL_WSL_TARGET, locale) : null;
  const notifications = useNotificationEnvironment()?.store;
  const [copied_endpoint, setCopiedEndpoint] = useState<string | null>(null);
  const provider = runtime?.provider ?? connection?.provider ?? "openconnect";
  const saved = connection?.provider === "tailscale" || connection?.provider === "openvpn" ? null : connection;
  const hostname = runtime?.hostname ?? (connection?.provider === "tailscale" ? connection.hostname : null);
  // A previous loopback port can be reassigned while the engine is unreachable.
  const endpoint = can_copy ? runtime?.endpoint : null;
  const vpn_url = vpnServer(runtime?.vpn_url ?? saved?.url)?.origin;
  const username = runtime?.username ?? saved?.username;

  async function copyEndpoint() {
    if (!runtime || !endpoint) return;
    try {
      if (!navigator.clipboard?.writeText) throw new LocalizedError("vpn.clipboard_unavailable");
      await navigator.clipboard.writeText(endpoint);
      setCopiedEndpoint(endpoint);
    } catch (failure) {
      notifications?.notify(`vpn:copy:${vpnRuntimeId(runtime)}`, {
        severity: "error", title: message("vpn.copy_failed"), source: message("vpn.source"),
        message: message("vpn.named_error", { name: connection?.name ?? message("vpn.connection"), error: localizedErrorText(failure) }),
      });
    }
  }

  return <>
    {usage ? <VpnDependencies usage={usage} /> : null}
    {tabs?.length ? <div className="vpn-dependencies">
      <strong>{t("vpn.open_tabs")}</strong>
      <ul>{tabs.map(({ host, name }, index) =>
        <li key={index}><Icon name="terminal" size={14} />{name} · {host}</li>)}</ul>
    </div> : null}
    {wsl || usage?.owners.size ? <strong className="vpn-owner">{t("vpn.local")}</strong> : null}
    {runtime?.locally_connected === false && endpoint ? <small>{t("vpn.proxy_linger")}</small> : null}
    <dl className="vpn-connection-details">
      {provider === "tailscale" ? <>
        <div><dt>{t("vpn.tailscale_device_name")}</dt><dd>{hostname ?? t("vpn.device_name_later")}</dd></div>
        {runtime?.tailnet ? <div><dt>{t("vpn.tailnet")}</dt><dd>{runtime.tailnet}</dd></div> : null}
      </> : provider === "openconnect" ? <div>
        <dt>{t("vpn.server")}</dt>
        <dd>{vpn_url ?? t("vpn.unavailable")}</dd>
      </div> : null}
      {connection?.provider === "openvpn" ? <div>
        <dt>{t("vpn.config_label")}</dt>
        <dd>{t(connection.credential_mode === "inline" ? "vpn.imported_inline"
          : connection.has_credentials ? "vpn.imported_credentials" : "vpn.imported_config")}</dd>
      </div> : null}
      {provider !== "openvpn" ? <div>
        <dt>{t("vpn.username")}</dt>
        <dd>{username ?? t("vpn.unavailable")}</dd>
      </div> : null}
      {show_endpoint ? <div>
        <dt className="vpn-endpoint-heading">
          <span>{t("vpn.socks_endpoint")}</span>
          {endpoint ? <button type="button" onClick={() => void copyEndpoint()} aria-label={t("vpn.copy_endpoint")} title={t("vpn.copy_endpoint")}>
            <Icon name={copied_endpoint === endpoint ? "check" : "copy"} size={12} />
          </button> : null}
        </dt>
        <dd><code id={endpoint_id}>{endpoint ?? (runtime?.state === "starting" ? t("vpn.pending") : t("vpn.unavailable"))}</code></dd>
      </div> : null}
    </dl>
    {connection && wsl ? <div className="vpn-gateways">
      <strong>{wsl}</strong>
      <small>{t("vpn.wsl_helper")}</small>
      <RemoteVpnControls key={connection.connection_id} connection={connection} owner={LOCAL_WSL_TARGET} owner_label={wsl} />
    </div> : null}
    {connection && usage?.owners.size ? <div className="vpn-gateways">
      <strong>{t("vpn.other_hosts")}</strong>
      {[...usage.owners].map(([key, { name, target }]) =>
        <div key={key}>
          <span>{name}</span>
          <RemoteVpnControls connection={connection} owner={target} owner_label={name} />
        </div>)}
    </div> : null}
    <VpnSetup provider={provider} />
  </>;
}
