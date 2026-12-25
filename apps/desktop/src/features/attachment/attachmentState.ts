import { message, translate, type DisplayText, type LocalizedMessage, type Locale } from "../i18n/messages";
import type { AttachmentViewState, OpenAttachmentResponse, SessionSummary } from "../../lib/types";
import { canAutomaticallyRecoverAttachment } from "./attachmentRecovery";
import { sameSession } from "../targets/targets";

export type ConnectionIntent = "attach" | "reconnect";

/** Supplying a target asks the cache service to contact the daemon. A saved
 * SSH tab must close using its local history without starting a login. */
export function tabCloseSource(session: SessionSummary, states: readonly AttachmentViewState[]) {
  const live = states.find((state) => state.phase === "attached" && sameSession(state.session, session));
  return {
    was_attached: !!live,
    target: live?.session?.target ?? (session.target.kind === "local" ? session.target : undefined),
  };
}

export type AttachmentTransition =
  | { type: "begin"; intent: ConnectionIntent; session: SessionSummary; resume_from: string | null; resize_with_window: boolean; resize_control_desired?: boolean }
  | { type: "attached"; response: OpenAttachmentResponse; resize_with_window: boolean; layout_request_pending?: boolean; history_loading?: boolean }
  | { type: "failed"; code: string | null; message: DisplayText; resume_from: string | null }
  | { type: "closed"; reason: "connection_closed" | "detached" | "session_ended"; next_sequence: string | null }
  | { type: "ended"; exit_code: number | null }
  | { type: "retry_scheduled"; retry_at_ms: number }
  | { type: "retry_exhausted" }
  | { type: "reset" };

const EMPTY_LEASE = { held: false, owned_by_client: false };

function exitedShell(shell: AttachmentViewState["shell_state"]): AttachmentViewState["shell_state"] {
  return shell && {
    ...shell, running_command: null, foreground_process_name: null, prompt_phase: "unknown", tui_hint: "unknown",
  };
}

type PaneConnection = Pick<AttachmentViewState, "phase" | "error_code">;

function isMissingAttachment(state: PaneConnection) {
  return state.error_code === "session_not_found" && (state.phase === "error" || state.phase === "disconnected");
}

/** Selecting a retained screen restores focus without opening another stream. */
export function isRetainedPane(state: PaneConnection) {
  return state.phase === "ended" || isMissingAttachment(state);
}

// A primary terminal can disappear while another pane still owns a stream.
// Only the session summary knows whether the whole session is missing.
export function missingAttachmentMessage(
  primary: PaneConnection,
  session: Pick<AttachmentViewState, "error_code"> = primary,
) {
  if (!isMissingAttachment(primary)) return null;
  return session.error_code === "session_not_found" ? "shell.session_missing" : "pane.missing";
}

const RESIZE_CONTROL_HELD = "attachment.resize_held";
const RESIZE_CONTROL_AVAILABLE = "attachment.resize_available";

export function resizeControlNotice(held: boolean): LocalizedMessage {
  return message(held ? RESIZE_CONTROL_HELD : RESIZE_CONTROL_AVAILABLE);
}

/** Identify generated ownership notices without concealing other action errors. */
export function isResizeControlNotice(text: DisplayText | null): boolean {
  return text !== null && typeof text !== "string" && (text.id === RESIZE_CONTROL_HELD || text.id === RESIZE_CONTROL_AVAILABLE);
}

export function initialAttachmentState(): AttachmentViewState {
  return {
    phase: "idle", retry_at_ms: null, error_code: null, attachment_id: null, session: null,
    input_lease: EMPTY_LEASE, layout_lease: EMPTY_LEASE, shell_state: null,
    has_applied_content: false, reconnect_sequence: null, history_loading: false, history_gap: false,
    terminal_size_mismatch: false, resize_with_window: false, resize_control_desired: false, message: null,
  };
}

/**
 * Lifecycle authority. Only an open response proves attachment; only an ended
 * event proves process exit. Cursors select replay data, never connection intent.
 * Non-attached states retain observations but cannot claim live input leases.
 * Callers fence async events with the owning generation before transitioning.
 */
export function transitionAttachment(state: AttachmentViewState, event: AttachmentTransition): AttachmentViewState {
  const offline = { ...state, attachment_id: null, input_lease: EMPTY_LEASE, input_lease_request: undefined, layout_lease: EMPTY_LEASE, retry_at_ms: null };
  switch (event.type) {
    case "reset": return initialAttachmentState();
    case "begin": {
      const same_pane = sameSession(state.session, event.session) &&
        (!state.session?.terminal_id || !event.session.terminal_id || state.session.terminal_id === event.session.terminal_id);
      return {
        ...initialAttachmentState(),
        phase: event.intent === "reconnect" ? "reconnecting" : "connecting",
        history_loading: true,
        history_gap: same_pane && state.history_gap,
        history_limited: same_pane && state.history_limited,
        session: event.session,
        has_applied_content: event.resume_from !== null,
        reconnect_sequence: event.resume_from,
        resize_with_window: event.resize_with_window,
        resize_control_desired: event.resize_control_desired ?? event.resize_with_window,
      };
    }
    case "attached": {
      if (state.phase !== "connecting" && state.phase !== "reconnecting") return state;
      const response = event.response;
      const resizing = event.resize_with_window && (response.layout_lease.owned_by_client || event.layout_request_pending === true);
      return {
        ...state, phase: "attached", retry_at_ms: null, error_code: null,
        attachment_id: response.attachment_id, session: response.session,
        input_lease: response.input_lease, layout_lease: response.layout_lease,
        terminal_size_mismatch: response.terminal_size_mismatch,
        // The response gap can describe raw replay replaced by a checkpoint.
        // Checkpoint/history events decide whether readable history is missing.
        history_loading: event.history_loading ?? false,
        reconnect_sequence: null, resize_with_window: resizing,
        message_kind: state.resize_control_desired && !response.layout_lease.owned_by_client && !event.layout_request_pending ? "layout" : null,
        message: state.resize_control_desired && !response.layout_lease.owned_by_client && !event.layout_request_pending
          ? resizeControlNotice(response.layout_lease.held)
          : null,
      };
    }
    case "ended":
      if (state.phase !== "attached") return state;
      return {
        ...offline, phase: "ended", error_code: null, resize_with_window: false, resize_control_desired: false,
        shell_state: exitedShell(state.shell_state),
        message_kind: null, message: event.exit_code === null ? message("attachment.ended") : message("attachment.exit_code", { code: event.exit_code }),
      };
    case "failed":
      if (state.phase === "ended" || state.phase === "idle") return state;
      return {
        ...offline, phase: "error", error_code: event.code, message_kind: null, message: event.message,
        shell_state: event.code === "session_not_found" ? exitedShell(state.shell_state) : state.shell_state,
        reconnect_sequence: event.resume_from, history_loading: false,
      };
    case "closed":
      if (state.phase === "ended") return offline;
      if (state.phase !== "attached") return state;
      return {
        ...offline,
        phase: event.reason === "session_ended" ? "ended" : event.reason === "detached" ? "idle" : "disconnected",
        shell_state: event.reason === "session_ended" ? exitedShell(state.shell_state) : state.shell_state,
        error_code: null, reconnect_sequence: event.next_sequence,
        history_loading: event.reason === "session_ended" && state.history_loading,
        resize_with_window: event.reason === "connection_closed" && state.resize_with_window,
        resize_control_desired: event.reason === "connection_closed" && state.resize_control_desired,
        message_kind: null, message: event.reason === "connection_closed" ? message("attachment.connection_interrupted") : event.reason === "session_ended" ? message("attachment.ended") : null,
      };
    case "retry_scheduled":
      if (!state.session || !canAutomaticallyRecoverAttachment(state.error_code) ||
        (state.phase !== "disconnected" && state.phase !== "error")) return state;
      return { ...offline, phase: "retry_wait", retry_at_ms: event.retry_at_ms };
    case "retry_exhausted":
      if (!state.session || !["disconnected", "error", "retry_wait", "reconnecting"].includes(state.phase)) return state;
      return {
        ...offline, phase: "error", error_code: "automatic_reconnect_timeout",
        history_loading: false,
        message_kind: null, message: message("attachment.retries_exhausted"),
      };
  }
}

export function attachmentPhaseLabel(phase: AttachmentViewState["phase"], locale: Locale = "en"): string {
  return translate(locale, `attachment_phase.${phase}`);
}
