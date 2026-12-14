import type { TaskRun } from "../../lib/types";
import { Icon, type IconName } from "../ui/Icon";

const icons = {
  starting: null,
  running: null,
  completed: "check",
  failed: "close",
  stopped: "stop",
  unknown: "minus",
} satisfies Record<TaskRun["state"], IconName | null>;

/** The neighboring task label already announces the state. */
export function TaskStateIcon({ state }: { state: TaskRun["state"] }) {
  const icon = icons[state];
  return <span className={`task-state-icon ${state}`} aria-hidden="true">
    {icon && <Icon name={icon} />}
  </span>;
}
