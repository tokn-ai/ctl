import type { OpenvpnCredentials, VpnConnection, VpnConnectionInput } from "../src/lib/types";

/** Simulate login prompts for sample files. Native OpenVPN validation runs only in the app. */
export function previewCredentialMode(config: string): OpenvpnCredentials {
  if (/^\s*<auth-user-pass>/mu.test(config)) return "inline";
  if (/^\s*auth-user-pass\b/mu.test(config)) return "required";
  return "optional";
}

export function previewVpnSummary(input: VpnConnectionInput, saved: VpnConnection[]): VpnConnection {
  if (input.provider === "tailscale") return input;
  const prior = saved.find((item) => item.connection_id === input.connection_id);
  if (input.provider === "openvpn") {
    const { provider, connection_id, name } = input;
    const has_credentials = !input.replace_credentials && prior?.provider === "openvpn"
      ? prior.has_credentials
      : input.username !== null;
    const credential_mode = input.config !== null ? previewCredentialMode(input.config)
      : prior?.provider === "openvpn" ? prior.credential_mode : null;
    return { provider, connection_id, name, has_credentials, credential_mode };
  }
  const { password, ...settings } = input;
  const has_password = password === null
    ? Boolean(prior && "has_password" in prior && prior.has_password)
    : password.length > 0;
  return { ...settings, has_password };
}
