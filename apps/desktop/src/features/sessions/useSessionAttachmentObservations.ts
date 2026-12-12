import { useEffect, type Dispatch, type RefObject, type SetStateAction } from "react";
import type { AttachmentViewState, SessionSummary, ShellStateSummary } from "../../lib/types";
import { rememberShellState, type ShellStateCache } from "../shell/shellStateCache";
import { sameSession, sessionKey } from "../targets/targets";
import { syncSessionObservation, type SessionListRefreshGuard } from "./sessionListState";

type Update<T> = Dispatch<SetStateAction<T>>;

interface SessionCollection {
  ref: RefObject<SessionSummary[]>;
  set_sessions: Update<SessionSummary[]>;
  set_shell_states: Update<ShellStateCache>;
}

interface Options {
  active: AttachmentViewState;
  attachments: readonly AttachmentViewState[];
  sessions: SessionCollection;
  tabs: SessionCollection;
  refresh_guard: SessionListRefreshGuard;
}

function reportedStatus({ phase, error_code }: AttachmentViewState): SessionSummary["status"] | null {
  switch (phase) {
    case "attached": return "running";
    case "ended": return "exited";
    case "error": return error_code === "session_not_found" ? "missing" : "unreachable";
    default: return null;
  }
}

function applyStatus(
  sessions: SessionSummary[],
  observed: SessionSummary,
  status: SessionSummary["status"] | null,
  refresh_guard: SessionListRefreshGuard,
): SessionSummary[] {
  if (!status || !sessions.some((session) => sameSession(session, observed) && session.status !== status)) {
    return sessions;
  }
  // A refresh started before this observation cannot overwrite the newer status.
  refresh_guard.recordMutation();
  return sessions.map((session) => sameSession(session, observed) ? { ...session, status } : session);
}

function observeShellState(set: Update<ShellStateCache>, key: string, state: ShellStateSummary) {
  set((cache) => rememberShellState(cache, key, state, { replaceEqualRevision: true }));
}

function updateSessionRows(
  set: Update<SessionSummary[]>,
  ref: RefObject<SessionSummary[]>,
  update: (rows: SessionSummary[]) => SessionSummary[],
) {
  set((rows) => {
    const next = update(rows);
    ref.current = next;
    return next;
  });
}

/** Updates the workspace's remembered sessions and tabs from live attachment observations. */
export function useSessionAttachmentObservations({ active, attachments, sessions, tabs, refresh_guard }: Options) {
  const { ref: sessions_ref, set_sessions, set_shell_states } = sessions;
  const { ref: tabs_ref, set_sessions: set_tabs, set_shell_states: set_tab_shell_states } = tabs;
  const { session, shell_state, phase, error_code } = active;
  const attached_key = session ? sessionKey(session) : null;
  const size = session?.terminal_size;

  useEffect(() => {
    for (const state of attachments) {
      const observed = state.session;
      if (!observed || sameSession(observed, session) ||
        !tabs_ref.current.some((tab) => sameSession(tab, observed))) continue;
      const key = sessionKey(observed);
      if (state.shell_state) {
        observeShellState(set_tab_shell_states, key, state.shell_state);
        observeShellState(set_shell_states, key, state.shell_state);
      }
      const status = reportedStatus(state);
      const update = (rows: SessionSummary[]) =>
        applyStatus(syncSessionObservation(rows, key, observed), observed, status, refresh_guard);
      updateSessionRows(set_sessions, sessions_ref, update);
      updateSessionRows(set_tabs, tabs_ref, update);
    }
  }, [attachments, set_sessions, set_tabs, set_shell_states]);

  useEffect(() => {
    if (!session || attached_key === null || !shell_state ||
      !tabs_ref.current.some((tab) => sameSession(tab, session))) return;
    observeShellState(set_tab_shell_states, attached_key, shell_state);
    observeShellState(set_shell_states, attached_key, shell_state);
  }, [attached_key, shell_state]);

  // Session objects can be replaced without a new size or last-seen observation.
  useEffect(() => {
    if (!session || attached_key === null || !size) return;
    const update = (rows: SessionSummary[]) => syncSessionObservation(rows, attached_key, session);
    updateSessionRows(set_sessions, sessions_ref, update);
    updateSessionRows(set_tabs, tabs_ref, update);
  }, [attached_key, size?.columns, size?.rows, size?.pixel_width, size?.pixel_height,
    session?.last_seen_at_ms, session?.terminal_size_known]);

  useEffect(() => {
    if (!session) return;
    const status = reportedStatus(active);
    if (!status) return;
    const update = (rows: SessionSummary[]) => applyStatus(rows, session, status, refresh_guard);
    set_sessions(update);
    set_tabs(update);
  }, [phase, error_code, attached_key, set_sessions, set_tabs]);
}

export function sessionShellStatePresentation(
  active_tab_key: string | null,
  attachment: Pick<AttachmentViewState, "session" | "shell_state">,
  session_cache: ShellStateCache,
  tab_cache: ShellStateCache,
) {
  const { session, shell_state } = attachment;
  const attached_key = session ? sessionKey(session) : null;
  const active_shell_state = attached_key === active_tab_key && shell_state
    ? shell_state
    : active_tab_key ? tab_cache.get(active_tab_key) ?? session_cache.get(active_tab_key) ?? null : null;
  const displayed_sessions = new Map(session_cache);
  let displayed_tabs: ShellStateCache = new Map([...session_cache, ...tab_cache]);
  if (attached_key !== null && shell_state) {
    displayed_sessions.set(attached_key, shell_state);
    displayed_tabs = rememberShellState(displayed_tabs, attached_key, shell_state, { replaceEqualRevision: true });
  }
  return { attached_key, active_shell_state, displayed_sessions, displayed_tabs };
}
