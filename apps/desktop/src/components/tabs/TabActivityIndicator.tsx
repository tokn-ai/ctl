import type { ReactElement } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useTabActivity } from "../../features/terminal/TabActivityContext";
import "./TabActivityIndicator.css";

interface TabIndicator {
  label?: string;
  cpu?: ReactElement;
  marker?: ReactElement;
}

const attention_paths = {
  question: "M3.4 3.7a2.6 2.5 0 1 1 4 2.1Q6 6.6 6 7.4M6 10.5v.01",
  approval: "M6 1 10 2.6V5Q10 8.5 6 11 2 8.5 2 5V2.6Z",
  other: "M6 1.5V7M6 10.5v.01",
};

/** Subscribe at the row or tab so a CPU sample doesn't rerender the whole list. */
export function useTabIndicator(tab_key: string | undefined, unseen?: boolean): TabIndicator {
  const activity = useTabActivity(tab_key);
  const { t } = useLocale();
  const unread = unseen ? t("tabs.unseen_output") : undefined;
  const label = (status: string) => unread ? `${status} · ${unread}` : status;
  if (!activity) return { label: unread };

  if (activity.kind === "htop") {
    const { samples } = activity;
    const latest = samples[samples.length - 1];
    if (latest === undefined) return { label: unread };
    const series = samples.length === 1 ? [latest, latest] : samples;
    const points = series.map((value, index) =>
      `${1 + index * 14 / (series.length - 1)},${14 - value * 0.12}`).join(" ");
    return {
      label: label(t("tabs.htop_cpu", { percent: Math.round(latest * 10) / 10 })),
      cpu: (
        <svg className="tab-cpu" data-tab-activity="htop" data-percent={latest} aria-hidden="true"
          viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5">
          <polyline points={points} strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
    };
  }

  if (activity.kind === "attention") {
    const { reason } = activity;
    return {
      label: label(t(`tabs.codex_attention_${reason}`)),
      marker: (
        <svg className="tab-marker tab-attention" data-tab-activity="attention" data-reason={reason}
          aria-hidden="true" viewBox="0 0 12 12" width="12" height="12" fill="none" stroke="currentColor"
          strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
          <path d={attention_paths[reason]} />
          {unseen && <circle cx="10" cy="10" r="2" fill="var(--accent-strong)" stroke="none" />}
        </svg>
      ),
    };
  }

  const percent = activity.kind === "cargo" ? activity.percent : null;
  return {
    label: label(activity.kind === "codex" ? t("tabs.codex_working")
      : percent === null ? t("tabs.cargo_building") : t("tabs.cargo_progress", { percent })),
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
