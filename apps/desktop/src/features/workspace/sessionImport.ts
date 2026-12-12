import type { SessionListResponse, SessionSummary, ShellStateSummary } from "../../lib/types";
import { hasNewerRevision } from "../shell/shellStateCache";
import { sessionHasEnded } from "../sessions/sessionObservation";
import { sessionKey } from "../targets/targets";
import type { WorkspaceView } from "./workspaceModel";

export interface SessionImport {
  session: SessionSummary;
  shell_state: ShellStateSummary | null;
}

export function availableImports(discovery: SessionListResponse, known: readonly SessionSummary[]): SessionImport[] {
  const seen = new Set(known.map(sessionKey));
  const available: SessionImport[] = [];
  for (const session of discovery.sessions) {
    if (sessionHasEnded(session)) continue;
    const key = sessionKey(session);
    if (seen.has(key)) continue;
    seen.add(key);
    available.push({ session, shell_state: discovery.shell_states[session.session_id] ?? null });
  }
  return available;
}

/** Commit the list and its shell snapshots together, without opening tabs. */
export function addWorkspaceSessions(view: WorkspaceView, entries: readonly SessionImport[]): WorkspaceView {
  const seen = new Set(view.sessions.map(sessionKey));
  const added: SessionSummary[] = [];
  const shell_states = new Map(view.shell_states);
  for (const { session, shell_state } of entries) {
    const key = sessionKey(session);
    // A refresh or another import may have remembered it since discovery.
    if (seen.has(key)) continue;
    seen.add(key);
    added.push(session);
    const current = shell_states.get(key);
    if (shell_state && (!current || hasNewerRevision(shell_state, current))) {
      shell_states.set(key, shell_state);
    }
  }
  if (!added.length) return view;
  return { ...view, sessions: [...added, ...view.sessions], shell_states };
}
