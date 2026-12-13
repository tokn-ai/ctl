import { useId, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { targetLabel } from "../../features/targets/targets";
import { ControlPopover } from "../ui/ControlPopover";
import { Icon } from "../ui/Icon";
import type { SessionSummary } from "../../lib/types";
import { useTerminalStatistics, useTerminalStatisticsStore } from "../../features/statistics/TerminalStatisticsContext";
import { formatStatisticsBytes, formatStatisticsDuration, formatStatisticsHistory, formatStatisticsRate } from "./statisticsFormat";
import "./TerminalStatistics.css";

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
  const [expanded, setExpanded] = useState(false);
  const notes_id = useId();
  if (!statistics) return null;
  const event_rate = statistics.events_per_second.toLocaleString(locale, { maximumFractionDigits: 1 });
  const history = formatStatisticsHistory(statistics.history_downloaded_bytes, statistics.history_retained_bytes, locale);
  const host = session && targetLabel(session.target, locale);
  const identity = session?.name && session.name !== host ? `${session.name} · ${host}` : host;
  return (
    <section className="terminal-statistics-details" aria-label={t("statistics.section")}>
      <table aria-label={t("statistics.page_traffic")}>
        <thead>
          <tr>
            <th scope="col">{t("statistics.page_traffic")}</th>
            <th scope="col">{t("statistics.current_rate")}</th>
            <th scope="col">{t("statistics.total")}</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <th scope="row">{t("statistics.download")}</th>
            <td>{formatStatisticsRate(statistics.download_bytes_per_second, locale)}</td>
            <td>{formatStatisticsBytes(statistics.downloaded_bytes, locale)}</td>
          </tr>
          <tr>
            <th scope="row">{t("statistics.upload")}</th>
            <td>{formatStatisticsRate(statistics.upload_bytes_per_second, locale)}</td>
            <td>{formatStatisticsBytes(statistics.uploaded_bytes, locale)}</td>
          </tr>
          <tr>
            <th scope="row">{t("statistics.events_received")}</th>
            <td>{t("statistics.event_rate", { count: event_rate })}</td>
            <td>{statistics.events_received.toLocaleString(locale)}</td>
          </tr>
        </tbody>
      </table>
      {session && <>
        <header>
          <strong>{t("statistics.selected_session")}</strong>
          <bdi title={identity ?? undefined}>{identity}</bdi>
        </header>
        <dl>
          <dt>{t("statistics.history_sizes")}</dt><dd>{history}</dd>
          <dt>{t("statistics.heartbeat")}</dt><dd>{formatStatisticsDuration(statistics.round_trip_ms, locale)}</dd>
          <dt>{t("statistics.event_lag")}</dt><dd>{formatStatisticsDuration(statistics.event_lag_ms, locale)}</dd>
          <dt>{t("statistics.pending_events")}</dt><dd>{statistics.pending_events.toLocaleString(locale)}</dd>
        </dl>
        {statistics.history_stale && <p className="status-tone-warning">{t("statistics.history_stale")}</p>}
        {statistics.history_retained_bytes === null && <p>{t("statistics.history_unavailable")}</p>}
      </>}
      <div className="statistics-notes">
        <button type="button" aria-expanded={expanded} aria-controls={notes_id}
          onClick={() => setExpanded(!expanded)}>
          <Icon name={expanded ? "chevron_down" : "chevron_right"} size={14} />
          {t("statistics.notes")}
        </button>
        <div id={notes_id} hidden={!expanded}>
          <p>{t("statistics.traffic_description")}</p>
          {session && <>
            <p>{t("statistics.history_description")}</p>
            <p>{t("statistics.timing_description")}</p>
          </>}
        </div>
      </div>
    </section>
  );
}
