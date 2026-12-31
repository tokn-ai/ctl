import type { OpenvpnCredentials, VpnConnection, VpnConnectionInput, VpnSnapshot, VpnStatus } from "../src/lib/types";

/** A full refresh restores discovery in the offline fixture. */
export function previewVpnMonitor(mode: string | null, snapshot: VpnSnapshot, now = Date.now) {
  let profile_reads = 0;
  const deadlines = new WeakMap<VpnStatus, number>();
  return {
    profilesLoaded() { profile_reads++; },
    interest(runtime: VpnStatus | undefined, joined: boolean) {
      if (!runtime?.shared_container) return;
      runtime.locally_connected = joined;
      // Another daemon keeps Research alive in the overview and routes fixtures.
      if (joined) deadlines.delete(runtime);
      else if (mode === "release" || mode === "tailscale-sign-in") deadlines.set(runtime, now() + 15_000);
      return structuredClone(runtime);
    },
    status(): VpnSnapshot {
      const time = now();
      snapshot.connections = snapshot.connections.filter((runtime) => (deadlines.get(runtime) ?? Infinity) > time);
      const current = structuredClone(snapshot);
      if (mode === "offline" && profile_reads < 2) {
        current.discovery_warnings = ["VPN status is unavailable. Check the connection to ctld and refresh."];
        for (const status of current.connections) {
          status.status_unavailable = true;
          status.endpoint = null;
          status.auth_url = null;
        }
      }
      return current;
    },
  };
}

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
