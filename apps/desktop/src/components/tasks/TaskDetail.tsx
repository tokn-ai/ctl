import { useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { formatCommandLine } from "../../features/tasks/commandLine";
import { sameDefinition, taskState } from "../../features/tasks/taskModel";
import type { TaskWorkspace } from "../../features/tasks/useTaskWorkspace";
import type { ManagedTask, SavedTaskDefinition } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { returnOnEscape } from "../ui/controlFocus";
import { TaskOutput } from "./TaskOutput";

interface Props {
  model: TaskWorkspace;
  saved?: SavedTaskDefinition;
}

function UnavailableTask({ model, saved }: Props) {
  const { t } = useLocale();
  const active = model.active?.kind === "task" ? model.active : undefined;
  const title = active && active.host_id !== "local" ? "tasks.remote_unavailable"
    : model.connection_error ? "tasks.status_unavailable" : "tasks.no_longer_registered";
  return <div className="task-empty">
    <span className="task-eyebrow">{t("tasks.managed_task_eyebrow")}</span>
    <h1>{t(title)}</h1>
    <p>{t("tasks.reference_preserved")}</p>
    {active?.host_id === "local" && <>
      <button type="button" onClick={() => void model.refresh()}>{t("tasks.retry")}</button>
      {saved && <button type="button" onClick={() => void model.recreate(active.task_id)}>
        {t("tasks.recreate_from_definition")}
      </button>}
    </>}
  </div>;
}

function TaskRunInfo({ model, task }: { model: TaskWorkspace; task: ManagedTask }) {
  const { t, locale } = useLocale();
  const [confirming, setConfirming] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const run = task.active_run ?? task.last_run;
  const time = run ? t("tasks.run_time", {
    active: String(!!task.active_run), time: new Date(run.started_at_ms).toLocaleString(locale),
    ended: String(run.ended_at_ms !== null), code: run.exit_code ?? t("tasks.unknown_exit"),
  }) : t("tasks.no_runs");

  function cancel() {
    setConfirming(false);
    trigger.current?.focus({ preventScroll: true });
  }

  return <>
    <div className="task-run-meta">
      <span>{time}</span>
      <div className="task-detail-actions">
        <button type="button" onClick={() => void model.saveAsDefinition(task)}>{t("tasks.save_as_definition")}</button>
        {!task.active_run && <button type="button" ref={trigger} disabled={model.busy}
          aria-expanded={confirming} onClick={() => setConfirming(!confirming)}>
          {t("tasks.remove_task")}
        </button>}
      </div>
    </div>
    {confirming && <div className="task-confirm" role="dialog" aria-label={t("tasks.remove_task_dialog")}
      onKeyDown={(event) => returnOnEscape(event, cancel)}>
      <p>{t("tasks.remove_confirm", { name: task.definition.name })}</p>
      <button type="button" autoFocus onClick={cancel}>{t("tasks.cancel")}</button>
      <button type="button" disabled={model.busy} onClick={() => void model.action(task, "remove_task")}>
        {t("tasks.remove_task_dialog")}
      </button>
    </div>}
  </>;
}

export function TaskDetail({ model, saved }: Props) {
  const { t } = useLocale();
  const task = model.activeTask;
  if (!task) return <UnavailableTask model={model} saved={saved} />;

  const { definition, active_run, last_run } = task;
  const interactive = definition.execution_mode === "interactive";
  const changed = saved && !sameDefinition(saved.definition, definition);
  const state = taskState(task);
  return <section className={`task-detail${interactive ? " interactive" : ""}`}>
    <header className="task-detail-header">
      <div>
        <span className="task-eyebrow">{t("tasks.mode_eyebrow", { mode: definition.execution_mode })}</span>
        <h1><bdi>{definition.name}</bdi><span className={`task-badge ${state}`}>{t(`tasks.state_${state}`)}</span></h1>
      </div>
      <div className="task-detail-actions">
        {active_run ? <>
          <button type="button" disabled={model.busy} onClick={() => void model.action(task, "stop_task")}>
            {t("tasks.stop")}
          </button>
          <button type="button" disabled={model.busy} onClick={() => void model.action(task, "restart_task")}>
            {t(changed ? "tasks.restart_registered" : "tasks.restart")}
          </button>
        </> : <button type="button" className="task-primary" disabled={model.busy}
          onClick={() => void model.action(task, "start_task")}>
          {t(changed ? "tasks.start_registered" : "tasks.start")}
        </button>}
      </div>
    </header>
    <div className="task-command">
      <code>{formatCommandLine(definition.program, definition.arguments)}</code>
      <span>{definition.working_directory ?? t("tasks.default_directory")}</span>
    </div>
    {model.active_definition_error && <InlineFeedback className="task-feedback"
      action={{ label: t("tasks.retry_definition"), on_click: () => void model.refreshActiveDefinition() }}>
      {t("tasks.definition_refresh_error", { error: model.active_definition_error })}
    </InlineFeedback>}
    {model.terminal_error && <InlineFeedback className="task-feedback"
      action={{ label: t("tasks.retry_terminal"), on_click: model.retry_terminal }}>
      {model.terminal_error}
    </InlineFeedback>}
    {saved && changed && <div className="task-change-notice">
      {t("tasks.definition_changed")}
      <button type="button" disabled={!!active_run || model.busy} title={active_run ? t("tasks.stop_before_apply") : undefined}
        onClick={() => void model.apply(task, saved)}>{t("tasks.apply_definition")}</button>
    </div>}
    {/* A removal confirmation belongs only to the idle run the user saw. */}
    <TaskRunInfo key={JSON.stringify([task.task_id, active_run?.run_id, last_run?.run_id])} model={model} task={task} />
    {interactive
      ? active_run
        ? <p className="task-terminal-caption">{t("tasks.terminal_connected")}</p>
        : <p className="task-output-empty">{t("tasks.start_terminal_hint")}</p>
      : <TaskOutput task={task} />}
  </section>;
}
