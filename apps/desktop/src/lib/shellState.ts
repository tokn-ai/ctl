import { translate, type Locale } from "../features/i18n/messages";
import type { ShellStateSummary } from "./types";

/**
 * Returns target-derived presentation text without changing the raw path used
 * for daemon operations. Older daemons omit `cwd_display`, so their raw value
 * remains the compatibility fallback.
 */
export function displayWorkingDirectory(
  shellState: Pick<ShellStateSummary, "cwd" | "cwd_display">,
): string | null {
  return shellState.cwd_display ?? shellState.cwd;
}

/** Folder metadata alone says nothing about the current prompt or command. */
export function folderState(cwd: string | null, cwd_display: string | null = null): ShellStateSummary {
  return {
    shell_type: "unknown",
    cwd,
    cwd_display,
    running_command: null,
    prompt_phase: "unknown",
    tui_hint: "unknown",
    revision: "0",
    observed_sequence: "0",
  };
}

/** Only offer a current summary, preserving the exact text for copying. */
export function runningCommand(state: ShellStateSummary | null | undefined): string | null {
  return state?.prompt_phase === "running" && state.running_command?.trim() ? state.running_command : null;
}

/** A verified foreground child can be visible even without a shell hook or input lease. */
export function runningActivity(state: ShellStateSummary | null | undefined): string | null {
  return runningCommand(state)?.trim() || state?.foreground_process_name?.trim() || null;
}

export function shellActivity(state: ShellStateSummary | null | undefined): string | null {
  return runningActivity(state) ?? (state && state.shell_type !== "unknown" ? state.shell_type : null);
}

export function terminalPaneTitle(state: ShellStateSummary | null | undefined, locale: Locale = "en"): string {
  const activity = shellActivity(state) ?? translate(locale, "session.terminal");
  const directory = state ? displayWorkingDirectory(state) : null;
  return directory ? `${activity} · ${directory}` : activity;
}
