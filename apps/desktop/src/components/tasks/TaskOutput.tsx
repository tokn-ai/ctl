import { useEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useTaskLogs } from "../../features/tasks/useTaskLogs";
import type { ManagedTask } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";

export function TaskOutput({ task }: { task: ManagedTask }) {
  const { t } = useLocale();
  const logs = useTaskLogs(task);
  const [follow, setFollow] = useState(true);
  const [copyMessage, setCopyMessage] = useState<"copied" | "copy_unavailable" | null>(null);
  const output = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (follow && output.current) output.current.scrollTop = output.current.scrollHeight;
  }, [logs.lines, follow]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(logs.lines.map((line) => line.text).join(""));
      setCopyMessage("copied");
    } catch {
      setCopyMessage("copy_unavailable");
    }
  }

  return <>
    <div className="task-log-toolbar">
      <strong>{t("tasks.output")}</strong>
      <label>
        <input type="checkbox" checked={follow} onChange={(event) => setFollow(event.target.checked)} />
        {t("tasks.follow")}
      </label>
      <button type="button" onClick={() => void copy()} disabled={!logs.lines.length}>{t("tasks.copy")}</button>
      <button type="button" onClick={logs.clear} disabled={!logs.lines.length}>{t("tasks.clear_view")}</button>
      <span role="status">{copyMessage && t(`tasks.${copyMessage}`)}</span>
    </div>
    {logs.error && <InlineFeedback className="task-feedback" action={{ label: t("tasks.retry_logs"), on_click: logs.retry }}>
      {logs.error}
    </InlineFeedback>}
    <pre className="task-log-output" aria-label={t("tasks.output_label")} ref={output}>
      {logs.lines.length ? logs.lines.map((line, index) => <span className={line.stream} key={index}>{line.text}</span>)
        : <span className="task-output-empty">{t(task.active_run || task.last_run ? "tasks.wait_output" : "tasks.start_output_hint")}</span>}
    </pre>
    <footer className="task-log-footer">
      <span className="task-log-streams">stdout · <b>stderr</b></span>
      <span>{t("tasks.output_retention")}</span>
    </footer>
  </>;
}
