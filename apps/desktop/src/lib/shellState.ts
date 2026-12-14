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

export function shellActivity(state: ShellStateSummary | null | undefined): string | null {
  if (!state) return null;
  const command = state.prompt_phase === "running" && state.running_command?.trim();
  return command || (state.shell_type === "unknown" ? null : state.shell_type);
}

export function terminalPaneTitle(state: ShellStateSummary | null | undefined, locale: Locale = "en"): string {
  const activity = shellActivity(state) ?? translate(locale, "session.terminal");
  const directory = state ? displayWorkingDirectory(state) : null;
  return directory ? `${activity} · ${directory}` : activity;
}
