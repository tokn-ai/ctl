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
