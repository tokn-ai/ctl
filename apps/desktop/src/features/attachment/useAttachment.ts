import { message, LocalizedError, type DisplayText } from "../i18n/messages";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { decodeBase64, encodeBase64, sequenceAtLeast } from "../../lib/bytes";
import {
  acknowledgeAttachmentEvent,
  attachmentHistoryFind,
  acquireAttachmentLease,
  detachAttachment,
  openAttachment,
  releaseAttachmentLease,
  respondAttachmentInput,
  requestAttachmentCheckpoint,
  resizeAttachment,
  resizeAttachmentPane,
  resizeAttachmentDivider,
  sendInput,
  sessionCache,
  setAttachmentViewZoom,
} from "../../lib/tauri";
import { errorCode, localizedErrorText } from "../../lib/errors";
import type {
  ActivityRegion,
  AttachmentDeliveryMode,
  AttachmentEvent,
  AttachmentViewState,
  ConnectionPhase,
  InputDecision,
  LeaseKind,
  LeaseStatus,
  OpenAttachmentRequest,
  SessionSummary,
  ShellStateSummary,
  TerminalSize,
} from "../../lib/types";
import type { ProposedDimensions } from "../terminal/TerminalPresenter";
import { PaneActivitySource } from "../terminal/activityReader";
import { PaneActivity } from "../terminal/paneActivity";
import type { PaneUpdate } from "../terminal/TabActivityContext";
import type { AttachmentRenderer } from "../terminal/XtermRenderer";
import { sameSession, sessionKey, targetKey } from "../targets/targets";
import { mergeSessionObservation, observedAt } from "../sessions/sessionObservation";
import { sameSshEndpoint } from "../workspace/remoteRecovery";
import {
  ATTACHMENT_RECOVERY_INTERACTION_INTERVAL_MS,
  ATTACHMENT_RECOVERY_STABILITY_MS,
  AttachmentRecoveryBackoff,
  canAutomaticallyRecoverAttachment,
  canRecoverAttachmentOnInteraction,
  interruptedAttachmentState,
  reconnectSequenceAfterError,
} from "./attachmentRecovery";
import { publishLayoutOwnerChange, publishPaneDeparture, publishPaneResizeResult, publishSessionView, registerAttachmentControl, resizeSessionViewport, sessionLayoutOwned, sessionResizeWithWindow, subscribeLayoutOwners } from "./componentActions";
import { initialAttachmentState, isResizeControlNotice, resizeControlNotice, transitionAttachment, type ConnectionIntent } from "./attachmentState";
import { ConnectionIntentQueue } from "./ConnectionIntentQueue";
import { HistoryRecovery } from "./HistoryRecovery";
import { InputPump } from "./InputPump";
import {
  LayoutLeasePump,
  shouldStopResizeAfterLeaseStatus,
} from "./LayoutLeasePump";
import { LatestTaskQueue } from "./LatestTaskQueue";
import { useManualReconnect } from "./ManualReconnect";
import { ResizeCoordinator } from "./ResizeCoordinator";
import { ResizePump } from "./ResizePump";
import { useTerminalStatisticsStore } from "../statistics/TerminalStatisticsContext";
import { useAttachmentDelivery } from "./useAttachmentDelivery";

const INITIAL_STATE = initialAttachmentState();

function historyReader(host_key: string, session_id: string, terminal_id: string) {
  return async () => {
    const response = await sessionCache({ kind: "load", host_key, session_id, terminal_id, full_history: true });
    return response.kind === "loaded" ? response.cache : null;
  };
}

function observedInputLease(lease: LeaseStatus): LeaseStatus {
  const control = lease.input_control;
  if (!control?.pending) return lease;
  const pending = { ...control.pending, deadline_ms: performance.now() + control.pending.remaining_ms };
  return { ...lease, input_control: { ...control, pending } };
}

function terminalSize(columns: number, rows: number): TerminalSize {
  return {
    columns,
    rows,
    pixel_width: null,
    pixel_height: null,
  };
}

function matchesRecoveryPhase(phase: ConnectionPhase): boolean {
  return phase === "disconnected" || phase === "error";
}

export interface ConnectOptions {
  /** Set false to leave keyboard focus on the calling control while browsing tabs. */
  focus_on_connect?: boolean;
  resize_with_window?: boolean;
  /** Request manual resize control without requiring automatic canvas sizing. */
  resize_control?: boolean;
  /** Explicit pane selection. Root opens otherwise resolve the current first leaf. */
  terminal_id?: string;
  /** Require the selected workspace session until its first attachment succeeds. */
  exact_session_id?: boolean;
}

interface ConnectionRequest {
  generation: number;
  session: SessionSummary;
  required_session_id: string | null;
  resume_from: string | null;
  resume_attachment_id?: string;
  resize_with_window: boolean;
  resize_control_desired: boolean;
  use_cached_state: boolean;
  focus_on_connect: boolean;
  focus_origin: Element | null;
  on_complete?: (outcome: ConnectionOutcome) => void;
}

interface ConnectionOutcome {
  generation: number;
  error_code: string | null;
}

type ConnectionFocus = Pick<ConnectionRequest, "focus_on_connect" | "focus_origin">;

interface ConnectAtOptions extends Partial<ConnectionFocus> {
  use_cached_state?: boolean;
  intent?: ConnectionIntent;
  on_complete?: ConnectionRequest["on_complete"];
}

export interface AttachmentActions {
  state: AttachmentViewState;
  has_cached_content: boolean;
  /** Advances for explicit opens/retries, never for automatic recovery. */
  connection_attempt: number;
  connect(session: SessionSummary, options?: ConnectOptions): Promise<void>;
  reconnect(options?: Pick<ConnectOptions, "focus_on_connect">): Promise<void>;
  /** Quiet recovery triggered by typing; never prompts, resets the budget, or replays input. */
  reconnectOnInteraction(): Promise<void>;
  cancelPendingConnection(session: SessionSummary): void;
  detach(): Promise<void>;
  /**
   * Forget local attachment state for a daemon restart. The restart command
   * owns backend detachment, so this deliberately does not send DetachAttachment.
   */
  resetAfterDaemonRestart(): void;
  handleInput(data: Uint8Array, terminal_reply?: boolean): void;
  toggleInputLease(decision?: InputDecision): Promise<void>;
  toggleResizeWithWindow(initial_size?: TerminalSize): Promise<void>;
  requestResizeControl(acquire: boolean): Promise<void>;
}

export function useAttachment(
  renderer: AttachmentRenderer | null,
  view_resize = false,
  on_live_output?: (update: PaneUpdate) => void,
  follow_when_owned?: boolean,
  delivery_mode: AttachmentDeliveryMode = "stream",
): AttachmentActions {
  const statistics = useTerminalStatisticsStore();
  const [statistics_id] = useState(() => Symbol("terminal attachment"));
  const prepareManualReconnect = useManualReconnect();
  const follow_when_owned_ref = useRef(follow_when_owned);
  follow_when_owned_ref.current = follow_when_owned;
  const view_resize_ref = useRef(view_resize);
  view_resize_ref.current = view_resize;
  const onLiveOutputRef = useRef(on_live_output);
  onLiveOutputRef.current = on_live_output;
  const [region, setRegion] = useState<ActivityRegion>();
  const [activity] = useState(() => new PaneActivity(
    (update) => onLiveOutputRef.current?.(update), undefined, undefined, setRegion,
  ));
  useEffect(() => () => activity.reset(), [activity]);
  const [state, publishState] = useState(INITIAL_STATE);
  const requestDelivery = useAttachmentDelivery(state.phase === "attached" ? state.attachment_id : null, delivery_mode, region);
  const [manualReconnectPending, setManualReconnectPending] = useState(false);
  const connection_attempt = useRef(0);
  const stateRef = useRef(state);
  useEffect(() => {
    statistics?.update(statistics_id, {
      session: state.session,
      phase: state.phase,
      attachment_id: state.attachment_id,
      history_bytes: renderer?.historyBytes ? () => renderer.historyBytes!() : undefined,
    });
  }, [statistics, statistics_id, state.session, state.phase, state.attachment_id, renderer]);
  useEffect(() => () => statistics?.remove(statistics_id), [statistics, statistics_id]);
  // Event channels can deliver multiple transitions before React commits.
  // Fence every callback against the latest transition, not the last render.
  const setState = useCallback((next: AttachmentViewState | ((current: AttachmentViewState) => AttachmentViewState)) => {
    const updated = typeof next === "function" ? next(stateRef.current) : next;
    stateRef.current = updated;
    publishState(updated);
  }, []);
  const rendererRef = useRef<AttachmentRenderer | null>(renderer);
  const [activitySource] = useState(() => new PaneActivitySource(() => rendererRef.current?.activitySource?.()));
  const requiredSessionIdRef = useRef<string | null>(null);
  const activeAttachmentRef = useRef<string | null>(null);
  const resumableAttachmentRef = useRef<string | null>(null);
  const attachmentCanvasRef = useRef<TerminalSize | null>(null);
  const openingAbortRef = useRef<AbortController | null>(null);
  const manualReconnectRef = useRef<{ abort: AbortController; promise: Promise<void> } | null>(null);
  const directReconnectRef = useRef<Promise<void> | null>(null);
  const closeChannelRef = useRef<(() => void) | null>(null);
  const closeChannel = useCallback(() => {
    activitySource.hidden = undefined;
    closeChannelRef.current?.();
    closeChannelRef.current = null;
  }, [activitySource]);
  const generationRef = useRef(0);
  const eventTailRef = useRef(Promise.resolve());
  const appliedSequenceRef = useRef<string | null>(null);
  const diskPreviewRef = useRef<{
    renderer: AttachmentRenderer;
    session_key: string;
    cursor: NonNullable<OpenAttachmentRequest["cache_preview"]>;
  } | null>(null);
  const initialOutputEndRef = useRef<string | null>(null);
  const historySnapshotRef = useRef<{ snapshot_id: string | null; truncated: boolean; received: boolean } | null>(null);
  const [historyRecovery] = useState(() => new HistoryRecovery(
    (attachment_id) => requestAttachmentCheckpoint({ attachment_id }),
    () => setState((current) => ({ ...current, history_loading: false, history_gap: true })),
  ));
  const pendingShellStateRef = useRef<ShellStateSummary | null>(null);
  const inputPumpRef = useRef<InputPump | null>(null);
  const inputRevisionRef = useRef(0);
  const cancelInput = useCallback(() => {
    inputPumpRef.current?.clear();
    inputPumpRef.current = null;
  }, []);
  const layoutLeaseOwnedRef = useRef(false);
  const resizeWithWindowRef = useRef(false);
  const lifecycleRecoveryStateRef = useRef<AttachmentViewState | null>(null);
  const recoveryBackoffRef = useRef(new AttachmentRecoveryBackoff());
  const recoveryTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastRecoveryAttemptAtRef = useRef<number | null>(null);
  const drainDeferredConnectionRef = useRef<() => void>(() => {});
  const deferredConnectionRef = useRef<
    ConnectionIntentQueue<ConnectionRequest> | null
  >(null);
  const connectionQueueRef = useRef<LatestTaskQueue | null>(null);
  const layoutLeasePumpRef = useRef<LayoutLeasePump | null>(null);
  const resizePumpRef = useRef<ResizePump | null>(null);
  const resizeCoordinatorRef = useRef<ResizeCoordinator | null>(null);
  const cancelPendingHistory = useCallback(() => {
    // A live-output cursor cannot recover older history whose stage was cancelled.
    if (stateRef.current.history_loading || historyRecovery.incomplete) rendererRef.current?.invalidateResumeSequence();
    historyRecovery.reset();
    historySnapshotRef.current = null;
    rendererRef.current?.cancelHistory?.();
  }, [historyRecovery]);
  if (!connectionQueueRef.current) {
    connectionQueueRef.current = new LatestTaskQueue();
  }
  if (!deferredConnectionRef.current) {
    deferredConnectionRef.current = new ConnectionIntentQueue<ConnectionRequest>();
  }
  rendererRef.current = renderer;

  useEffect(() => {
    if (state.phase !== "attached") {
      activitySource.hidden = undefined;
      activity.reset();
    } else if (onLiveOutputRef.current) activity.syncShell(state.shell_state, activitySource);
  }, [activity, activitySource, state.phase, state.shell_state]);

  const observeActivity = useCallback((sequence: string, live: boolean) => {
    if (!onLiveOutputRef.current) return;
    const pending = pendingShellStateRef.current;
    const shell = pending && sequenceAtLeast(sequence, pending.observed_sequence) ? pending : stateRef.current.shell_state;
    try {
      activity.observe(shell, activitySource, live);
    } catch {
      // An optional indicator must never delay the stream's acknowledgment.
    }
  }, [activity, activitySource]);

  const abortManualReconnect = useCallback(() => {
    directReconnectRef.current = null;
    if (!manualReconnectRef.current) return;
    manualReconnectRef.current?.abort.abort();
    manualReconnectRef.current = null;
    setManualReconnectPending(false);
  }, []);

  const clearRecoveryTimer = useCallback(() => {
    if (recoveryTimerRef.current !== null) {
      clearTimeout(recoveryTimerRef.current);
      recoveryTimerRef.current = null;
    }
  }, []);

  const resetRecovery = useCallback(() => {
    clearRecoveryTimer();
    recoveryBackoffRef.current.reset();
    lastRecoveryAttemptAtRef.current = null;
  }, [clearRecoveryTimer]);

  const setFailure = useCallback((error: unknown, code = errorCode(error)) => {
    // The native actor can stop accepting commands before its ordered exit
    // event arrives. Let that event determine whether to resume the attachment.
    if (code === "attachment_closing" || stateRef.current.phase === "ended") return;
    cancelPendingHistory();
    rendererRef.current?.invalidateResumeSequence();
    // An unusable actor cannot keep input/layout authority or publish late events.
    generationRef.current += 1;
    const attachment_id = activeAttachmentRef.current;
    activeAttachmentRef.current = null;
    closeChannel();
    openingAbortRef.current?.abort();
    cancelInput();
    layoutLeaseOwnedRef.current = false;
    layoutLeasePumpRef.current?.reset();
    resizeCoordinatorRef.current?.reset();
    if (attachment_id) void detachAttachment({ attachment_id }).catch(() => undefined);
    setState((current) => transitionAttachment(current, {
      type: "failed", code, message: localizedErrorText(error),
      resume_from: reconnectSequenceAfterError(code, current.reconnect_sequence),
    }));
  }, [cancelInput, cancelPendingHistory, closeChannel]);

  const stopResizeWithMessage = useCallback(
    (message: DisplayText) => {
      resizeWithWindowRef.current = false;
      resizeCoordinatorRef.current?.stop();
      setState((current) => ({
        ...current,
        resize_with_window: false,
        message, message_kind: "layout",
      }));

    },
    [],
  );

  if (!layoutLeasePumpRef.current) {
    layoutLeasePumpRef.current = new LayoutLeasePump(
      async (command) => {
        if (
          command.generation !== generationRef.current ||
          command.attachment_id !== activeAttachmentRef.current
        ) {
          return;
        }
        const request = {
          attachment_id: command.attachment_id,
          lease: "layout" as const,
        };
        if (command.acquire) {
          await acquireAttachmentLease(request);
        } else {
          await releaseAttachmentLease(request);
        }
      },
      (error, command) => {
        if (
          command.generation !== generationRef.current ||
          command.attachment_id !== activeAttachmentRef.current ||
          errorCode(error) === "attachment_closing"
        ) {
          return;
        }
        if (command.acquire) {
          stopResizeWithMessage(message("attachment.resize_acquire_failed", { detail: localizedErrorText(error) }));
        } else {
          setState((current) => ({
            ...current,
            message_kind: "layout",
            message: message("attachment.layout_release_failed", { detail: localizedErrorText(error) }),
          }));
        }
      },
    );
  }

  if (!resizePumpRef.current) {
    resizePumpRef.current = new ResizePump(
      async (resize) => {
        if (
          resize.generation !== generationRef.current ||
          resize.attachment_id !== activeAttachmentRef.current ||
          !resizeWithWindowRef.current ||
          !layoutLeaseOwnedRef.current
        ) {
          return;
        }
        await resizeAttachment({
          attachment_id: resize.attachment_id,
          terminal_size: resize.terminal_size,
        });
        if (resize.generation === generationRef.current) resizeCoordinatorRef.current?.setAuthoritative(resize.terminal_size);
      },
      (error, resize) => {
        if (
          resize.generation === generationRef.current &&
          resize.attachment_id === activeAttachmentRef.current &&
          errorCode(error) !== "attachment_closing"
        ) {
          stopResizeWithMessage(
            message("attachment.resize_failed", { detail: localizedErrorText(error) }),
          );
        }
      },
    );
  }

  if (!resizeCoordinatorRef.current) {
    resizeCoordinatorRef.current = new ResizeCoordinator(
      (requestedSize) => {
        const attachmentId = activeAttachmentRef.current;
        if (
          !attachmentId ||
          !resizeWithWindowRef.current ||
          !layoutLeaseOwnedRef.current
        ) {
          return;
        }
        resizePumpRef.current?.schedule({
          attachment_id: attachmentId,
          generation: generationRef.current,
          terminal_size: requestedSize,
        });
      },
      () => resizePumpRef.current?.clear(),
    );
  }

  const queueResize = useCallback((requestedSize: TerminalSize) => {
    if (!resizeWithWindowRef.current) {
      return;
    }
    resizeCoordinatorRef.current?.setDesired(requestedSize);
  }, []);
  const shared_auto_resize = useSyncExternalStore(subscribeLayoutOwners,
    () => sessionResizeWithWindow(state.session) ?? state.resize_with_window, () => false);
  const local_layout_owned = useSyncExternalStore(subscribeLayoutOwners,
    () => sessionLayoutOwned(state.session), () => false);

  const handleViewportResize = useCallback(
    (dimensions: ProposedDimensions) => {
      const session = stateRef.current.session;
      if (session && view_resize_ref.current) resizeSessionViewport(session, terminalSize(dimensions.columns, dimensions.rows));
    },
    [],
  );

  useEffect(() => {
    if (
      !renderer ||
      !view_resize ||
      state.phase !== "attached" ||
      // A different tab for the same verified view may own the lease.
      follow_when_owned === false || !shared_auto_resize
    ) {
      return;
    }
    return renderer.observeDimensions(handleViewportResize);
  }, [handleViewportResize, renderer, state.phase, follow_when_owned, shared_auto_resize, view_resize]);

  // Each uninterrupted input lease owns a FIFO. A native send already in
  // flight cannot be recalled. Its completion must not affect a later lease,
  // even if the same attachment regains control before the send settles.
  const setInputLease = useCallback((attachment_id: string, lease: LeaseStatus) => {
    if (!lease.owned_by_client) return cancelInput();
    const revision = lease.input_control?.revision ?? 0;
    if (inputPumpRef.current && inputRevisionRef.current === revision) return;
    cancelInput();
    inputRevisionRef.current = revision;
    const pump = new InputPump(
      (data, terminal_reply) => sendInput({
        attachment_id,
        data_base64: encodeBase64(data),
        ...(revision ? { input_revision: revision } : {}),
        ...(terminal_reply ? { terminal_reply } : {}),
      }),
      (error) => {
        // The native actor can already know about a transfer whose lease
        // event is still in transit to the window.
        if (inputPumpRef.current === pump && errorCode(error) !== "input_lease_required") setFailure(error);
      },
    );
    inputPumpRef.current = pump;
  }, [cancelInput, setFailure]);

  useEffect(() => {
    if (lifecycleRecoveryStateRef.current) {
      const recoveryState = lifecycleRecoveryStateRef.current;
      lifecycleRecoveryStateRef.current = null;
      stateRef.current = recoveryState;
      setState(recoveryState);
    }
    return () => {
      abortManualReconnect();
      lifecycleRecoveryStateRef.current =
        interruptedAttachmentState(stateRef.current) ?? INITIAL_STATE;
      clearRecoveryTimer();
      cancelPendingHistory();
      generationRef.current += 1;
      openingAbortRef.current?.abort();
      cancelInput();
      layoutLeaseOwnedRef.current = false;
      resizeWithWindowRef.current = false;
      layoutLeasePumpRef.current?.reset();
      resizeCoordinatorRef.current?.reset();
      deferredConnectionRef.current?.cancel();
      connectionQueueRef.current?.cancelPending();
      appliedSequenceRef.current = null;
      pendingShellStateRef.current = null;
      const attachmentId = activeAttachmentRef.current ?? resumableAttachmentRef.current;
      activeAttachmentRef.current = null;
      resumableAttachmentRef.current = null;
      closeChannel();
      if (attachmentId) {
        void detachAttachment({ attachment_id: attachmentId });
      }
    };
  }, [abortManualReconnect, cancelInput, cancelPendingHistory, clearRecoveryTimer, closeChannel]);

  const recordAppliedSequence = useCallback((sequence: string) => {
    // Both native and renderer progress advance shell ordering. Only the
    // renderer's own applied sequence is safe for a reconnect.
    // Publishing the cursor itself would refresh the whole workbench per frame.
    appliedSequenceRef.current = sequence;
    const pending = pendingShellStateRef.current;
    if (pending && sequenceAtLeast(sequence, pending.observed_sequence)) {
      pendingShellStateRef.current = null;
      setState((current) => ({ ...current, has_applied_content: true, shell_state: pending }));
    } else if (!stateRef.current.has_applied_content) {
      setState((current) => ({ ...current, has_applied_content: true }));
    }
  }, [setState]);

  const publishShellState = useCallback((shellState: ShellStateSummary) => {
    if (sequenceAtLeast(appliedSequenceRef.current, shellState.observed_sequence)) {
      pendingShellStateRef.current = null;
      setState((current) => ({ ...current, shell_state: shellState }));
      return;
    }
    const pending = pendingShellStateRef.current;
    if (!pending || BigInt(shellState.revision) > BigInt(pending.revision)) {
      pendingShellStateRef.current = shellState;
    }
  }, []);

  const acknowledge = useCallback(async (attachmentId: string, eventId: string) => {
    await acknowledgeAttachmentEvent({
      attachment_id: attachmentId,
      event_id: eventId,
    });
  }, []);

  const loseLease = useCallback((lease: LeaseKind) => {
    if (lease === "input") {
      cancelInput();
      // A rejected keystroke can predate an outstanding lease command.
      // Its own lease status or command failure settles that request.
      setState((current) => ({
        ...current,
        input_lease: { ...current.input_lease, owned_by_client: false },
        input_lease_request: current.input_lease_request?.status === "pending" ? current.input_lease_request : undefined,
      }));
    } else {
      layoutLeaseOwnedRef.current = false;
      resizeWithWindowRef.current = false;
      layoutLeasePumpRef.current?.reset();
      resizeCoordinatorRef.current?.stop();
      setState((current) => ({ ...current, layout_lease: { ...current.layout_lease, owned_by_client: false }, resize_with_window: false }));
    }
  }, [cancelInput]);

  const processEvent = useCallback(
    async (event: AttachmentEvent, generation: number) => {
      const isCurrent = () =>
        generation === generationRef.current &&
        event.attachment_id === activeAttachmentRef.current;
      if (!isCurrent()) {
        return;
      }
      if (stateRef.current.phase === "ended" && event.event_type !== "attachment_exited" && event.event_type !== "history_ready") return;
      if (!renderer) {
        throw new LocalizedError("pane.renderer_unavailable");
      }

      switch (event.event_type) {
        case "pane_resize_result": {
          if (event.error?.code === "layout_lease_required") loseLease("layout");
          const session = stateRef.current.session;
          if (session) publishPaneResizeResult(event.error
            ? { session, attachment_id: event.attachment_id, request_id: event.request_id, view: null, error: event.error }
            : { session, attachment_id: event.attachment_id, request_id: event.request_id, view: event.view, error: null });
          break;
        }
        case "view_changed": {
          const previous = stateRef.current.session;
          if (previous) {
            const session = { ...previous, session_id: event.view.session_id, view_id: event.view.view_id, name: event.view.session_name };
            setState((current) => ({ ...current, session }));
            attachmentCanvasRef.current = event.view.canvas_size;
            resizeCoordinatorRef.current?.setAuthoritative(event.view.canvas_size);
            if (previous.session_id !== session.session_id) publishPaneDeparture(previous);
            publishSessionView({ session, attachment_id: event.attachment_id, view: event.view });
          }
          break;
        }
        case "session_observed":
          setState((current) => {
            if (!current.session || observedAt(event) === null ||
              event.last_seen_at_ms <= (observedAt(current.session) ?? 0)) return current;
            return { ...current, session: { ...current.session, last_seen_at_ms: event.last_seen_at_ms } };
          });
          break;
        case "replace": {
          diskPreviewRef.current = null;
          activitySource.hidden = undefined;
          historyRecovery.pause();
          // A paged checkpoint may include just a short seed. Its manifest
          // describes the entire window that the client can restore.
          const truncated = event.history_manifest?.truncated ?? event.history.truncated;
          const snapshot = { snapshot_id: event.history_manifest?.snapshot_id ?? null, truncated, received: !event.history_manifest };
          historySnapshotRef.current = snapshot;
          setState((current) => ({ ...current, history_loading: true, history_gap: false, history_limited: false }));
          await renderer.restoreCheckpoint(
            event.checkpoint.terminal_size,
            event.history.lines,
            decodeBase64(event.checkpoint.payload_base64),
            decodeBase64(event.checkpoint.input_prefix_base64),
            event.checkpoint.sequence,
            event.history_manifest?.snapshot_id ?? null,
            event.history_manifest,
          );
          if (!isCurrent()) {
            return;
          }
          await acknowledge(event.attachment_id, event.event_id);
          if (!isCurrent()) {
            return;
          }
          observeActivity(event.checkpoint.sequence, false);
          recordAppliedSequence(event.checkpoint.sequence);
          if (!view_resize_ref.current && !resizeWithWindowRef.current) resizeCoordinatorRef.current?.setAuthoritative(
            event.checkpoint.terminal_size,
          );
          const pending_history = event.history_manifest ? null : renderer.pendingHistory?.();
          if (event.history_manifest) {
            historyRecovery.watch(event.attachment_id, Number(event.history_manifest.total_bytes));
          } else {
            // Older protocols supply inline history and cannot request a replacement.
            historyRecovery.reset();
          }
          const history_loading = !!event.history_manifest || !!pending_history;
          setState((current) => ({
            ...current,
            history_loading,
            history_limited: !history_loading && truncated,
            session: current.session
              ? {
                  ...current.session,
                  terminal_size: event.checkpoint.terminal_size,
                  terminal_size_known: true,
                }
              : current.session,
          }));
          if (pending_history) {
            const finishHistory = (applied: boolean) => {
              if (snapshot !== historySnapshotRef.current || generation !== generationRef.current ||
                (!isCurrent() && stateRef.current.phase !== "ended")) return;
              setState((current) => ({
                ...current, history_loading: false, history_gap: !applied, history_limited: applied && truncated,
              }));
            };
            void pending_history.then(finishHistory, () => finishHistory(false));
          }
          break;
        }
        case "history_ready": {
          const snapshot = historySnapshotRef.current;
          if (!snapshot || snapshot.snapshot_id !== event.snapshot_id || snapshot.received) break;
          snapshot.received = true;
          if (stateRef.current.phase !== "ended") historyRecovery.watch(event.attachment_id);
          const finishHistory = (applied: boolean) => {
            if (snapshot !== historySnapshotRef.current || generation !== generationRef.current ||
              (!isCurrent() && stateRef.current.phase !== "ended")) return;
            if (applied || stateRef.current.phase === "ended") {
              historyRecovery.reset();
              setState((current) => ({
                ...current, history_loading: false,
                history_gap: !applied,
                history_limited: applied && snapshot.truncated,
              }));
            } else {
              // A busy terminal may have advanced past the available replay.
              // Keep the view readable while requesting a newer baseline.
              snapshot.received = false;
              historyRecovery.retry(event.attachment_id);
            }
          };
          // Background history never joins the ordered acknowledgement tail.
          // The presenter publishes it only after replay reaches its live head.
          // A synchronous renderer error must not detach the live terminal.
          const applyHistory = async () => renderer.syncHistory?.({
            snapshot_id: event.snapshot_id, rows: event.rows,
            ...(event.find_prefix && { find_prefix: event.find_prefix }),
          }) ?? false;
          void applyHistory().then(finishHistory, () => finishHistory(false));
          break;
        }
        case "hidden_activity": {
          // Native progress can release ordered shell metadata, but never
          // changes the renderer's reconnect cursor. Region refreshes at
          // the same sequence are observations, not new output.
          const applied = appliedSequenceRef.current;
          if (applied !== null && !sequenceAtLeast(event.sequence_end, applied)) return;
          const advanced = event.sequence_end !== applied;
          if (!advanced && !activitySource.hidden) return;
          const live = advanced && !sequenceAtLeast(initialOutputEndRef.current, event.sequence_end);
          if (live) initialOutputEndRef.current = null;
          activitySource.sample(event);
          observeActivity(event.sequence_end, live);
          recordAppliedSequence(event.sequence_end);
          break;
        }
        case "advance":
        case "renderer_catch_up": {
          const data = decodeBase64(event.data_base64);
          const kind = event.event_type !== "renderer_catch_up" ? event.kind
            : BigInt(event.sequence_end) - BigInt(event.sequence_start) > BigInt(data.length) ? "repaint" : "raw";
          await renderer.write(data, event.sequence_end, event.sequence_start, kind);
          if (!isCurrent()) {
            return;
          }
          const sample = activitySource.hidden;
          activitySource.hidden = undefined;
          // A barrier can flush a batch before the native sampler publishes
          // its final rows. Observe that tail once, without repeating a dot
          // or completion for a sample we have already delivered.
          if (data.length && (event.event_type !== "renderer_catch_up" ||
            !sequenceAtLeast(appliedSequenceRef.current, event.sequence_end))) {
            const live = !sequenceAtLeast(initialOutputEndRef.current, event.sequence_end);
            if (live) initialOutputEndRef.current = null;
            observeActivity(event.sequence_end, live);
          } else if (sample && event.event_type === "renderer_catch_up") {
            activity.resampleMissingRegion(sample.region, activitySource);
          }
          await acknowledge(event.attachment_id, event.event_id);
          if (!isCurrent()) {
            return;
          }
          recordAppliedSequence(event.sequence_end);
          break;
        }
        case "pty_geometry_changed": {
          activitySource.hidden = undefined;
          const history_interrupted = stateRef.current.history_loading && historySnapshotRef.current !== null;
          const repair = historyRecovery.incomplete;
          if (repair) {
            // Bare geometry events cancel paged transfers on the native side.
            historySnapshotRef.current = null;
            renderer.invalidateResumeSequence();
          } else cancelPendingHistory();
          await renderer.resize(event.terminal_size);
          if (!isCurrent()) {
            return;
          }
          await acknowledge(event.attachment_id, event.event_id);
          if (!isCurrent()) {
            return;
          }
          if (!view_resize_ref.current && !resizeWithWindowRef.current) resizeCoordinatorRef.current?.setAuthoritative(event.terminal_size);
          setState((current) => ({
            ...current,
            history_loading: repair,
            history_gap: current.history_gap || (history_interrupted && !repair),
            session: current.session
              ? { ...current.session, terminal_size: event.terminal_size, terminal_size_known: true }
              : current.session,
          }));
          if (repair) historyRecovery.retry(event.attachment_id);
          break;
        }
        case "lease_status": {
          if (event.lease === "input") {
            const current = stateRef.current;
            let request = current.input_lease_request;
            if (request?.status === "pending" && !event.notification) {
              request = request.acquire && event.status.held && !event.status.owned_by_client &&
                !event.status.input_control?.pending?.by_client && !event.status.input_control?.outcome
                ? { status: "denied" }
                : undefined;
            } else if (request?.status === "denied" && (event.status.owned_by_client || !event.status.held)) {
              request = undefined;
            }
            // An unsolicited update cannot undo a release still in progress.
            const lease = observedInputLease(request?.status === "pending" && !request.acquire
              ? { ...event.status, owned_by_client: false } : event.status);
            setInputLease(event.attachment_id, lease);
            setState({ ...current, input_lease: lease, input_lease_request: request,
              ...(lease.owned_by_client && current.message_kind === "input" ? { message: null, message_kind: null } : {}) });
            break;
          }
          const expectedLayoutIntent =
            !event.notification
              ? layoutLeasePumpRef.current?.takeExpectedResponse(
                  event.attachment_id,
                  generation,
                ) ?? null
              : null;
          layoutLeaseOwnedRef.current = event.status.owned_by_client;
          if (!event.status.owned_by_client) {
            resizeCoordinatorRef.current?.setEnabled(false);
          }
          const resizeLost =
            !(event.notification && layoutLeasePumpRef.current?.hasScheduledIntent(event.attachment_id, generation, true)) &&
            shouldStopResizeAfterLeaseStatus(
              resizeWithWindowRef.current,
              event.status.owned_by_client,
              expectedLayoutIntent,
            );
          if (resizeLost) {
            resizeWithWindowRef.current = false;
            resizeCoordinatorRef.current?.stop();
          }
          setState((current) => ({
            ...current,
            layout_lease: event.status,
            resize_with_window: resizeLost
              ? false
              : current.resize_with_window,
            message_kind: event.status.owned_by_client ? null : resizeLost || expectedLayoutIntent === true || isResizeControlNotice(current.message) ? "layout" : current.message_kind,
            message: event.status.owned_by_client ? null : resizeLost
              ? event.status.held
                ? resizeControlNotice(true)
                : message("attachment.layout_released")
              : (expectedLayoutIntent === true || isResizeControlNotice(current.message))
                ? resizeControlNotice(event.status.held)
              : current.message,
          }));
          if (
            event.status.owned_by_client &&
            resizeWithWindowRef.current
          ) {
            const proposed = view_resize_ref.current ? renderer.proposeDimensions() : null;
            if (proposed) {
              queueResize(terminalSize(proposed.columns, proposed.rows));
            }
            resizeCoordinatorRef.current?.setEnabled(true);
          } else if (
            event.status.owned_by_client &&
            !stateRef.current.resize_control_desired &&
            !layoutLeasePumpRef.current?.hasScheduledIntent(
              event.attachment_id,
              generation,
              false,
            )
          ) {
            layoutLeasePumpRef.current?.schedule({
              attachment_id: event.attachment_id,
              generation,
              acquire: false,
            });
          }
          break;
        }
        case "shell_state_changed":
          publishShellState(event.shell_state);
          break;
        case "server_error":
          if (event.code === "input_lease_required") loseLease("input");
          else if (event.code === "layout_lease_required") loseLease("layout");
          if (stateRef.current.session) publishSessionView({ session: stateRef.current.session, attachment_id: event.attachment_id, error: event.message });
          setState((current) => ({ ...current, message: event.message, message_kind: event.code === "layout_lease_required" ? "layout" : event.code === "input_lease_required" ? "input" : null }));
          break;
        case "session_ended":
          historyRecovery.pause();
          resetRecovery();
          cancelInput();
          layoutLeaseOwnedRef.current = false;
          resizeWithWindowRef.current = false;
          layoutLeasePumpRef.current?.reset();
          resizeCoordinatorRef.current?.stop();
          setState((current) => transitionAttachment(current, { type: "ended", exit_code: event.exit_code }));
          break;
        case "attachment_exited":
          // Local detach closes the channel first. A Detach received on
          // the live channel means the daemon revoked this attachment.
          if (event.reason === "detached" && stateRef.current.session) publishPaneDeparture(stateRef.current.session);
          historyRecovery.pause();
          // A normal exit stops new output; already received history can
          // finish staging and fill the final screen's scrollback.
          if (stateRef.current.phase !== "ended" && event.reason !== "session_ended") {
            cancelPendingHistory();
            if (event.next_sequence === null) renderer.invalidateResumeSequence();
          } else if (stateRef.current.history_loading && !historySnapshotRef.current?.received) {
            // A closed transport cannot deliver the rest of an unreceived
            // snapshot. A stage already received locally may still finish.
            cancelPendingHistory();
            setState((current) => ({ ...current, history_loading: false, history_gap: true }));
          }
          const resumeResize =
            event.reason === "connection_closed" && resizeWithWindowRef.current;
          if (event.reason !== "connection_closed") {
            resetRecovery();
          }
          resumableAttachmentRef.current =
            event.reason === "connection_closed" && stateRef.current.phase !== "ended"
              ? event.attachment_id
              : null;
          activeAttachmentRef.current = null;
          closeChannel();
          cancelInput();
          layoutLeaseOwnedRef.current = false;
          resizeWithWindowRef.current = resumeResize;
          layoutLeasePumpRef.current?.reset();
          resizeCoordinatorRef.current?.reset();
          setState((current) => transitionAttachment(current, {
            type: "closed", reason: event.reason, next_sequence: event.next_sequence,
          }));
          break;
        case "attachment_error":
          cancelPendingHistory();
          renderer.invalidateResumeSequence();
          activeAttachmentRef.current = null;
          closeChannel();
          cancelInput();
          layoutLeaseOwnedRef.current = false;
          layoutLeasePumpRef.current?.reset();
          resizeCoordinatorRef.current?.reset();
          setState((current) => transitionAttachment(current, {
            type: "failed", code: event.code, message: event.message, resume_from: null,
          }));
          break;
      }
    },
    [
      acknowledge,
      activity,
      activitySource,
      cancelInput,
      cancelPendingHistory,
      closeChannel,
      historyRecovery,
      loseLease,
      observeActivity,
      recordAppliedSequence,
      publishShellState,
      queueResize,
      renderer,
      resetRecovery,
      setInputLease,
    ],
  );

  const queueEvent = useCallback(
    (event: AttachmentEvent, generation: number) => {
      const next = eventTailRef.current.then(() => processEvent(event, generation));
      eventTailRef.current = next.catch((error) => {
        if (
          generation === generationRef.current &&
          event.attachment_id === activeAttachmentRef.current
        ) {
          setFailure(error);
        }
      });
    },
    [processEvent, setFailure],
  );

  const performConnection = useCallback(
    async (request: ConnectionRequest) => {
      const { generation, session, resize_with_window: resizeWithWindow, resize_control_desired: resizeControlDesired } = request;
      if (generation !== generationRef.current || !renderer) {
        return;
      }
      const focused_element = request.focus_origin;

      // Finish any write already handed to xterm before reading its saved
      // cursor. Queued events from the old generation are ignored.
      await eventTailRef.current;
      if (generation !== generationRef.current) return;
      renderer.activateSession(session);
      // A server cursor is safe only with its fully applied local screen. A
      // replaced cache or an unacknowledged write requires a fresh checkpoint.
      const retainedSequence = renderer.resumeSequence();
      let resumeFrom = request.use_cached_state
        ? retainedSequence
        : request.resume_from === retainedSequence ? request.resume_from : null;
      // A retry can skip the disk read. Keep its cursor for cache rewinds
      // only while the same pane still displays that preview.
      const preview = diskPreviewRef.current;
      const hasContent = renderer.hasContent?.();
      let cache_preview = retainedSequence === null && hasContent && preview?.renderer === renderer &&
        preview.session_key === sessionKey(session) &&
        (session.terminal_id === undefined || session.terminal_id === preview.cursor.terminal_id)
        ? preview.cursor : undefined;
      try {
        // Losing a safe replay cursor does not invalidate the visible screen.
        // Disk previews seed empty renderers, never repaint a retained buffer.
        if (retainedSequence === null && !hasContent) {
          const response = await sessionCache({ kind: "load", host_key: targetKey(session.target), session_id: session.session_id, terminal_id: session.terminal_id });
          if (generation !== generationRef.current) return;
          if (response.kind === "loaded" && response.cache) {
            const cached = response.cache;
            await renderer.restoreCheckpoint(
              cached.checkpoint.terminal_size, cached.history,
              decodeBase64(cached.checkpoint.payload_base64), decodeBase64(cached.checkpoint.input_prefix_base64),
              cached.checkpoint.sequence, null,
              { preview_terminal_id: cached.terminal_id, generation: cached.history_generation },
            );
            if (generation !== generationRef.current) return;
            if (cached.history_deferred) {
              renderer.bindHistoryCache?.(historyReader(targetKey(session.target), session.session_id, cached.terminal_id), true);
            }
            cache_preview = { terminal_id: cached.terminal_id, sequence: cached.checkpoint.sequence };
            setState((current) => ({
              ...current, history_gap: cached.history_gap, history_limited: cached.history_limited ?? false,
            }));
          }
        }
      } catch (error) {
        if (generation !== generationRef.current) return;
        setFailure(error, "local_cache_failed");
        return;
      }
      diskPreviewRef.current = cache_preview ? { renderer, session_key: sessionKey(session), cursor: cache_preview } : null;
      appliedSequenceRef.current = resumeFrom;
      setState((current) => ({
        ...current,
        has_applied_content: resumeFrom !== null || cache_preview !== undefined,
        reconnect_sequence: resumeFrom,
      }));
      const previous_attachment_id = activeAttachmentRef.current;
      activeAttachmentRef.current = null;

      const proposed = renderer.proposeDimensions();
      const requestedTerminalSize = proposed
        ? terminalSize(proposed.columns, proposed.rows)
        : terminalSize(80, 24);
      let pendingEvents: AttachmentEvent[] = [];
      let responseReady = false;
      let openingAttempt = 0;
      const openingAbort = new AbortController();
      openingAbortRef.current = openingAbort;
      let unclaimed_attachment_id: string | null = null;
      let result!: Awaited<ReturnType<typeof openAttachment>>;
      try {
        // Each renderer owns its attachment. Replacing this renderer's session
        // must release its leases without detaching sibling panes.
        if (previous_attachment_id) {
          await detachAttachment({ attachment_id: previous_attachment_id });
          if (generation !== generationRef.current) return;
        }
        let openingSession = session;
        for (let attempt = 0; attempt < 2; attempt += 1) {
          openingAttempt = attempt;
          const resumeAttachmentId = attempt === 0 ? request.resume_attachment_id : undefined;
          const depth = renderer.historyDepth?.();
          result = await openAttachment(
            {
              ...(depth ? { history_rows: depth } : {}),
              target: openingSession.target,
              session: openingSession.terminal_id ?? openingSession.session_id,
              resume_from: resumeFrom,
              ...(cache_preview ? { cache_preview } : {}),
              ...(resumeAttachmentId ? { resume_attachment_id: resumeAttachmentId } : {}),
              // A resumed layout owner applies this size even without a new
              // lease request. Keep a fixed canvas at its last observed size.
              terminal_size: resumeAttachmentId && (!resizeWithWindow || !proposed)
                ? attachmentCanvasRef.current ?? openingSession.terminal_size
                : requestedTerminalSize,
              request_input_lease: true,
              // Owning layout during Attach also applies its terminal_size.
              // Manual control must acquire afterward to keep a fixed canvas.
              request_layout_lease: resizeControlDesired && resizeWithWindow && proposed !== null,
            },
            (event) => {
              if (generation !== generationRef.current || attempt !== openingAttempt) return;
              statistics?.received(event);
              if (event.event_type === "attachment_statistics") {
                statistics?.sample(statistics_id, event);
                return;
              }
              if (responseReady) queueEvent(event, generation);
              else pendingEvents.push(event);
            },
            openingAbort.signal,
            () => {
              if (generation !== generationRef.current || attempt !== openingAttempt) return;
              setFailure(new LocalizedError("attachment.delivery_stalled"), "attachment_delivery_stalled");
              if (unclaimed_attachment_id) {
                void detachAttachment({ attachment_id: unclaimed_attachment_id }).catch(() => undefined);
                unclaimed_attachment_id = null;
              }
            },
          );
          unclaimed_attachment_id = result.attached.attachment_id;
          if (generation !== generationRef.current) return;
          resumableAttachmentRef.current = null;
          if (request.required_session_id !== null && result.attached.session.session_id !== request.required_session_id) {
            throw Object.assign(new LocalizedError("shell.session_missing"), { code: "session_not_found" });
          }
          renderer.adoptSession(result.attached.session);
          if (cache_preview && cache_preview.terminal_id !== result.attached.session.terminal_id) diskPreviewRef.current = null;
          if (resumeFrom === null || renderer.resumeSequence() === resumeFrom) break;

          // The pane may have moved to another session, or its cache may have
          // disappeared during open. Discard this delta-only stream and retry
          // once against the resolved terminal with a fresh checkpoint.
          openingAttempt += 1;
          pendingEvents = [];
          result.close();
          await detachAttachment({ attachment_id: unclaimed_attachment_id });
          unclaimed_attachment_id = null;
          if (generation !== generationRef.current) return;
          openingSession = result.attached.session;
          attachmentCanvasRef.current = null;
          resumeFrom = null;
          appliedSequenceRef.current = null;
          setState((current) => ({ ...current, session: openingSession, has_applied_content: false, reconnect_sequence: null }));
        }
        if (resumeFrom === null) {
          // A fresh checkpoint resets parser state and geometry itself. Keep
          // the previous screen readable until that replacing event arrives.
          if (!renderer.hasContent?.()) await renderer.recreate(result.attached.session.terminal_size);
          if (generation !== generationRef.current) {
            return;
          }
          appliedSequenceRef.current = null;
        }
        // The attach snapshot and its journal head are captured together.
        // Buffered output through that head is raw replay, including on resume.
        initialOutputEndRef.current = result.attached.session.next_sequence;
        activeAttachmentRef.current = result.attached.attachment_id;
        requiredSessionIdRef.current = null;
        unclaimed_attachment_id = null;
        const attachment_id = result.attached.attachment_id;
        const { session: attached, history_windows } = result.attached;
        if (attached.terminal_id) {
          renderer.bindHistoryCache?.(historyReader(targetKey(session.target), attached.session_id, attached.terminal_id));
        }
        const unbind = renderer.bindHistoryRequest?.(
          // A cursor-only reconnect can inherit a short buffer from a newer
          // peer. Older peers can serve a full checkpoint without a budget.
          (history_rows, find_id) => requestAttachmentCheckpoint(history_windows === false
            ? { attachment_id } : { attachment_id, history_rows, ...(find_id && { find_id }) }),
          history_windows,
          (find_id, action) => attachmentHistoryFind({ attachment_id, find_id, action }),
        );
        const close = result.close;
        closeChannelRef.current = () => { unbind?.(); close(); };
        setInputLease(result.attached.attachment_id, result.attached.input_lease);
        layoutLeaseOwnedRef.current = result.attached.layout_lease.owned_by_client;
        const acquireAfterAttach = resizeControlDesired && !result.attached.layout_lease.held;
        const resizeActive = resizeWithWindow && (result.attached.layout_lease.owned_by_client || acquireAfterAttach);
        if (resizeActive && proposed && result.attached.layout_lease.owned_by_client) {
          attachmentCanvasRef.current = requestedTerminalSize;
        }
        resizeWithWindowRef.current = resizeActive;
        resizeCoordinatorRef.current?.reset(
          view_resize_ref.current ? (resizeActive && proposed ? requestedTerminalSize : null) : result.attached.session.terminal_size,
        );
        if (resizeActive) {
          // A resumed background owner may have no visible viewport yet.
          if (proposed) resizeCoordinatorRef.current?.setDesired(requestedTerminalSize);
          resizeCoordinatorRef.current?.setEnabled(result.attached.layout_lease.owned_by_client);
        }
        activity.beginAttachment(result.attached.shell_state.program_status);
        publishShellState(result.attached.shell_state);
        setState((current) => transitionAttachment(current, {
          type: "attached", response: {
            ...result.attached,
            input_lease: observedInputLease(result.attached.input_lease),
            session: mergeSessionObservation(current.session ?? undefined, { ...result.attached.session, terminal_size_known: true }),
          }, resize_with_window: resizeWithWindow, layout_request_pending: acquireAfterAttach,
          history_loading: resumeFrom === null || result.attached.history_gap,
        }));
        if (acquireAfterAttach) layoutLeasePumpRef.current?.schedule({
          attachment_id: result.attached.attachment_id, generation, acquire: true,
        });
        responseReady = true;
        for (const event of pendingEvents.splice(0)) {
          queueEvent(event, generation);
        }
        request.on_complete?.({ generation, error_code: null });
        // Recovery must not pull focus away from controls or another pane.
        if (request.focus_on_connect && (document.activeElement === focused_element ||
          document.activeElement === document.body && focused_element !== null && !focused_element.isConnected)) renderer.focus();
      } catch (error) {
        if (generation === generationRef.current) {
          setFailure(error);
          request.on_complete?.({ generation: generationRef.current, error_code: errorCode(error) });
        }
      } finally {
        pendingEvents.length = 0;
        if (unclaimed_attachment_id !== null) {
          result.close();
          await detachAttachment({ attachment_id: unclaimed_attachment_id }).catch(() => undefined);
        }
        if (openingAbortRef.current === openingAbort) {
          openingAbortRef.current = null;
        }
      }
    },
    [activity, publishShellState, queueEvent, renderer, setFailure, setInputLease, statistics, statistics_id],
  );

  const submitConnection = useCallback(
    (request: ConnectionRequest): Promise<void> =>
      connectionQueueRef.current!.submit(
        () => performConnection(request),
        (error) => {
          if (request.generation === generationRef.current) {
            setFailure(error);
          }
        },
      ),
    [performConnection, setFailure],
  );

  const drainDeferredConnection = useCallback(() => {
    if (!rendererRef.current) {
      return;
    }
    deferredConnectionRef.current!.drain(submitConnection);
  }, [submitConnection]);
  drainDeferredConnectionRef.current = drainDeferredConnection;

  useEffect(() => {
    drainDeferredConnection();
  }, [drainDeferredConnection, renderer]);

  const connectAt = useCallback(
    (
      session: SessionSummary,
      resumeFrom: string | null,
      previousFollow: boolean,
      resizeControlDesired: boolean,
      {
        use_cached_state = false, intent = "attach", on_complete,
        focus_on_connect = true, focus_origin = document.activeElement,
      }: ConnectAtOptions,
    ): Promise<void> => {
      // A local mode overrides the saved live flag, never the intent to
      // acquire control. In particular a passive open stays passive.
      const resizeWithWindow = resizeControlDesired && (follow_when_owned_ref.current ?? previousFollow);
      const generation = generationRef.current + 1;
      generationRef.current = generation;
      cancelPendingHistory();
      openingAbortRef.current?.abort();
      closeChannel();
      cancelInput();
      layoutLeaseOwnedRef.current = false;
      resizeWithWindowRef.current = resizeWithWindow;
      layoutLeasePumpRef.current?.reset();
      resizeCoordinatorRef.current?.reset(view_resize_ref.current ? null : session.terminal_size);
      pendingShellStateRef.current = null;
      rendererRef.current?.activateSession(session);
      if (use_cached_state) {
        resumeFrom = rendererRef.current?.resumeSequence() ?? null;
      }
      appliedSequenceRef.current = resumeFrom;
      const nextState = transitionAttachment(stateRef.current, {
        type: "begin", intent, session, resume_from: resumeFrom, resize_with_window: resizeWithWindow,
        resize_control_desired: resizeControlDesired,
      });
      stateRef.current = nextState;
      setState(nextState);

      const request = {
        generation,
        session,
        required_session_id: requiredSessionIdRef.current,
        resume_from: resumeFrom,
        resume_attachment_id: intent === "reconnect" ? resumableAttachmentRef.current ?? undefined : undefined,
        resize_with_window: resizeWithWindow,
        resize_control_desired: resizeControlDesired,
        use_cached_state,
        focus_on_connect,
        focus_origin,
        on_complete,
      };
      deferredConnectionRef.current!.begin(request);
      const completion = deferredConnectionRef.current!.defer(request);
      drainDeferredConnectionRef.current();
      return completion;
    },
    [cancelInput, cancelPendingHistory, closeChannel],
  );

  const connect = useCallback(
    async (session: SessionSummary, options: ConnectOptions = {}) => {
      abortManualReconnect();
      connection_attempt.current += 1;
      resetRecovery();
      requiredSessionIdRef.current = options.exact_session_id ? session.session_id : null;
      const abandoned_attachment_id = resumableAttachmentRef.current;
      resumableAttachmentRef.current = null;
      attachmentCanvasRef.current = null;
      if (abandoned_attachment_id) {
        void detachAttachment({ attachment_id: abandoned_attachment_id }).catch(() => undefined);
      }
      const selected = { ...session, terminal_id: options.terminal_id };
      const resizeWithWindow = options.resize_with_window ?? view_resize_ref.current;
      return connectAt(selected, null, resizeWithWindow, resizeWithWindow || (options.resize_control ?? false), {
        use_cached_state: Boolean(options.terminal_id),
        focus_on_connect: options.focus_on_connect,
      });
    },
    [abortManualReconnect, connectAt, resetRecovery],
  );

  const reconnectCurrent = useCallback(
    async (
      resetBackoff: boolean,
      { focus_on_connect, focus_origin = document.activeElement }: Partial<ConnectionFocus> = {},
    ): Promise<ConnectionOutcome | null> => {
      const current = stateRef.current;
      if (!current.session || current.phase === "ended" || (!resetBackoff && manualReconnectRef.current)) {
        return null;
      }
      if (resetBackoff) {
        connection_attempt.current += 1;
        resetRecovery();
        recoveryBackoffRef.current.start(Date.now());
      } else {
        lastRecoveryAttemptAtRef.current = Date.now();
      }

      const attachmentId = activeAttachmentRef.current;
      let transitionGeneration = generationRef.current;
      if (attachmentId) {
        cancelPendingHistory();
        generationRef.current += 1;
        transitionGeneration = generationRef.current;
        activeAttachmentRef.current = null;
        cancelInput();
        closeChannel();
        try {
          await detachAttachment({ attachment_id: attachmentId });
        } catch {
          // A failed actor is often already closing. The subsequent open is
          // authoritative and its stable error code drives the retry policy.
        }
      }
      if (
        transitionGeneration !== generationRef.current ||
        !sameSession(stateRef.current.session, current.session)
      ) {
        return null;
      }
      const completion: { outcome: ConnectionOutcome | null } = { outcome: null };
      await connectAt(
        current.session,
        current.reconnect_sequence,
        current.resize_with_window,
        current.resize_control_desired,
        {
          intent: "reconnect",
          on_complete: (outcome) => { completion.outcome = outcome; },
          focus_origin,
          focus_on_connect: focus_on_connect ?? (resetBackoff || rendererRef.current?.isFocused?.() === true),
        },
      );
      return completion.outcome?.generation === generationRef.current ? completion.outcome : null;
    },
    [cancelInput, cancelPendingHistory, closeChannel, connectAt, resetRecovery],
  );

  const reconnect = useCallback(
    ({ focus_on_connect = true }: Pick<ConnectOptions, "focus_on_connect"> = {}): Promise<void> => {
      if (manualReconnectRef.current) return manualReconnectRef.current.promise;
      const session = stateRef.current.session;
      if (!session || stateRef.current.phase === "ended") return Promise.resolve();
      const focus = { focus_on_connect, focus_origin: document.activeElement };
      if (session.target.kind !== "ssh" || !prepareManualReconnect) {
        if (directReconnectRef.current) return directReconnectRef.current;
        const pending = reconnectCurrent(true, focus).then(() => undefined).finally(() => {
          if (directReconnectRef.current === pending) directReconnectRef.current = null;
        });
        directReconnectRef.current = pending;
        return pending;
      }
      resetRecovery();
      let generation = generationRef.current;
      const pending = { abort: new AbortController(), promise: Promise.resolve() };
      manualReconnectRef.current = pending;
      setManualReconnectPending(true);
      const isCurrent = () => {
        const current = stateRef.current.session;
        return manualReconnectRef.current === pending && !pending.abort.signal.aborted &&
          generationRef.current === generation && current !== null && sameSession(current, session) &&
          current.terminal_id === session.terminal_id && sameSshEndpoint(current.target, session.target);
      };
      const prepared = (connected: boolean) => {
        if (!isCurrent()) return false;
        if (!connected) setState((current) => activeAttachmentRef.current
          ? current
          : transitionAttachment(current, {
            type: "failed", code: "attachment_cancelled", message: message("attachment.reconnect_cancelled"),
            resume_from: current.reconnect_sequence,
          }));
        return connected;
      };
      pending.promise = (async () => {
        try {
          if (!prepared(await prepareManualReconnect(session.target, pending.abort.signal))) return;
          const outcome = await reconnectCurrent(true, focus);
          if (!outcome || manualReconnectRef.current !== pending || pending.abort.signal.aborted) return;
          generation = outcome.generation;
          if (!isCurrent() || !["ssh_authentication_required", "ssh_host_disconnected"].includes(outcome.error_code ?? "")) return;
          // The master may disappear after preflight. One explicit retry can
          // authenticate again; ordinary transport failures never prompt here.
          if (!prepared(await prepareManualReconnect(session.target, pending.abort.signal, true))) return;
          await reconnectCurrent(true, focus);
        } catch (error) {
          if (isCurrent()) setState((current) => activeAttachmentRef.current
            ? errorCode(error) === "attachment_cancelled" ? current : { ...current, message: localizedErrorText(error), message_kind: null }
            : transitionAttachment(current, {
              type: "failed", code: errorCode(error), message: localizedErrorText(error),
              resume_from: current.reconnect_sequence,
            }));
        } finally {
          if (manualReconnectRef.current === pending) {
            manualReconnectRef.current = null;
            setManualReconnectPending(false);
          }
        }
      })();
      return pending.promise;
    },
    [prepareManualReconnect, reconnectCurrent, resetRecovery, setState],
  );

  const expireRecovery = useCallback(() => {
    const current = stateRef.current;
    if (!recoveryBackoffRef.current.isExpired(Date.now()) || !current.session ||
      !["disconnected", "retry_wait", "reconnecting", "error"].includes(current.phase) ||
      !canAutomaticallyRecoverAttachment(current.error_code)) return;
    clearRecoveryTimer();
    // A pending open may outlast the retry window. Revoke its generation before
    // aborting so even a successful late response cannot replace the screen.
    generationRef.current += 1;
    abortManualReconnect();
    openingAbortRef.current?.abort();
    deferredConnectionRef.current?.cancel();
    connectionQueueRef.current?.cancelPending();
    cancelInput();
    layoutLeaseOwnedRef.current = false;
    layoutLeasePumpRef.current?.reset();
    resizeCoordinatorRef.current?.reset();
    setState((state) => transitionAttachment(state, { type: "retry_exhausted" }));
  }, [abortManualReconnect, cancelInput, clearRecoveryTimer, setState]);

  const reconnectOnInteraction = useCallback((): Promise<void> => {
    if (manualReconnectRef.current || !canRecoverAttachmentOnInteraction(stateRef.current)) return Promise.resolve();
    const now = Date.now();
    if (recoveryBackoffRef.current.isExpired(now)) {
      expireRecovery();
      return Promise.resolve();
    }
    const previous = lastRecoveryAttemptAtRef.current;
    if (previous !== null && now - previous < ATTACHMENT_RECOVERY_INTERACTION_INTERVAL_MS) return Promise.resolve();
    recoveryBackoffRef.current.start(now);
    clearRecoveryTimer();
    return reconnectCurrent(false).then(() => undefined);
  }, [clearRecoveryTimer, expireRecovery, reconnectCurrent]);

  const recovery_session_key = state.session ? sessionKey(state.session) : null;
  useEffect(() => {
    if (manualReconnectRef.current) return;
    if (state.phase === "attached" && recoveryBackoffRef.current.isActive()) {
      recoveryTimerRef.current = setTimeout(() => {
        recoveryTimerRef.current = null;
        recoveryBackoffRef.current.reset();
      }, ATTACHMENT_RECOVERY_STABILITY_MS);

      return () => {
        if (recoveryTimerRef.current !== null) {
          clearTimeout(recoveryTimerRef.current);
          recoveryTimerRef.current = null;
        }
      };
    }

    if (!state.session) return;
    if (matchesRecoveryPhase(state.phase) && canAutomaticallyRecoverAttachment(state.error_code)) {
      const now = Date.now();
      const delay = recoveryBackoffRef.current.nextDelay(now);
      setState((current) => transitionAttachment(current, delay === null
        ? { type: "retry_exhausted" }
        : { type: "retry_scheduled", retry_at_ms: now + delay }));
      return;
    }
    if (state.phase !== "retry_wait" || state.retry_at_ms == null) return;

    const identity = sessionKey(state.session);
    recoveryTimerRef.current = setTimeout(() => {
      recoveryTimerRef.current = null;
      const current = stateRef.current;
      if (current.session === null || sessionKey(current.session) !== identity ||
        current.phase !== "retry_wait" || current.retry_at_ms !== state.retry_at_ms) return;
      if (recoveryBackoffRef.current.isExpired(Date.now())) {
        setState((current) => transitionAttachment(current, { type: "retry_exhausted" }));
        return;
      }
      void reconnectCurrent(false);
    }, Math.max(0, state.retry_at_ms - Date.now()));
    return clearRecoveryTimer;
  }, [
    reconnectCurrent, clearRecoveryTimer, state.attachment_id, state.error_code,
    state.phase, state.retry_at_ms, recovery_session_key, manualReconnectPending,
  ]);

  useEffect(() => {
    if ((manualReconnectRef.current && state.phase !== "reconnecting") || state.phase === "attached" || state.phase === "idle" || state.phase === "ended" ||
      !canAutomaticallyRecoverAttachment(state.error_code)) return;
    const remaining = recoveryBackoffRef.current.remainingTime(Date.now());
    if (remaining === null) return;
    const timer = setTimeout(expireRecovery, remaining);
    return () => clearTimeout(timer);
  }, [expireRecovery, state.phase, state.error_code, recovery_session_key, manualReconnectPending, connection_attempt.current]);

  const cancelPendingConnection = useCallback((session: SessionSummary) => {
    const identity = sessionKey(session);
    if (sameSession(stateRef.current.session, session)) abortManualReconnect();
    const cancelled = deferredConnectionRef.current?.cancelIf(
      (request) => sessionKey(request.session) === identity,
    );
    if (!cancelled) {
      return;
    }

    requiredSessionIdRef.current = null;
    resetRecovery();
    cancelPendingHistory();
    generationRef.current += 1;
    openingAbortRef.current?.abort();
    connectionQueueRef.current?.cancelPending();
    const abandoned_attachment_id = activeAttachmentRef.current ?? resumableAttachmentRef.current;
    cancelInput();
    activeAttachmentRef.current = null;
    resumableAttachmentRef.current = null;
    closeChannel();
    if (abandoned_attachment_id) {
      void detachAttachment({ attachment_id: abandoned_attachment_id }).catch(() => undefined);
    }
    appliedSequenceRef.current = null;
    pendingShellStateRef.current = null;
    setState(INITIAL_STATE);
  }, [abortManualReconnect, cancelInput, cancelPendingHistory, closeChannel, resetRecovery]);

  const detach = useCallback(async () => {
    abortManualReconnect();
    resetRecovery();
    requiredSessionIdRef.current = null;
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    cancelPendingHistory();
    openingAbortRef.current?.abort();
    cancelInput();
    layoutLeaseOwnedRef.current = false;
    resizeWithWindowRef.current = false;
    layoutLeasePumpRef.current?.reset();
    resizeCoordinatorRef.current?.reset();
    deferredConnectionRef.current?.cancel();
    connectionQueueRef.current?.cancelPending();
    const attachmentId = activeAttachmentRef.current ?? resumableAttachmentRef.current;
    activeAttachmentRef.current = null;
    resumableAttachmentRef.current = null;
    closeChannel();
    if (attachmentId) {
      try {
        await detachAttachment({ attachment_id: attachmentId });
      } catch (error) {
        if (generation === generationRef.current) {
          setState((current) => ({ ...transitionAttachment(current, {
            type: "failed", code: "explicit_detach_failed", message: localizedErrorText(error), resume_from: null,
          }), resize_with_window: false }));
        }
        return;
      }
    }
    if (generation !== generationRef.current) {
      return;
    }
    appliedSequenceRef.current = null;
    pendingShellStateRef.current = null;
    setState(INITIAL_STATE);
  }, [abortManualReconnect, cancelInput, cancelPendingHistory, closeChannel, resetRecovery]);

  const resetAfterDaemonRestart = useCallback(() => {
    abortManualReconnect();
    resetRecovery();
    requiredSessionIdRef.current = null;
    cancelPendingHistory();
    generationRef.current += 1;
    openingAbortRef.current?.abort();
    cancelInput();
    layoutLeaseOwnedRef.current = false;
    resizeWithWindowRef.current = false;
    layoutLeasePumpRef.current?.reset();
    resizeCoordinatorRef.current?.reset();
    deferredConnectionRef.current?.cancel();
    connectionQueueRef.current?.cancelPending();
    appliedSequenceRef.current = null;
    pendingShellStateRef.current = null;
    activeAttachmentRef.current = null;
    resumableAttachmentRef.current = null;
    closeChannel();
    stateRef.current = INITIAL_STATE;
    setState(INITIAL_STATE);
  }, [abortManualReconnect, cancelInput, cancelPendingHistory, closeChannel, resetRecovery]);

  const requestResizeControl = useCallback(async (acquire: boolean) => {
    const attachment_id = activeAttachmentRef.current;
    if (!attachment_id || stateRef.current.phase !== "attached") throw new LocalizedError("pane.attach_to_request_resize");
    const follow = acquire && (follow_when_owned_ref.current ?? resizeWithWindowRef.current);
    resizeWithWindowRef.current = follow;
    if (!follow) resizeCoordinatorRef.current?.stop();
    setState((current) => ({ ...current, resize_control_desired: acquire,
      resize_with_window: follow, message: null }));
    layoutLeasePumpRef.current?.schedule({ attachment_id, generation: generationRef.current, acquire });
  }, []);
  const resize_actions = useRef<{ toggleResizeWithWindow(initial_size?: TerminalSize): Promise<void> }>({ toggleResizeWithWindow: async () => {} });

  useEffect(() => registerAttachmentControl({
    attachmentId: () => activeAttachmentRef.current,
    session: () => stateRef.current.session,
    connection: () => stateRef.current,
    layoutOwned: () => stateRef.current.phase === "attached" && layoutLeaseOwnedRef.current,
    layoutLease: () => stateRef.current.phase === "attached" ? stateRef.current.layout_lease : null,
    resizeWithWindow: () => stateRef.current.resize_with_window,
    requestResizeControl,
    toggleResizeWithWindow: (initial_size) => resize_actions.current.toggleResizeWithWindow(initial_size),
    enqueueViewportResize: queueResize,
    suspendViewportResize: () => resizeCoordinatorRef.current!.suspend(),
    proposeViewportSize: () => {
      const proposed = view_resize_ref.current && stateRef.current.phase === "attached" ? rendererRef.current?.proposeDimensions() : null;
      return proposed ? terminalSize(proposed.columns, proposed.rows) : null;
    },
    resizeDivider: async (divider, request_id) => {
      const attachment_id = activeAttachmentRef.current;
      if (!attachment_id || stateRef.current.phase !== "attached" || !layoutLeaseOwnedRef.current) {
        throw new LocalizedError("pane.resize_control_required");
      }
      await resizeAttachmentDivider({ attachment_id, request_id, ...divider });
    },
    resizePane: async (terminal_id, direction, amount, request_id) => {
      const attachment_id = activeAttachmentRef.current;
      if (!attachment_id || stateRef.current.phase !== "attached" || !layoutLeaseOwnedRef.current) {
        throw new LocalizedError("pane.resize_control_required");
      }
      await resizeAttachmentPane({ attachment_id, terminal_id, direction, amount, request_id });
    },
    setViewZoom: async (terminal_id) => {
      const attachment_id = activeAttachmentRef.current;
      if (!attachment_id || stateRef.current.phase !== "attached" || !layoutLeaseOwnedRef.current) {
        throw new LocalizedError("pane.zoom_control_required");
      }
      await setAttachmentViewZoom({ attachment_id, terminal_id });
    },
    reconnect: async (expected_id) => {
      if (activeAttachmentRef.current !== expected_id) return null;
      abortManualReconnect();
      await reconnectCurrent(true);
      const replacement = activeAttachmentRef.current;
      return replacement !== expected_id ? replacement : null;
    },
    reset: resetAfterDaemonRestart,
  }), [abortManualReconnect, reconnectCurrent, resetAfterDaemonRestart, requestResizeControl]);

  useEffect(() => { publishLayoutOwnerChange(); }, [state.phase, state.error_code, state.attachment_id, state.session, state.layout_lease.held, state.layout_lease.owned_by_client, state.resize_with_window]);

  const handleInput = useCallback((data: Uint8Array, terminal_reply = false) => {
    if (!terminal_reply && data.length && inputPumpRef.current) requestDelivery("stream");
    const result = inputPumpRef.current?.push(data, terminal_reply);
    if (!result || result === "accepted") return;
    setState((current) => ({
      ...current,
      message_kind: "input_rejected",
      message: message(result === "too_large" ? "attachment.input_too_large" : "attachment.input_queue_full"),
    }));
  }, [requestDelivery, setState]);

  // A delayed "Release input" must never turn into a request to take input
  // or run on a connection that replaced the one shown in the footer.
  const input_owner = state.input_lease.owned_by_client;
  const input_control = state.input_lease.input_control;
  const input_attachment = state.attachment_id;
  const toggleInputLease = useCallback(
    async (decision?: InputDecision) => {
      const attachmentId = activeAttachmentRef.current;
      const generation = generationRef.current;
      const current = stateRef.current;
      if (!attachmentId || attachmentId !== input_attachment || current.phase !== "attached" ||
        current.input_lease.owned_by_client !== input_owner || current.input_lease.input_control !== input_control ||
        current.input_lease_request?.status === "pending") {
        return;
      }
      const incoming = input_control?.pending;
      if (incoming) {
        const response = decision ?? (incoming.by_client ? "cancel" : "decline");
        if (response === "cancel" ? !incoming.by_client : !input_owner) return;
        try {
          await respondAttachmentInput({ attachment_id: attachmentId, request_id: incoming.request_id, decision: response });
        } catch (error) {
          if (generation === generationRef.current && stateRef.current.input_lease.input_control === input_control) {
            setFailure(error);
          }
        }
        return;
      }
      if (decision || (input_control?.borrowed && !input_control.borrowed.lent_by_client && !input_owner)) return;
      const acquire = !input_owner;
      const request = { attachment_id: attachmentId, lease: "input" as const };
      const pending = { status: "pending", acquire } as const;
      if (!acquire) cancelInput();
      setState({ ...current, input_lease_request: pending,
        input_lease: acquire ? current.input_lease : { ...current.input_lease, owned_by_client: false },
        ...(current.message_kind === "input" ? { message: null, message_kind: null } : {}) });
      try {
        if (acquire) {
          await acquireAttachmentLease(request);
        } else {
          await releaseAttachmentLease(request);
        }
      } catch (error) {
        if (
          generation === generationRef.current &&
          attachmentId === activeAttachmentRef.current &&
          stateRef.current.input_lease_request === pending
        ) {
          setFailure(error);
        }
      }
    },
    [cancelInput, input_attachment, input_owner, input_control, setFailure, setState],
  );

  const toggleResizeWithWindow = useCallback(async (initial_size?: TerminalSize) => {
    const attachmentId = activeAttachmentRef.current;
    const generation = generationRef.current;
    if (!attachmentId) {
      return;
    }

    if (resizeWithWindowRef.current) {
      resizeWithWindowRef.current = false;
      resizeCoordinatorRef.current?.stop();
      setState((current) => ({
        ...current,
        resize_with_window: false,
        message: null, message_kind: null,
      }));
      return;
    }

    const proposed = initial_size ?? (view_resize_ref.current ? renderer?.proposeDimensions() : null);
    if (!proposed) {
      setState((current) => ({
        ...current,
        message_kind: "layout",
        message: message("attachment.viewport_unready"),
      }));
      return;
    }

    const requestedSize = initial_size ?? terminalSize(proposed.columns, proposed.rows);
    resizeWithWindowRef.current = true;
    queueResize(requestedSize);
    setState((current) => ({
      ...current,
      resize_with_window: true,
      resize_control_desired: true,
      message: null, message_kind: null,
    }));

    if (layoutLeaseOwnedRef.current && !layoutLeasePumpRef.current?.hasScheduledIntent(attachmentId, generation, false)) {
      resizeCoordinatorRef.current?.setEnabled(true);
    } else {
      layoutLeasePumpRef.current?.schedule({ attachment_id: attachmentId, generation, acquire: true });
    }
  }, [queueResize, renderer]);
  resize_actions.current.toggleResizeWithWindow = toggleResizeWithWindow;

  // A sibling or saved SSH alias in this window can own the shared layout.
  // Keep this attachment's actual leases, but do not report a remote-owner
  // warning when resize operations already route to that local owner.
  const visible_state = useMemo(() => state.phase === "attached" && local_layout_owned && isResizeControlNotice(state.message)
    ? { ...state, message: null } : state, [local_layout_owned, state]);

  return {
    state: visible_state,
    has_cached_content: state.has_applied_content || renderer?.hasContent?.() === true,
    connection_attempt: connection_attempt.current,
    connect,
    reconnect,
    reconnectOnInteraction,
    cancelPendingConnection,
    detach,
    resetAfterDaemonRestart,
    handleInput,
    toggleInputLease,
    toggleResizeWithWindow,
    requestResizeControl,
  };
}
