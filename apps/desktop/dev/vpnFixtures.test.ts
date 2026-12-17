import { describe, expect, it } from "vitest";
import type { OpenvpnVpnConnectionInput } from "../src/lib/types";
import { previewVpnSummary } from "./vpnFixtures";

describe("preview VPN summaries", () => {
  const profile: OpenvpnVpnConnectionInput = {
    provider: "openvpn", connection_id: "sample", name: "Lab", config: "client",
    replace_credentials: true, username: "sample", password: "fixture",
  };

  it("discards the imported configuration and credentials when saving OpenVPN", () => {
    expect(previewVpnSummary(profile, [])).toEqual({
      provider: "openvpn", connection_id: "sample", name: "Lab", has_credentials: true, credential_mode: "optional",
    });
  });

  it("keeps only the login mode when a saved file is reused or replaced", () => {
    const required = previewVpnSummary({ ...profile, config: "client\nauth-user-pass\n" }, []);
    const edit = { ...profile, config: null, username: null, password: null, replace_credentials: false };
    expect(previewVpnSummary(edit, [required])).toMatchObject({ credential_mode: "required", has_credentials: true });
    const inline = previewVpnSummary({
      ...edit, config: "client\n<auth-user-pass>\nsample\nfixture\n</auth-user-pass>\n", replace_credentials: true,
    }, [required]);
    expect(previewVpnSummary(edit, [inline])).toEqual({
      provider: "openvpn", connection_id: "sample", name: "Lab", has_credentials: false, credential_mode: "inline",
    });
  });

  it("preserves or clears credentials only for the edited OpenVPN profile", () => {
    const saved = [previewVpnSummary(profile, [])];
    const edit = { ...profile, config: null, username: null, password: null, replace_credentials: false };
    expect(previewVpnSummary(edit, saved)).toMatchObject({ has_credentials: true });
    expect(previewVpnSummary({ ...edit, replace_credentials: true }, saved)).toMatchObject({ has_credentials: false });
    expect(previewVpnSummary({ ...edit, connection_id: "other", config: "client" }, saved))
      .toMatchObject({ has_credentials: false });
  });

  it("keeps the password flag when editing a legacy OpenConnect profile", () => {
    const settings = {
      connection_id: "sample", name: "Lab", url: "https://vpn.example.test",
      username: "sample", auth_method: null, target_ip: null,
    };
    const saved = previewVpnSummary({ ...settings, password: "fixture" }, []);
    expect(saved).toEqual({ ...settings, has_password: true });
    expect(previewVpnSummary({ ...settings, provider: "openconnect", password: null }, [saved]))
      .toEqual({ ...settings, provider: "openconnect", has_password: true });
  });

  it("keeps Tailscale settings without adding a password flag", () => {
    const tailnet = {
      provider: "tailscale", connection_id: "sample", name: "Lab", hostname: null, accept_routes: true,
    } as const;
    expect(previewVpnSummary(tailnet, [])).toEqual(tailnet);
  });
});
