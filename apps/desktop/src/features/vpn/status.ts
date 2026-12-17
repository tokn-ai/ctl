import { translate, type Locale } from "../i18n/messages";
import type { VpnConnection, VpnProvider, VpnState, VpnStatus } from "../../lib/types";

export const vpn_provider_labels: Record<VpnProvider, string> = {
  openconnect: "OpenConnect",
  tailscale: "Tailscale",
  openvpn: "OpenVPN",
};

export function vpnRuntimeId(status: VpnStatus): string {
  return status.vpn_id ?? status.connection_id ?? status.container_name ?? "legacy";
}

/** Only expose the host and origin. URLs can contain credentials or sign-in tokens. */
export function vpnServer(value: string | null | undefined) {
  if (!value) return null;
  try {
    const gateway = new URL(value.includes("://") ? value : `https://${value}`);
    return gateway.protocol === "https:" ? { host: gateway.host, origin: gateway.origin } : null;
  } catch {
    return null;
  }
}

// A container can outlive the last heartbeat. Its presence alone cannot
// establish that this daemon or any other daemon still owns a connection.
export function vpnLocalState(runtime: VpnStatus | null | undefined): VpnState {
  if (!runtime) return "stopped";
  if (runtime.locally_connected === false && runtime.state !== "stopping") return "stopped";
  return runtime.state;
}

function vpnAggregateState(statuses: readonly VpnStatus[]): VpnState {
  if (statuses.some((status) => status.state === "connected")) return "connected";
  if (statuses.some((status) => status.state === "starting")) return "starting";
  if (statuses.some((status) => status.state === "stopping")) return "stopping";
  return "stopped";
}

/** Count this daemon's connections while retaining discovery warnings. */
export function vpnActivity(statuses: readonly VpnStatus[], uncertain_ids: ReadonlySet<string>, discovery_warnings: readonly string[]) {
  const active = statuses.filter((status) => vpnLocalState(status) !== "stopped");
  const observed = active.filter((status) => !vpnUnavailable(status) && !uncertain_ids.has(vpnRuntimeId(status)));
  return {
    state: vpnAggregateState(observed),
    active_count: observed.length,
    inventory_incomplete: discovery_warnings.length > 0 || uncertain_ids.size > 0 || observed.length !== active.length,
  };
}

export function vpnRouteReady(status: VpnStatus | null | undefined): boolean {
  return status?.state === "connected" && status.running && Boolean(status.endpoint) && !status.status_unavailable;
}

export function vpnNeedsSignIn(status: VpnStatus | null | undefined): boolean {
  return status?.provider === "tailscale" && !status.status_unavailable && status.state === "starting" && Boolean(status.auth_url);
}

const STATE_MESSAGES: Record<VpnState, string> = {
  starting: "vpn.connecting",
  connected: "vpn.connected",
  stopping: "vpn.disconnecting",
  stopped: "vpn.disconnected",
};

export function vpnStateLabel(state: VpnState, locale: Locale): string {
  return translate(locale, STATE_MESSAGES[state]);
}

export interface VpnObservation {
  supports_multiple: boolean;
  supported_providers: readonly VpnProvider[];
  status_loaded: boolean;
  status_stale: boolean;
  uncertain_ids: ReadonlySet<string>;
  discovery_warnings: readonly string[];
}

export function vpnUnavailable(runtime: VpnStatus | null | undefined, observation?: VpnObservation) {
  return Boolean(runtime?.status_unavailable || (runtime?.state === "connected" && !vpnRouteReady(runtime)) || observation?.status_stale ||
    (runtime ? observation?.uncertain_ids.has(vpnRuntimeId(runtime)) : observation?.discovery_warnings.length));
}

/** Legacy or incomplete inventory cannot establish that an absent profile is stopped. */
export function vpnProfileUnavailable(connection: VpnConnection | null, runtime: VpnStatus | null | undefined, observation?: VpnObservation) {
  if (vpnUnavailable(runtime, observation)) return true;
  if (!observation || !connection) return false;
  return observation.uncertain_ids.has(connection.connection_id) ||
    (!runtime && observation.status_loaded &&
      (!observation.supports_multiple || !observation.supported_providers.includes(connection.provider ?? "openconnect")));
}

export function vpnRouteDetail(connection: VpnConnection, statuses: readonly VpnStatus[], locale: Locale = "en", observation?: VpnObservation): string {
  const runtime = statuses.find((status) => status.connection_id === connection.connection_id);
  if (vpnProfileUnavailable(connection, runtime, observation)) return translate(locale, "vpn.status_unavailable");
  if (observation && !observation.status_loaded) return translate(locale, "vpn.checking");
  const state = vpnLocalState(runtime);
  if (state === "starting" && vpnNeedsSignIn(runtime)) return translate(locale, "vpn.sign_in_page");
  if (state !== "stopped") return vpnStateLabel(state, locale);
  const provider = connection.provider ?? "openconnect";
  return provider === "openconnect" ? translate(locale, "vpn.connect_when_needed")
    : translate(locale, "vpn.provider_connect_when_needed", { provider: vpn_provider_labels[provider] });
}
