import { useEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { useTaskLogs } from "../../features/tasks/useTaskLogs";
import type { ManagedTask } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";

export function TaskOutput({ task }: { task: ManagedTask }) {
  const [follow, setFollow] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const run = task.active_run ?? task.last_run;
  // Follow is a viewing preference. The buffer and clipboard feedback belong
  // to a single subscription, including when a failed stream is retried.
  return <TaskRunOutput key={JSON.stringify([task.task_id, run?.run_id, attempt])}
    task={task} follow={follow} on_follow={setFollow} on_retry={() => setAttempt((value) => value + 1)} />;
}

function TaskRunOutput({ task, follow, on_follow, on_retry }: {
  task: ManagedTask;
  follow: boolean;
  on_follow(value: boolean): void;
  on_retry(): void;
}) {
  const { t } = useLocale();
  const logs = useTaskLogs(task);
  const [copyMessage, setCopyMessage] = useState<"copied" | "copy_unavailable" | null>(null);
  const copyRequest = useRef(0);
  const output = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (follow && output.current) output.current.scrollTop = output.current.scrollHeight;
  }, [logs.lines, follow]);

  useEffect(() => {
    if (!copyMessage) return;
    const timer = window.setTimeout(() => setCopyMessage(null), 3000);
    return () => window.clearTimeout(timer);
  }, [copyMessage]);

  async function copy() {
    const request = ++copyRequest.current;
    setCopyMessage(null);
    try {
      await navigator.clipboard.writeText(logs.lines.map((line) => line.text).join(""));
      if (request === copyRequest.current) setCopyMessage("copied");
    } catch {
      if (request === copyRequest.current) setCopyMessage("copy_unavailable");
    }
  }

  function clear() {
    copyRequest.current++;
    setCopyMessage(null);
    logs.clear();
  }

  function emptyMessage() {
    if (logs.error) return null;
    if (logs.cleared) return t("tasks.view_cleared");
    if (logs.finished) return t("tasks.no_output");
    if (task.active_run) return t("tasks.wait_output");
    return t(task.last_run ? "tasks.loading_output" : "tasks.start_output_hint");
  }

  return <>
    <div className="task-log-toolbar">
      <strong>{t("tasks.output")}</strong>
      <span role="status">{copyMessage && t(`tasks.${copyMessage}`)}</span>
      <label>
        <input type="checkbox" checked={follow} onChange={(event) => on_follow(event.target.checked)} />
        {t("tasks.follow")}
      </label>
      <button type="button" onClick={() => void copy()} disabled={!logs.lines.length}>{t("tasks.copy")}</button>
      <button type="button" onClick={clear} disabled={!logs.lines.length}>{t("tasks.clear_view")}</button>
    </div>
    {logs.error && <InlineFeedback className="task-feedback" action={{ label: t("tasks.retry_logs"), on_click: on_retry }}>
      {logs.error}
    </InlineFeedback>}
    <pre className="task-log-output" aria-label={t("tasks.output_label")} ref={output}>
      {logs.lines.length ? logs.lines.map((line, index) => <span className={line.stream} key={index}>{line.text}</span>)
        : <span className="task-output-empty" role="status">{emptyMessage()}</span>}
    </pre>
    <footer className="task-log-footer">
      <span className="task-log-streams">stdout · <b>stderr</b></span>
      <span>{t("tasks.output_retention")}</span>
    </footer>
  </>;
}
