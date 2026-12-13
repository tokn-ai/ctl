import { useLocale } from "../../features/i18n/LocaleContext";
import { ControlPopover } from "../ui/ControlPopover";
import { Icon } from "../ui/Icon";
import type { SessionSummary } from "../../lib/types";
import { useTerminalStatistics, useTerminalStatisticsStore } from "../../features/statistics/TerminalStatisticsContext";
import { formatStatisticsBytes, formatStatisticsDuration, formatStatisticsHistory, formatStatisticsRate } from "./statisticsFormat";

interface Props {
  session: SessionSummary | null;
  inert?: boolean;
  on_resume?(): void;
}

export function TerminalStatistics({ session, inert, on_resume }: Props) {
  const { t } = useLocale();
  const store = useTerminalStatisticsStore();
  if (!store) return null;
  return <div className="terminal-statistics">
    <ControlPopover label={t("statistics.label")} title={t("statistics.tooltip")} disabled={inert}
      trigger_content={<Icon name="activity" />} on_pointer_escape={on_resume}>
      <StatisticsDetails session={session} />
    </ControlPopover>
  </div>;
}

// Subscribe to live samples only while the panel is visible.
function StatisticsDetails({ session }: Pick<Props, "session">) {
  const { t, locale } = useLocale();
  const statistics = useTerminalStatistics(session);
  if (!statistics) return null;
  const history = formatStatisticsHistory(statistics.history_downloaded_bytes, statistics.history_retained_bytes, locale);
  const history_title = t("statistics.history_description");
  const history_state = statistics.history_stale ? t("statistics.history_stale") : "";
  return (
    <section className="terminal-statistics-details" aria-label={t("statistics.section")}>
      <strong>{t("statistics.page_traffic")}</strong>
      <dl>
        <dt>{t("statistics.events_received")}</dt><dd>{statistics.events_received.toLocaleString(locale)}</dd>
        <dt>{t("statistics.upload")}</dt><dd>{formatStatisticsRate(statistics.upload_bytes_per_second, locale)}</dd>
        <dt>{t("statistics.download")}</dt><dd>{formatStatisticsRate(statistics.download_bytes_per_second, locale)}</dd>
        <dt>{t("statistics.bytes_uploaded")}</dt><dd>{formatStatisticsBytes(statistics.uploaded_bytes, locale)}</dd>
        <dt>{t("statistics.bytes_downloaded")}</dt><dd>{formatStatisticsBytes(statistics.downloaded_bytes, locale)}</dd>
      </dl>
      <p>{t("statistics.traffic_description")}</p>
      <strong>{t("statistics.selected_session")}</strong>
      <dl>
        <dt>{t("statistics.history_sizes")}</dt><dd>{session ? history : "—"}</dd>
        <dt>{t("statistics.heartbeat")}</dt><dd>{formatStatisticsDuration(statistics.round_trip_ms, locale)}</dd>
        <dt>{t("statistics.event_lag")}</dt><dd>{formatStatisticsDuration(statistics.event_lag_ms, locale)}</dd>
        <dt>{t("statistics.pending_events")}</dt><dd>{statistics.pending_events.toLocaleString(locale)}</dd>
      </dl>
      <p>{history_title}{history_state} {statistics.history_retained_bytes === null ? t("statistics.history_unavailable") : ""}</p>
      <p>{t("statistics.timing_description")}</p>
    </section>
  );
}
