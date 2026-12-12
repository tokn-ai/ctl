import { useEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import type { StatusGroups } from "./statusItems";
import "./SessionDetails.css";

interface Props {
  host: string;
  name?: string;
  groups: StatusGroups;
}

type Field = StatusGroups["fields"][number];
type CopyResult = "status.copied" | "status.copy_failed" | "session.clipboard_unavailable";

export function SessionDetails({ host, name, groups }: Props) {
  const { t } = useLocale();
  const { activity, fields, rows, alerts } = groups;
  const [feedback, setFeedback] = useState<{ field: Field; result: CopyResult } | null>(null);
  const request = useRef(0);
  useEffect(() => {
    if (!feedback) return;
    const timer = window.setTimeout(() => setFeedback(null), 2500);
    return () => window.clearTimeout(timer);
  }, [feedback]);

  async function copy(field: Field) {
    if (!field.raw) return;
    const generation = ++request.current;
    setFeedback(null);
    let result: CopyResult = "session.clipboard_unavailable";
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(field.raw);
        result = "status.copied";
      }
    } catch {
      result = "status.copy_failed";
    }
    if (request.current === generation) setFeedback({ field, result });
  }

  if (!activity && !alerts.length && !fields.length && !rows.length) {
    return <span>{t("status.no_active_session")}</span>;
  }

  return (
    <section className="status-session-details">
      <header>
        <Icon name="terminal" size={16} />
        <strong title={name || host}>{name || host}</strong>
        {name && name !== host && <span className="status-session-details-host" title={host}>{host}</span>}
        {activity && <span className={`status-session-details-activity status-tone-${activity.tone}`}
          title={activity.title} aria-description={activity.title}>{activity.label}</span>}
      </header>
      {alerts.map((alert) => <p key={alert.key} className={`status-tone-${alert.tone}`}>{alert.title}</p>)}
      {fields.length > 0 && <dl className="status-detail-fields">
        {fields.map((field) => {
          const current = feedback?.field.name === field.name && feedback.field.raw === field.raw ? feedback.result : null;
          return (
            <div key={field.name}>
              <dt>
                {field.name}
                {current && <span role="status" className={current === "status.copied" ? "copied" : "status-tone-warning"}>
                  {t(current)}
                </span>}
              </dt>
              <dd>
                <code dir="ltr">{field.value}</code>
                {field.raw && <button type="button" title={field.copy_label} aria-label={field.copy_label}
                  onClick={(event) => {
                    event.currentTarget.focus({ preventScroll: true });
                    void copy(field);
                  }}>
                  <Icon name={current === "status.copied" ? "check" : "copy"} size={15} />
                </button>}
              </dd>
            </div>
          );
        })}
      </dl>}
      {rows.length > 0 && <dl className="status-detail-rows">
        {rows.map((row) => <div key={row.key} title={row.title}>
          <dt>{t(`status.row_${row.key}`)}</dt>
          <dd className={`status-tone-${row.tone}`} aria-description={row.title}>{row.label}</dd>
        </div>)}
      </dl>}
    </section>
  );
}
