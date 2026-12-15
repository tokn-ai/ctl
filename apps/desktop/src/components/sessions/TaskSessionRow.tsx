import type { RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { ManagedTask } from "../../lib/types";
import type { MenuAction } from "../ui/ActionMenu";
import { TaskStateIcon } from "../tasks/TaskStateIcon";
import { SearchLabel } from "../ui/SearchLabel";
import { SessionTabMarkers, type SessionTabProps } from "./SessionTabMarkers";
import { useActionMenu } from "../ui/useActionMenu";
import { SidebarMenu } from "./SidebarMenu";
import { useSessionRowFocus } from "./useSessionRowFocus";
import { closeOnMiddleClick } from "../tabs/closeOnMiddleClick";
import { useTabIndicator } from "../tabs/TabActivityIndicator";

interface Props extends SessionTabProps {
  task: ManagedTask;
  name_offset?: number;
  tab_key: string;
  compact: boolean;
  closing: boolean;
  selected: boolean;
  unseen?: boolean;
  query: string;
  active_row: RefObject<HTMLDivElement | null>;
  on_select?(task: ManagedTask): void;
  on_close_tab?(key: string): void;
  on_stop?(task: ManagedTask): void;
}

export function TaskSessionRow({
  task, name_offset, tab_key, tab_open, close_shortcut, pin_status, pin_action, compact, closing, selected, unseen, query, active_row,
  on_select, on_close_tab, on_stop,
}: Props) {
  const { t } = useLocale();
  const row_button = useSessionRowFocus();
  // The initial menu selection must be a tab action, never Stop task.
  const menu = useActionMenu(tab_open ? !on_close_tab && !pin_action : !on_select);
  const { label: output_hint, progress } = useTabIndicator(tab_open && !closing ? tab_key : undefined, unseen);
  const run = task.active_run;
  if (!run) return null;
  const { name } = task.definition;
  const status = t(`tasks.state_${run.state}`);
  const task_status = t("sidebar.task_status", { status });
  const tab_status = closing ? t("sidebar.closing_tab") : tab_open ? t("sidebar.tab_open") : undefined;
  const close_hint = tab_open && on_close_tab ? t("sidebar.middle_click_close") : undefined;

  function actions(): MenuAction[] {
    return [
      tab_open ? {
        icon: "close", title: t("shell.close_tab"), shortcut: close_shortcut, detail: t("tabs.close_task_detail"),
        disabled: !on_close_tab, run: () => on_close_tab?.(tab_key),
      } : {
        icon: "tasks", title: t("sidebar.open_tab"), run: () => on_select?.(task),
      },
      ...(pin_action ? [pin_action] : []),
      {
        icon: "stop", title: t("shell.stop_task"), detail: t("sidebar.stop_task_hint"),
        danger: true, disabled: !on_stop, run: () => on_stop?.(task),
      },
    ];
  }

  return (
    <div
      className={`session-row task-session-row ${selected ? "active" : ""}`}
      data-rename-key=""
      data-close-tab-key={tab_open && on_close_tab ? tab_key : ""}
      data-compact={compact ? "task" : undefined}
      data-tab-open={tab_open || undefined}
      data-unseen-output={unseen || undefined}
      ref={selected ? active_row : undefined}
    >
      <button
        {...menu.context_actions}
        {...closeOnMiddleClick(tab_open && on_close_tab ? () => on_close_tab(tab_key) : undefined)}
        ref={row_button}
        className="session-select"
        data-search-key={tab_key}
        type="button"
        onClick={() => { menu.dismiss(); on_select?.(task); }}
        aria-keyshortcuts={closing ? undefined : "Shift+F10"}
        aria-disabled={closing || undefined}
        aria-busy={closing || undefined}
        aria-current={selected ? "true" : undefined}
        aria-label={t("sidebar.interactive_task", { name })}
        aria-description={[status, tab_status, pin_status, output_hint].filter(Boolean).join(" · ")}
        title={[name, task_status, output_hint, tab_status, pin_status, close_hint].filter(Boolean).join("\n")}
      >
        <TaskStateIcon state={run.state} />
        <span className="session-copy">
          <strong><SearchLabel text={name} offset={name_offset} query={query} /></strong>
          <small className="session-details">
            <span className="session-detail-label">{closing ? tab_status : compact ? status : task_status}</span>
          </small>
        </span>
        <SessionTabMarkers pinned={!!pin_status} unseen={unseen} progress={progress} />
      </button>
      <div className="session-actions">
        <SidebarMenu menu={menu} label={t("sidebar.task_actions", { name })} actions={actions} />
      </div>
    </div>
  );
}
