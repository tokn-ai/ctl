import { displayWorkingDirectory } from "../../lib/shellState";
import { searchTerms } from "../../lib/searchTerms";
import type { ConnectionTarget, SessionSummary, ShellStateSummary } from "../../lib/types";
import { isWindowsClient, sameTarget, sessionKey, targetKey } from "../targets/targets";
import type { Locale } from "../i18n/messages";
import { sessionHasEnded } from "./sessionObservation";

export interface ShellFolderSources {
  sessions: readonly SessionSummary[];
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  active_key?: string | null;
  /** The active tab can be saved or disconnected. Only a live pane supplies this. */
  current_folder?: { target: ConnectionTarget; cwd: string } | null;
  recent_keys?: readonly string[];
  managed_ids?: ReadonlySet<string>;
}

interface ShellFolder {
  cwd: string;
  display: string;
  sessions: string[];
}

export function directoryDraftKey(target: ConnectionTarget) {
  return JSON.stringify([targetKey(target), target.kind === "ssh" ? target.remote_info?.remote_id : null]);
}

/** On Windows, only the WSL profile reports Linux folders on the mixed Local host.
 * The separate Local WSL host already launches every shell inside the distribution. */
export function isLocalWslFolder(target: ConnectionTarget, cwd: string) {
  return target.kind === "local" && isWindowsClient() && cwd.startsWith("/") && !cwd.startsWith("//");
}

export function sameShellHost(left: ConnectionTarget, right: ConnectionTarget) {
  if (!sameTarget(left, right)) return false;
  if (left.kind !== "ssh" || right.kind !== "ssh") return left.kind === right.kind;
  return !left.remote_info || !right.remote_info || left.remote_info.remote_id === right.remote_info.remote_id;
}

/** A final path can still be copied or reviewed after exit. */
export function sessionFolder(session: SessionSummary, shell: ShellStateSummary | null | undefined,
  managed_ids?: ReadonlySet<string>) {
  if (session.target.kind === "local" && managed_ids?.has(session.session_id)) return null;
  if (!shell?.cwd?.trim() || /[\r\n\0]/.test(shell.cwd)) return null;
  return { cwd: shell.cwd, display: displayWorkingDirectory(shell) || shell.cwd };
}

/** Use the workspace snapshot only. Host selection must not trigger a directory listing. */
export function shellFolders(target: ConnectionTarget, source?: ShellFolderSources): ShellFolder[] {
  if (!source) return [];
  const { sessions, shell_states, active_key, recent_keys = [], managed_ids } = source;
  const rank = new Map(recent_keys.map((key, i) => [key, i]));
  if (active_key) rank.set(active_key, -1);
  const candidates = sessions.flatMap((session) => {
    if (sessionHasEnded(session) || !sameShellHost(target, session.target)) return [];
    const key = sessionKey(session);
    const folder = sessionFolder(session, shell_states.get(key), managed_ids);
    if (!folder) return [];
    return [{
      name: session.name, ...folder,
      rank: rank.get(key) ?? recent_keys.length, seen: session.last_seen_at_ms ?? 0,
    }];
  });
  candidates.sort((a, b) => a.rank - b.rank || b.seen - a.seen);
  const by_path = new Map<string, ShellFolder>();
  const labels = new Set<string>();
  const ambiguous = new Set<string>();
  for (const { name, cwd, display } of candidates) {
    const folder = by_path.get(cwd);
    if (folder) {
      folder.sessions.push(name);
      continue;
    }
    if (labels.has(display)) ambiguous.add(display);
    labels.add(display);
    by_path.set(cwd, { cwd, display, sessions: [name] });
  }
  return [...by_path.values()].map((item) => ambiguous.has(item.display) ? { ...item, display: item.cwd } : item);
}

export function matchingFolders(folders: readonly ShellFolder[], query: string, locale: Locale) {
  const matches = searchTerms(query, locale);
  return folders.flatMap(({ cwd, display, sessions }) => {
    // A second session in the same folder may be the one that matched.
    const name = matches ? sessions.find((session) => matches(display, cwd, session)) : sessions[0];
    if (name === undefined) return [];
    const path = matches && !matches(display, name) ? cwd : display;
    return [{ cwd, path, name, count: sessions.length }];
  });
}
