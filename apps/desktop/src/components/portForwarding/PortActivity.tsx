import { useLocale } from "../../features/i18n/LocaleContext";
import type { PortRow } from "../../features/portForwarding/portRows";
import { isObservationTime, lastSeenAge } from "../../features/sessions/lastSeen";
import { Icon } from "../ui/Icon";

export function PortLastUsed({ row, now_ms }: { row: PortRow; now_ms?: number }) {
  const { t, intl, locale } = useLocale();
  const time = row.last_used_at_ms;
  const recorded = isObservationTime(time);
  const exact = recorded ? intl.formatDate(time, { dateStyle: "medium", timeStyle: "medium" }) : t("ports.no_usage");
  const title = t("ports.last_used_at", { time: exact });
  if (!recorded) return now_ms === undefined ? exact : <span className="port-age" title={title} aria-label={title}>—</span>;
  return <time className="port-age" dateTime={new Date(time).toISOString()} title={title} aria-label={title}>
    {now_ms === undefined ? exact : lastSeenAge(time, now_ms, locale)}
  </time>;
}

export function RemoteListener({ remote, detailed }: { remote: NonNullable<PortRow["remote"]>; detailed?: boolean }) {
  const { t, intl } = useLocale();
  const { state, protocol, checked_at_ms } = remote;
  const label = state === "partial" ? t("ports.listener_partial", { protocol: protocol.toUpperCase() })
    : t(`ports.listener_${state}`);
  const checked = isObservationTime(checked_at_ms)
    ? t("ports.listener_checked", { time: intl.formatDate(checked_at_ms, { dateStyle: "medium", timeStyle: "short" }) })
    : undefined;
  return <>
    <span className={`port-listener ${state}`} title={detailed ? undefined : checked}>{label}</span>
    {detailed && checked && <small>{checked}</small>}
  </>;
}

export function PortActivity({ row }: { row: PortRow }) {
  const { t } = useLocale();
  return <>
    {row.remote && <div>
      <dt title={t("ports.listener_hint")}><Icon name="ports" size={16} />{t("ports.remote_listener")}</dt>
      <dd className="port-listener-details"><RemoteListener remote={row.remote} detailed /></dd>
    </div>}
    <div>
      <dt title={t("ports.usage_hint")}><Icon name="activity" size={16} />{t("ports.last_used")}</dt>
      <dd><PortLastUsed row={row} /></dd>
    </div>
  </>;
}
