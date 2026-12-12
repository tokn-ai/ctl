import { translate, type Locale } from "../../features/i18n/messages";
import type { ConnectionTarget, TailscaleDevice, WorkspaceHost } from "../../lib/types";
import { targetKey, targetLabel } from "../../features/targets/targets";
import { hostSearchText } from "../../features/targets/hostSearch";
import { searchWithContext } from "../../lib/searchTerms";

interface HostChoice {
  id: string;
  label: string;
  group: string;
  detail?: string;
  matched_terms?: string;
}

export function tailscaleDeviceDetail(device: TailscaleDevice, locale: Locale = "en"): string {
  return [
    translate(locale, device.online === null ? "host_group.unknown" : device.online ? "host_group.online" : "host_group.offline"),
    device.os,
    device.dns_name || device.addresses[0],
  ].filter(Boolean).join(" · ");
}

/** Group by ownership, so customized projections appear with saved hosts. */
export function hostSelectorChoices(
  targets: readonly ConnectionTarget[],
  hosts: readonly WorkspaceHost[] = [],
  localLabel?: string,
  locale: Locale = "en",
  query = "",
) {
  const match = searchWithContext(query, ["host"], locale);
  const hostRecords = new Map(hosts.map((host) => [host.host_id, host]));
  const groups = new Map<string, HostChoice[]>([
    ["host_group.machine", []],
    ["host_group.saved", []],
    ["host_group.virtual_ssh", []],
    ["host_group.virtual_tailscale", []],
    ["host_group.unavailable", []],
  ]);
  for (const target of targets) {
    const host = target.kind === "ssh" && target.host_id ? hostRecords.get(target.host_id) : undefined;
    const source = host?.source;
    if (source === "tailscale" && host?.tailscale_device?.online !== true) continue;
    const group = target.kind === "local" ? "host_group.machine"
      : source === "ssh_config" ? "host_group.virtual_ssh"
      : source === "tailscale" ? "host_group.virtual_tailscale"
      : source === "unavailable" ? "host_group.unavailable" : "host_group.saved";
    const choice: HostChoice = {
      id: targetKey(target),
      label: target.kind === "local" && localLabel !== undefined ? localLabel : targetLabel(target, locale),
      group: translate(locale, group),
      ...(host?.tailscale_device ? { detail: tailscaleDeviceDetail(host.tailscale_device, locale) } : {}),
    };
    if (match) {
      const hits = match([choice.label, choice.detail, choice.group], { host: hostSearchText(target, host, locale) });
      if (!hits) continue;
      if (hits.length) choice.matched_terms = hits[0].terms;
    }
    groups.get(group)!.push(choice);
  }
  return [...groups.values()].flat();
}
