import type { ReactElement } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { activeProgramLabel } from "../../features/terminal/programLabels";
import { useTabActivity } from "../../features/terminal/TabActivityContext";
import "./TabActivityIndicator.css";

interface TabIndicator {
  label?: string;
  metric?: ReactElement;
  marker?: ReactElement;
}

const attention_paths = {
  question: "M3.4 3.7a2.6 2.5 0 1 1 4 2.1Q6 6.6 6 7.4M6 10.5v.01",
  approval: "M6 1 10 2.6V5Q10 8.5 6 11 2 8.5 2 5V2.6Z",
  auth: "M3.5 5V3.5a2.5 2.5 0 0 1 5 0V5M2 5h8v6H2zM6 7.5v1",
  other: "M6 1.5V7M6 10.5v.01",
};

/** Subscribe at the row or tab so a metric sample doesn't rerender the whole list. */
export function useTabIndicator(tab_key: string | undefined, unseen?: boolean): TabIndicator {
  const activity = useTabActivity(tab_key);
  const { t, locale } = useLocale();
  const unread = unseen ? t("tabs.unseen_output") : undefined;
  const label = (status: string) => [status, activity?.detail, unread].filter(Boolean).join(" · ");
  if (!activity) return { label: unread };

  if (activity.kind === "metric") {
    const name = activity.name || t("tabs.activity_program");
    const { metric, samples } = activity;
    const latest = samples[samples.length - 1];
    if (latest === undefined) return { label: unread };
    const series = samples.length === 1 ? [latest, latest] : samples;
    const points = series.map((value, index) =>
      `${1 + index * 14 / (series.length - 1)},${14 - value * 0.12}`).join(" ");
    return {
      label: label(t("tabs.activity_metric", { name, metric, percent: Math.round(latest * 10) / 10 })),
      metric: (
        <svg className="tab-metric" data-tab-activity={activity.kind} data-percent={latest} aria-hidden="true"
          viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5">
          <polyline points={points} strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
    };
  }

  const status = label(activeProgramLabel(activity, locale));
  if (activity.kind === "attention") {
    const { reason } = activity;
    return {
      label: status,
      marker: (
        <svg className="tab-marker tab-attention" data-tab-activity={activity.kind} data-reason={reason}
          aria-hidden="true" viewBox="0 0 12 12" width="12" height="12" fill="none" stroke="currentColor"
          strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
          <path d={attention_paths[reason]} />
          {unseen && <circle cx="10" cy="10" r="2" fill="var(--accent-strong)" stroke="none" />}
        </svg>
      ),
    };
  }

  const percent = activity.kind === "progress" ? activity.percent : null;
  return {
    label: status,
    marker: (
      <svg className="tab-marker tab-progress" data-tab-activity={activity.kind} data-percent={percent ?? undefined}
        aria-hidden="true" viewBox="0 0 12 12" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.75">
        <circle cx="6" cy="6" r="5" opacity="0.3" />
        {percent !== 0 && <circle cx="6" cy="6" r="5" transform="rotate(-90 6 6)" pathLength="100"
          strokeLinecap="round" strokeDasharray={`${percent ?? 28} 100`} />}
        {/* A sibling pane may have unread output while this pane is working. */}
        {unseen && <circle cx="6" cy="6" r="2" fill="currentColor" stroke="none" />}
      </svg>
    ),
  };
}
