import { useLocale } from "../../features/i18n/LocaleContext";
import type { PortControls } from "../../features/portForwarding/usePortControls";
import { targetLabel } from "../../features/targets/targets";
import type { SshConnectionTarget } from "../../lib/types";
import { Icon } from "../ui/Icon";

export function PortHostRefresh({ model, target, disabled }: {
  model: PortControls;
  target: SshConnectionTarget;
  disabled?: boolean;
}) {
  const { t, locale } = useLocale();
  const label = t("ports.refresh_host", { host: targetLabel(target, locale) });
  const refreshing = model.refreshingHosts.has(target.host_id!);
  return <button type="button" className="icon-button" disabled={disabled || refreshing}
    aria-label={label} title={label} onClick={() => void model.refreshHost(target)}>
    <Icon name="refresh" size={14} class_name={refreshing ? "port-refreshing" : undefined} />
  </button>;
}
