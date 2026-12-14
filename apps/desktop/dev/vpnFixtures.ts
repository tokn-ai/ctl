import type { VpnConnection, VpnConnectionInput } from "../src/lib/types";

export function previewVpnSummary(input: VpnConnectionInput, saved: VpnConnection[]): VpnConnection {
  if (input.provider === "tailscale") return input;
  const prior = saved.find((item) => item.connection_id === input.connection_id);
  if (input.provider === "openvpn") {
    const { provider, connection_id, name } = input;
    const has_credentials = !input.replace_credentials && prior?.provider === "openvpn"
      ? prior.has_credentials
      : input.username !== null;
    return { provider, connection_id, name, has_credentials };
  }
  const { password, ...settings } = input;
  const has_password = password === null
    ? Boolean(prior && "has_password" in prior && prior.has_password)
    : password.length > 0;
  return { ...settings, has_password };
}
