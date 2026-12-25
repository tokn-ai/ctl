import { useLayoutEffect } from "react";
import type { AttachmentViewState, ConnectionPhase, SessionSummary, ShellStateSummary, TerminalSize } from "../../lib/types";
import { sessionKey } from "../targets/targets";

export interface PaneStatus extends Pick<AttachmentViewState, "phase" | "input_lease" | "history_gap" | "history_limited" | "history_loading"> {
  size: TerminalSize | null;
  // A retained screen can outlive its terminal without receiving an exit event.
  missing?: boolean;
}

export interface FocusedPane {
  session_key: string;
  view_id?: string;
  terminal_id?: string;
  // A selected pane without shell integration must not borrow a sibling's title.
  shell_state: ShellStateSummary | null;
  // The last folder can be reviewed, but never used for immediate creation.
  // null means the retained pane exited without reporting shell metadata.
  exited_shell?: ShellStateSummary | null;
  // Primary status already comes from the workspace attachment.
  secondary?: PaneStatus;
}

export type PaneReporter = (pane: FocusedPane | null) => void;

// Only the focused pane receives the reporter. Layout cleanup revokes its
// snapshot before another pane publishes, even when both remain mounted.
export function useFocusedPane(
  report: PaneReporter | undefined,
  session: SessionSummary | null,
  shell: ShellStateSummary | null | undefined,
  status: ConnectionPhase | PaneStatus,
) {
  const secondary = typeof status === "string" ? undefined : status;
  const phase = typeof status === "string" ? status : status.phase;
  const session_key = session && sessionKey(session);
  const view_id = session?.view_id;
  const terminal_id = session?.terminal_id;
  // Only display fields wake the workspace. Ignore changes to sequence and
  // revision when the visible shell information is unchanged.
  useLayoutEffect(() => {
    if (!report || !session_key) return;
    report({ session_key, view_id, terminal_id, secondary,
      shell_state: phase === "attached" ? shell ?? null : null,
      exited_shell: phase === "ended" ? shell ?? null : undefined,
    });
    return () => report(null);
  }, [report, session_key, view_id, terminal_id, shell?.shell_type, shell?.cwd, shell?.cwd_display,
    shell?.prompt_phase, shell?.running_command, shell?.foreground_process_name, shell?.tui_hint,
    phase, secondary?.input_lease.held,
    secondary?.input_lease.owned_by_client, secondary?.history_gap, secondary?.history_limited, secondary?.history_loading,
    secondary?.size?.columns, secondary?.size?.rows, secondary?.missing]);
}
