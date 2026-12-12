import { useLayoutEffect } from "react";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { SessionSummary, ShellStateSummary } from "../../lib/types";
import { sessionKey } from "../targets/targets";

export interface FocusedDirectory {
  session_key: string;
  view_id?: string;
  terminal_id?: string;
  cwd: string;
  display: string;
}

export type DirectoryReporter = (directory: FocusedDirectory | null) => void;

// Only the focused pane receives the reporter. Layout cleanup revokes its
// folder before another pane publishes, even when both remain mounted.
export function useFocusedDirectory(
  report: DirectoryReporter | undefined,
  session: SessionSummary | null,
  shell: ShellStateSummary | null | undefined,
) {
  const session_key = session && sessionKey(session);
  const view_id = session?.view_id;
  const terminal_id = session?.terminal_id;
  const cwd = shell?.cwd;
  const display = shell && displayWorkingDirectory(shell);
  useLayoutEffect(() => {
    if (!report) return;
    if (!session_key || !cwd) {
      report(null);
      return;
    }
    report({ session_key, view_id, terminal_id, cwd, display: display || cwd });
    return () => report(null);
  }, [report, session_key, view_id, terminal_id, cwd, display]);
}
