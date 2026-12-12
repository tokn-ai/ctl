import { useLayoutEffect } from "react";
import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { sessionKey } from "../targets/targets";

export interface FocusedPane {
  session_key: string;
  view_id?: string;
  terminal_id?: string;
  // A selected pane without shell integration must not borrow a sibling's title.
  shell_state: ShellStateSummary | null;
}

export type PaneReporter = (pane: FocusedPane | null) => void;

// Only the focused pane receives the reporter. Layout cleanup revokes its
// snapshot before another pane publishes, even when both remain mounted.
export function useFocusedPane(
  report: PaneReporter | undefined,
  session: SessionSummary | null,
  shell: ShellStateSummary | null | undefined,
) {
  const session_key = session && sessionKey(session);
  const view_id = session?.view_id;
  const terminal_id = session?.terminal_id;
  // Only display fields wake the workspace. Ignore changes to sequence and
  // revision when the visible shell information is unchanged.
  useLayoutEffect(() => {
    if (!report || !session_key) return;
    report({ session_key, view_id, terminal_id, shell_state: shell ?? null });
    return () => report(null);
  }, [report, session_key, view_id, terminal_id, shell?.shell_type, shell?.cwd, shell?.cwd_display,
    shell?.prompt_phase, shell?.running_command, shell?.tui_hint]);
}
