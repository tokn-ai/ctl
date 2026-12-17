import type { ConnectionTarget, SshConnectionTarget } from "../../lib/types";
import { errorCode } from "../../lib/errors";
import { localVpnConnectionId, resolveVpnRouteStep, resolvedVpnExecutionTarget } from "./sshRoute";

interface VpnOwner {
  target: SshConnectionTarget;
  name: string;
}

/** Resolve the reported VPN ordinal in the failed attempt, never in a newer host definition. */
function failedRemoteVpn(target: ConnectionTarget, error: unknown) {
  if (target.kind !== "ssh" || typeof error !== "object" || error === null || !("vpn_route_index" in error)) return null;
  const vpn_route_index = error.vpn_route_index;
  if (typeof vpn_route_index !== "number" || !Number.isInteger(vpn_route_index) || vpn_route_index < 0) return null;
  const route = [
    ...(target.vpn_connection_id ? [resolveVpnRouteStep({ vpn_connection_id: target.vpn_connection_id })] : []),
    ...(target.gateways ?? []),
  ];
  const index = route.flatMap((gateway, index) => gateway.kind === "vpn" ? [index] : [])[vpn_route_index];
  if (index === undefined) return null;
  const vpn = route[index];
  const owner = resolvedVpnExecutionTarget(route, index);
  if (!owner || vpn.kind !== "vpn" || !vpn.vpn_connection_id?.trim()) return null;
  return { connection_id: vpn.vpn_connection_id, owner: { target: owner, name: route[index - 1].name } };
}

export function remoteVpnUpdateOwner(target: ConnectionTarget, error: unknown): VpnOwner | null {
  if (errorCode(error) !== "remote_vpn_components_update_required") return null;
  return failedRemoteVpn(target, error)?.owner ?? null;
}

export type VpnSignIn =
  | { kind: "local"; connection_id: string }
  | { kind: "remote"; connection_id: string; owner: VpnOwner }
  | { kind: "route_hint" };

export function vpnSignInRecovery(target: ConnectionTarget, error: unknown): VpnSignIn | null {
  if (target.kind !== "ssh") return null;
  const code = errorCode(error);
  if (code === "remote_vpn_sign_in_required") {
    const remote = failedRemoteVpn(target, error);
    return remote?.owner.target.remote_info?.remote_id.trim() ? { kind: "remote", ...remote } : { kind: "route_hint" };
  }
  const connection_id = code === "vpn_sign_in_required" ? localVpnConnectionId(target) : undefined;
  return connection_id ? { kind: "local", connection_id } : null;
}
