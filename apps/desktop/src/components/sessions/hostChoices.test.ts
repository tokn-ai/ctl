import { describe, expect, it } from "vitest";
import { hostFromTarget, hostTarget } from "../../features/workspace/workspaceModel";
import type { TailscaleDevice } from "../../lib/types";
import { hostSelectorChoices, tailscaleDeviceDetail } from "./hostChoices";

const device: TailscaleDevice = {
  node_id: "n123", name: "builder", dns_name: "builder.tailnet.ts.net",
  addresses: ["100.64.0.2"], online: true, os: "linux",
};

describe("host selector ownership groups", () => {
  it("passes only method terms along and never includes the rest of an SSH alias", () => {
    const saved = hostFromTarget({ kind: "ssh", host_id: "build", host_name: "Build", destination: "main" });
    saved.connection_methods.push({
      method_id: "backup", name: "Backup", ssh_config_alias: "private-vector-route",
      target: { kind: "ssh", destination: "fallback.invalid" },
    });
    const choices = (query: string) => hostSelectorChoices([hostTarget(saved, [])], [saved], undefined, "en", query);
    expect(choices("Saved Build")[0].method_query).toBe("");
    const result = choices("Saved Build VeCtOr Back");
    expect(result).toMatchObject([{ method_query: "VeCtOr Back", matched_terms: "VeCtOr Back" }]);
    expect(JSON.stringify(result)).not.toContain("private-vector-route");
  });

  it("groups saved and virtual hosts consistently even when their target order is mixed", () => {
    const virtual = {
      ...hostFromTarget({ kind: "ssh", host_id: "ssh-config:build", destination: "build" }),
      source: "ssh_config" as const,
    };
    const saved = hostFromTarget({ kind: "ssh", host_id: "saved", destination: "office" });
    const customized = { ...virtual, host_id: "ssh-config:custom", name: "My machine", source: "saved" as const };
    const choices = hostSelectorChoices([
      hostTarget(virtual, []), { kind: "local" }, hostTarget(saved, []), hostTarget(customized, []),
    ], [virtual, saved, customized]);
    expect(choices).toEqual([
      { id: "local", label: "local", group: "This machine" },
      { id: "host:saved", label: "office", group: "Saved hosts" },
      { id: "host:ssh-config:custom", label: "My machine", group: "Saved hosts" },
      { id: "host:ssh-config:build", label: "build", group: "SSH config · Virtual" },
    ]);
  });

  it("groups Tailscale projections separately and moves customized hosts into saved hosts", () => {
    const virtual = {
      ...hostFromTarget({ kind: "ssh", host_id: "tailscale:n123", destination: "builder" }),
      source: "tailscale" as const,
      tailscale_device: device,
    };
    const customized = { ...virtual, host_id: "tailscale:n456", name: "My builder", source: "saved" as const };
    expect(hostSelectorChoices([hostTarget(virtual, []), hostTarget(customized, [])], [virtual, customized])).toEqual([
      { id: "host:tailscale:n456", label: "My builder", group: "Saved hosts", detail: "Online · linux · builder.tailnet.ts.net" },
      { id: "host:tailscale:n123", label: "builder", group: "Tailscale · Virtual", detail: "Online · linux · builder.tailnet.ts.net" },
    ]);
  });

  it("shows offline and unknown device states without treating them as SSH connection status", () => {
    expect(tailscaleDeviceDetail({ ...device, online: false })).toBe("Offline · linux · builder.tailnet.ts.net");
    expect(tailscaleDeviceDetail({ ...device, online: null, dns_name: null, os: null })).toBe("Status unknown · 100.64.0.2");
  });

  it.each([false, null, undefined])("hides virtual Tailscale devices without online status while retaining saved hosts (%s)", (online) => {
    const virtual = {
      ...hostFromTarget({ kind: "ssh", host_id: "tailscale:n123", destination: "builder" }),
      source: "tailscale" as const,
      ...(online === undefined ? {} : { tailscale_device: { ...device, online } }),
    };
    const saved = { ...virtual, host_id: "saved", source: "saved" as const };
    const choices = hostSelectorChoices([hostTarget(virtual, []), hostTarget(saved, [])], [virtual, saved]);
    expect(choices).toHaveLength(1);
    expect(choices[0]).toMatchObject({ id: "host:saved", label: "builder", group: "Saved hosts" });
  });
});
