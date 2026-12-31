import type { DisplayText } from "../i18n/messages";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import type { AttachmentViewState, InputDecision, SessionSummary } from "../../lib/types";
import { sessionCache } from "../../lib/tauri";
import { localizedErrorText } from "../../lib/errors";
import { sessionKey, targetKey } from "../targets/targets";
import { sameSshEndpoint } from "../workspace/remoteRecovery";
import type { PaneUpdate } from "../terminal/TabActivityContext";
import type { XtermRenderer } from "../terminal/XtermRenderer";
import { useAttachment, type AttachmentActions, type ConnectOptions } from "./useAttachment";
import { isRetainedPane, tabCloseSource } from "./attachmentState";
import { useAttachmentNotifications } from "../notifications/useAttachmentNotifications";
import { requestSessionResizeControl, siblingConnectionPhase, subscribeLayoutOwners, toggleSessionResizeWithWindow } from "./componentActions";

interface Entry {
  session: SessionSummary;
  options: ConnectOptions;
  primary_generation: number;
  actions?: AttachmentActions;
  session_state?: AttachmentViewState;
  ready: Promise<void>;
  publish(): void;
}

function createEntry(session: SessionSummary, options: ConnectOptions): Entry {
  let publish!: () => void;
  const ready = new Promise<void>((resolve) => { publish = resolve; });
  return { session, options, primary_generation: 0, ready, publish };
}

// A retry can await detachment while the previous attachment still appears
// live. Invalidate pending pane transfers before starting that wait.
function reconnectEntry(entry: Entry | undefined, options?: Pick<ConnectOptions, "focus_on_connect">) {
  if (!entry?.actions) return Promise.resolve();
  entry.primary_generation++;
  return entry.actions.reconnect(options);
}

function SessionAttachment({ entry, renderer, onChange, on_live_output, follow_when_owned, selected }: {
  follow_when_owned?: boolean;
  selected: boolean;
  entry: Entry;
  renderer: XtermRenderer | null;
  onChange(): void;
  on_live_output?(session_key: string, update: PaneUpdate): void;
}) {
  const scoped = useMemo(() => renderer?.sessionRenderer(entry.session) ?? null, [renderer, entry]);
  const key = sessionKey(entry.session);
  const actions = useAttachment(scoped, true, on_live_output && ((update) => on_live_output(key, update)),
    follow_when_owned, selected ? "stream" : "state");
  useAttachmentNotifications(actions, {
    session_key: key,
    terminal_id: entry.options.terminal_id ?? null,
  });
  const actions_ref = useRef(actions);
  actions_ref.current = actions;
  entry.actions = actions;
  // Session chrome follows all attached panes, even while this tab is hidden.
  // The terminal itself still needs the primary's exit message and input state.
  const primary = actions.state;
  const sibling_phase = useSyncExternalStore(subscribeLayoutOwners, () =>
    primary.session && isRetainedPane(primary)
      ? siblingConnectionPhase(primary.session) : null);
  const session_state = useMemo<AttachmentViewState>(() => sibling_phase
    ? { ...primary, phase: sibling_phase, error_code: null, message: null, message_kind: null }
    : primary, [primary, sibling_phase]);
  entry.session_state = session_state;
  useEffect(onChange, [session_state, entry, onChange]);
  useEffect(() => {
    if (scoped) void actions_ref.current.connect(entry.session, entry.options).finally(entry.publish);
    return () => {
      entry.primary_generation++;
      entry.publish();
    };
  }, [entry, scoped]);
  return null;
}

/** Open tabs own streams. Selecting a tab only changes the visible renderer. */
export function useSessionAttachments(
  renderer: XtermRenderer | null, on_live_output?: (session_key: string, update: PaneUpdate) => void,
  followWhenOwned?: (session_key: string) => boolean,
): AttachmentActions & {
  controllers: ReactNode;
  /** Session summaries for the workspace. Pane operations use state. */
  session_state: AttachmentViewState;
  states: readonly AttachmentViewState[];
  storage_error: DisplayText | null;
  session_keys: ReadonlySet<string>;
  selected_session_key: string | null;
  selectExisting(key: string): boolean;
  restoreBackground(session: SessionSummary, options: ConnectOptions): Promise<void>;
  replacePrimary(session: SessionSummary, focus_on_connect?: boolean): Promise<void>;
  closeSession(session: SessionSummary): Promise<void>;
  retainSessions(keys: ReadonlySet<string>): void;
  disconnectHost(host_id: string, archive_reason?: string): Promise<void>;
  forgetRestartedSessions(keys: ReadonlySet<string>): void;
} {
  // The idle attachment supplies the placeholder state and never opens a stream.
  const idle = useAttachment(null, true);
  const entries = useRef(new Map<string, Entry>());
  const selected = useRef<string | null>(null);
  const archiving = useRef(new Set<string>());
  const [storage_error, setStorageError] = useState<DisplayText | null>(null);
  const [revision, refresh] = useState(0);
  const notify = useCallback(() => refresh((revision) => revision + 1), []);
  const renderer_ref = useRef(renderer);
  renderer_ref.current = renderer;

  useEffect(() => {
    const entry = entries.current.get(selected.current ?? "");
    if (entry) renderer?.selectSession({ ...entry.session, terminal_id: entry.options.terminal_id });
  }, [renderer]);

  const selectExisting = useCallback((key: string) => {
    const entry = entries.current.get(key);
    if (!entry?.actions?.state.session) return false;
    selected.current = key;
    renderer_ref.current?.selectSession({ ...entry.session, terminal_id: entry.options.terminal_id });
    notify();
    return true;
  }, [notify]);

  const openEntry = useCallback((session: SessionSummary, options: ConnectOptions) => {
    const entry = createEntry(session, options);
    entries.current.set(sessionKey(session), entry);
    notify();
    return entry.ready;
  }, [notify]);

  const restoreBackground = useCallback(async (session: SessionSummary, options: ConnectOptions) => {
    // A user-initiated open wins even if startup is still waiting on the host.
    const key = sessionKey(session);
    if (entries.current.has(key) || archiving.current.has(key)) return;
    await openEntry(session, { ...options, exact_session_id: true, focus_on_connect: false });
  }, [openEntry]);

  const connect = useCallback(async (session: SessionSummary, options: ConnectOptions = {}) => {
    const key = sessionKey(session);
    const focus_on_connect = options.focus_on_connect ?? true;
    setStorageError(null);
    selected.current = key;
    const entry = entries.current.get(key);
    renderer_ref.current?.selectSession({ ...(entry?.session ?? session), terminal_id: entry?.options.terminal_id ?? options.terminal_id });
    // The root DOM still belongs to the previous session during a new open.
    // Its focus handler would erase that session's selected split. The new
    // attachment handles focus once its terminal is ready.
    if (entry) {
      if (focus_on_connect) renderer_ref.current?.focus();
      notify();
      // Focus follows the latest request, even while waiting for the renderer.
      entry.options = { ...entry.options, focus_on_connect };
      await entry.ready;
      if (entries.current.get(key) !== entry || !entry.actions) return;
      const actions = entry.actions;
      const current = actions.state;
      if (!sameSshEndpoint(entry.session.target, session.target) || (options.terminal_id !== undefined && entry.options.terminal_id !== options.terminal_id) || current.phase === "idle") {
        entry.primary_generation++;
        entry.session = session;
        entry.options = { ...entry.options, ...options };
        notify();
        await actions.connect(session, entry.options);
      } else if (!isRetainedPane(current) && (current.phase === "disconnected" || current.phase === "error")) {
        notify();
        await reconnectEntry(entry, { focus_on_connect });
      } else {
        notify();
      }
      return;
    }
    await openEntry(session, options);
  }, [notify, openEntry]);

  const removeEntry = useCallback((key: string) => {
    const entry = entries.current.get(key);
    entries.current.delete(key);
    // A tab can close before its controller has mounted to settle ready.
    entry?.publish();
    if (selected.current === key) selected.current = null;
    return entry;
  }, []);

  const closeSession = useCallback(async (session: SessionSummary) => {
    const entry = removeEntry(sessionKey(session));
    notify();
    await entry?.actions?.detach();
    renderer_ref.current?.retainSessions(new Set(entries.current.keys()));
  }, [notify, removeEntry]);

  const closeAndArchive = useCallback(async (session: SessionSummary, reason: string, remove = false) => {
    try {
      const state = entries.current.get(sessionKey(session))?.session_state;
      const { target } = tabCloseSource(session, state ? [state] : []);
      await closeSession(session);
      await sessionCache({
        kind: "archive", host_key: targetKey(session.target), session_id: session.session_id, reason,
        target, ...(remove ? { mode: "finish" } : {}),
      });
    } catch (error) {
      setStorageError(localizedErrorText(error));
    }
  }, [closeSession]);

  const retainSessions = useCallback((keys: ReadonlySet<string>) => {
    for (const [key, entry] of entries.current) {
      if (!keys.has(key) && !archiving.current.has(key)) {
        archiving.current.add(key);
        void closeAndArchive(entry.session, "Tab closed")
          .finally(() => archiving.current.delete(key));
      }
    }
  }, [closeAndArchive]);

  const states = useMemo(() => [...entries.current.values()].flatMap((entry) => entry.session_state ? [entry.session_state] : []), [revision]);
  const session_keys = useMemo(() => new Set(entries.current.keys()), [revision]);
  const activeEntry = useCallback(() => entries.current.get(selected.current ?? ""), []);
  const entry = activeEntry();
  const actions = entry?.actions ?? idle;
  const primary_generation = entry?.primary_generation;
  const source = actions.state;

  // Capture the tab and stream before the move. The moved terminal can report
  // its new session ID before the reply, while the tab still owns the old root.
  async function replacePrimary(session: SessionSummary, focus_on_connect = true) {
    const key = sessionKey(session);
    if (!entry?.actions || entries.current.get(key) !== entry || entry.primary_generation !== primary_generation ||
        !session.terminal_id || !source.session || !sameSshEndpoint(entry.session.target, session.target)) return;
    const current = entry.actions.state;
    if (current.phase !== source.phase || current.attachment_id !== source.attachment_id ||
        current.session?.terminal_id !== source.session.terminal_id ||
        (source.phase !== "attached" && !isRetainedPane(source))) return;

    entry.primary_generation++;
    entry.session = session;
    entry.options = {
      ...entry.options, terminal_id: session.terminal_id, resize_with_window: true,
      focus_on_connect: focus_on_connect && selected.current === key,
    };
    notify();
    await entry.actions.connect(session, entry.options);
  }

  const input_action = actions.toggleInputLease;
  const toggleInputLease = useCallback(async (...args: [InputDecision?]) => {
    if (activeEntry()?.actions?.toggleInputLease === input_action) await input_action(...args);
  }, [activeEntry, input_action]);
  return {
    state: actions.state,
    session_state: entry?.session_state ?? actions.state,
    has_cached_content: actions.has_cached_content,
    connection_attempt: actions.connection_attempt,
    storage_error,
    states,
    session_keys,
    selected_session_key: selected.current,
    selectExisting,
    restoreBackground,
    replacePrimary,
    connect,
    reconnect: (options) => reconnectEntry(activeEntry(), options),
    reconnectOnInteraction: () => activeEntry()?.actions?.reconnectOnInteraction() ?? Promise.resolve(),
    cancelPendingConnection: (session) => {
      const entry = entries.current.get(sessionKey(session));
      entry?.actions?.cancelPendingConnection(session);
    },
    detach: async () => {
      // Leaving the terminal view does not close any open session.
      selected.current = null;
      notify();
    },
    resetAfterDaemonRestart: () => {
      for (const [key, entry] of entries.current) {
        if (entry.session.target.kind !== "local") continue;
        removeEntry(key)?.actions?.resetAfterDaemonRestart();
      }
      notify();
    },
    forgetRestartedSessions: (keys) => {
      for (const key of keys) {
        removeEntry(key)?.actions?.resetAfterDaemonRestart();
      }
      notify();
    },
    handleInput: (...args) => activeEntry()?.actions?.handleInput(...args),
    toggleInputLease,
    toggleResizeWithWindow: () => {
      const current = activeEntry()?.actions?.state;
      return current?.session ? toggleSessionResizeWithWindow(current.session, current.attachment_id ?? undefined) : Promise.resolve();
    },
    requestResizeControl: (acquire) => {
      const current = activeEntry()?.actions?.state;
      return current?.session ? requestSessionResizeControl(current.session, acquire, current.attachment_id ?? undefined) : Promise.resolve();
    },
    closeSession,
    retainSessions,
    disconnectHost: async (host_id, archive_reason) => {
      await Promise.all([...entries.current.values()]
        .filter((entry) => entry.session.target.kind === "ssh" && entry.session.target.host_id === host_id)
        .map(({ session }) => archive_reason ? closeAndArchive(session, archive_reason, true) : closeSession(session)));
    },
    controllers: [...entries.current].map(([key, entry]) =>
      <SessionAttachment key={key} entry={entry} renderer={renderer} onChange={notify} on_live_output={on_live_output}
        selected={selected.current === key} follow_when_owned={followWhenOwned?.(key)} />),
  };
}
