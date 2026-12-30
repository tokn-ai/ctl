import type { PaneUpdate } from "../../features/terminal/TabActivityContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { useLocale } from "../../features/i18n/LocaleContext";
import { usePaneDimming } from "../../features/terminal/TerminalAppearanceContext";
import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { ComponentProps, ReactNode } from "react";
import { createPortal } from "react-dom";
import { useAttachment } from "../../features/attachment/useAttachment";
import { resizeControlHint, useResizeControl } from "../../features/attachment/useResizeControl";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { usePaneNewTab } from "../../features/commands/usePaneNewTab";
import { keybindingText } from "../../features/commands/keybindings";
import { resizeSessionPane, setSessionViewZoom, subscribePaneDepartures, subscribeSessionViews } from "../../features/attachment/componentActions";
import { useAttachmentNotifications } from "../../features/notifications/useAttachmentNotifications";
import { useNotificationEnvironment } from "../../features/notifications/NotificationContext";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { adjacentPane, paneRect, swapPanes, tiledPanes } from "../../features/terminal/viewLayout";
import { NO_EXITED_PANES, useSessionViewCache, type ViewObservation } from "../../features/terminal/useSessionViewCache";
import { useViewportPosition } from "../../features/terminal/useViewportPosition";
import { retainedPanes } from "../../features/terminal/retainedPanes";
import { useSplitFocus } from "../../features/terminal/useSplitFocus";
import { useSessionFind } from "../../features/terminal/useSessionFind";
import { paneKey, type PaneFocusRequest } from "../../features/terminal/terminalLocation";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { AT_LATEST_OUTPUT } from "../../features/terminal/latestOutput";
import { sessionKey } from "../../features/targets/targets";
import { sameShellHost } from "../../features/sessions/shellFolders";
import { useFocusedPane, type FocusedPane, type PaneReporter } from "../../features/terminal/useFocusedPane";
import { errorCode, localizedErrorText } from "../../lib/errors";
import { terminalPaneTitle } from "../../lib/shellState";
import { editPane, sessionView } from "../../lib/tauri";
import { FloatingPaneHandles } from "./FloatingPaneHandles";
import { PaneArrangement, type PaneManagement } from "./PaneArrangement";
import type { AttachmentViewState, PaneAction, ResizeDirection, SessionSummary, SessionView, ShellStateSummary, ViewAction } from "../../lib/types";
import { PaneActions } from "./PaneActions";
import { paneEditShortcuts } from "./paneEditShortcuts";
import { PanePicker, type PanePickerControl } from "./PanePicker";
import { PaneTerminationDialog, type PaneTerminationControl } from "./PaneTerminationDialog";
import { Icon } from "../ui/Icon";
import { focusMovedFrom } from "../ui/controlFocus";
import { TerminalSurface } from "./TerminalSurface";
import { useTerminalContextMenu } from "./TerminalContextMenu";
import { guardButtonPress, suppressKeyRepeats } from "../ui/keyRelease";
import { TerminalFind } from "./TerminalFind";
import { PaneOverlays } from "./PaneOverlays";
import { observePaneClicks, observePaneClipping, observePaneResize, panePixelRect, revealPaneOutput } from "./paneViewport";
import { LatestOutputButton } from "./LatestOutputButton";
import { SessionBanner } from "./SessionBanner";
import { ViewDividers } from "./ViewDividers";
import "./sessionView.css";
import { resolvePrefix } from "../../features/commands/prefixKeymap";
import { TerminalPrefixHints } from "./TerminalPrefixHints";
import { useTerminalPrefix } from "../../features/commands/useTerminalPrefix";
import type { KeybindingsDocument } from "../../lib/types";
import { localizeCommand, type AppCommand, type CommandArguments, type Keybinding, type ShortcutPlatform } from "../../features/commands/types";

type SurfaceProps = ComponentProps<typeof TerminalSurface>;
type PaneDismissal = { terminal_id?: string };
type RegisterPickerShell = (id: string, shell: ShellStateSummary) => () => void;
type PaneInput = {
  key: string;
  owned: boolean;
  request?: AttachmentViewState["input_lease_request"];
  toggle(): void;
};
const noLatestOutputSubscription = () => () => {};
const atLatestOutput = () => AT_LATEST_OUTPUT;
const focus_directions = [
  { id: COMMAND_IDS.focusPaneLeft, direction: "left" },
  { id: COMMAND_IDS.focusPaneRight, direction: "right" },
  { id: COMMAND_IDS.focusPaneUp, direction: "up" },
  { id: COMMAND_IDS.focusPaneDown, direction: "down" },
] as const;

function focusPaneInput(pane: HTMLElement | undefined, { resume = true, reveal = false, renderer }: {
  resume?: boolean;
  reveal?: boolean;
  renderer?: XtermRenderer | null;
} = {}) {
  if (!pane?.isConnected || pane.closest("[hidden], [inert]") || pane.style.visibility === "hidden") return;
  const find = resume ? pane.querySelector<HTMLInputElement>(".terminal-find-bar input") : null;
  if (reveal) {
    // An expanded split can span both edges of the viewport. In that case
    // scrollIntoView(nearest) leaves the cursor off screen.
    const viewport = pane.closest<HTMLElement>(".view-viewport");
    const cursor = !find && renderer?.liveCursorRect();
    if (viewport && cursor) revealPaneOutput(viewport, pane, cursor);
    else pane.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }
  const input = Array.from(pane.querySelectorAll<HTMLTextAreaElement>("textarea:not(:disabled)"))
    .find((element) => !element.closest("[hidden], [inert]"));
  const target = find ?? input ?? pane.querySelector<HTMLElement>(".session-banner button:not(:disabled)") ?? pane;
  target.focus({ preventScroll: true });
  if (document.activeElement !== target) pane.focus({ preventScroll: true });
}

interface Props extends SurfaceProps {
  controls_container?: HTMLElement | null;
  center_canvas?: boolean;
  session: SessionSummary | null;
  selected_session_key?: string | null;
  focus_request?: PaneFocusRequest | null;
  pane_picker?: PanePickerControl;
  pane_termination?: PaneTerminationControl;
  pane_management?: PaneManagement;
  open_session_keys?: ReadonlySet<string>;
  shell_state?: ShellStateSummary | null;
  renderer?: XtermRenderer | null;
  input_request?: AttachmentViewState["input_lease_request"];
  input_feedback?: DisplayText | null;
  on_toggle_input?(): void;
  on_select_terminal(session: SessionSummary, focus_on_connect?: boolean): Promise<void>;
  on_promoted(session: SessionSummary): Promise<void>;
  prefix_settings?: { document: KeybindingsDocument; bindings: ReadonlyMap<string, Keybinding>; platform: ShortcutPlatform };
  shortcuts_enabled?: boolean;
  input_enabled?: boolean;
  input_blocked?: boolean;
  pane_visible?: boolean;
  on_command?(id: string, args?: CommandArguments): void;
  on_pane_commands?(commands: AppCommand[]): void;
  on_live_output?(session_key: string, update: PaneUpdate): void;
  on_focused_pane?: PaneReporter;
  on_view?(session: SessionSummary, view: SessionView): void;
}

export function SessionViewSurface({
  controls_container, center_canvas, session, selected_session_key, focus_request, pane_picker, pane_termination, pane_management, open_session_keys,
  shell_state, renderer, input_owned, input_request, input_feedback, on_toggle_input,
  on_select_terminal, on_promoted, prefix_settings, shortcuts_enabled = true, input_enabled = true,
  input_blocked = false, pane_visible = true, on_command, on_pane_commands, on_live_output, on_focused_pane, on_view, ...surface
}: Props) {
  const { t, locale, formatText } = useLocale();
  const { dim_inactive } = usePaneDimming();
  const key = session ? sessionKey(session) : "";
  const selected_key = selected_session_key === undefined ? key : selected_session_key;
  const on_view_ref = useRef(on_view);
  on_view_ref.current = on_view;
  const [viewport, setViewport] = useState<HTMLDivElement | null>(null);
  const [controls_host, setControlsHost] = useState<HTMLDivElement | null>(null);
  const [cell, setCell] = useState({ width: 8, height: 16 });
  useLayoutEffect(() => {
    renderer?.setViewport(viewport);
    if (!renderer || !viewport) return;
    const stop = renderer.observeCellDimensions((next) => {
      setCell((previous) => previous.width === next.width && previous.height === next.height ? previous : next);
    });
    return () => { stop(); renderer.setViewport(null); };
  }, [renderer, viewport]);
  const canvas_element = useRef<HTMLDivElement>(null);
  const primary_element = useRef<HTMLDivElement>(null);
  const pending_focus = useRef<{ request: PaneFocusRequest; source: Element | null } | null>(null);
  const pane_elements = useRef(new Map<string, HTMLDivElement>());
  const [pane_renderers, setPaneRenderers] = useState(new Map<string, XtermRenderer>());
  const registerPaneRenderer = useCallback((pane_key: string, owner: XtermRenderer) => {
    setPaneRenderers((previous) => new Map(previous).set(pane_key, owner));
    return () => setPaneRenderers((previous) => {
      if (previous.get(pane_key) !== owner) return previous;
      const next = new Map(previous);
      next.delete(pane_key);
      return next;
    });
  }, []);
  const [secondary_input, setSecondaryInput] = useState<PaneInput | null>(null);
  const pane_inputs = useRef(new Map<string, (data: Uint8Array) => void>());
  const primary_input = useRef({ enabled: input_enabled, on_input: surface.onInput });
  primary_input.current.on_input = surface.onInput;
  const handlePrimaryInput = useCallback((data: Uint8Array) => {
    if (primary_input.current.enabled) primary_input.current.on_input(data);
  }, []);
  const [view_observation, setViewObservation] = useState<ViewObservation | null>(null);
  const observed_view = view_observation?.session_key === key ? view_observation : null;
  const { current_view, ended_ids, focused_id, previous_id, setFocusedId, updateBackground, rendered_views } =
    useSessionViewCache(key, session, observed_view, open_session_keys);
  const primary_ended = useRef(false);
  primary_ended.current = surface.phase === "ended" || !!surface.ended_message;
  const connected = surface.phase === "attached" || primary_ended.current;
  // The primary can exit without a layout update adding it to ended_ids.
  // Neither kind of retained layout can refresh when its tab is reselected.
  const view = observed_view?.view ?? (primary_ended.current || ended_ids.size ? current_view : null);
  const restored_pan = useViewportPosition(
    viewport, pane_visible ? key : "", current_view?.view_id ?? session?.view_id, open_session_keys,
  );
  const ended_ref = useRef(ended_ids);
  ended_ref.current = ended_ids;
  const view_ref = useRef(current_view);
  view_ref.current = current_view;
  const reportView = (next: SessionView | null) => {
    const owner = session_ref.current;
    if (owner && next?.session_id === owner.session_id) on_view_ref.current?.(owner, next);
  };
  const acceptsView = (next: SessionView) => {
    const previous = view_ref.current;
    return next.session_id === session_ref.current?.session_id &&
      (previous?.view_id !== next.view_id || BigInt(next.revision) >= BigInt(previous.revision));
  };
  const storeView = (next: SessionView | null, exits = NO_EXITED_PANES) => {
    if (next && !acceptsView(next)) return false;
    const owner = session_ref.current;
    if (!exits.size) reportView(next);
    view_ref.current = next;
    ended_ref.current = exits;
    setViewObservation(owner ? { session_key: sessionKey(owner), view: next, ended_ids: exits } : null);
    return true;
  };
  function markEnded(ids: string[]) {
    if (ids.every((id) => ended_ref.current.has(id))) return;
    storeView(view_ref.current, new Set([...ended_ref.current, ...ids]));
  }
  function observeView(next: SessionView | null) {
    if (next && !acceptsView(next)) return;
    const retained = retainedPanes(view_ref.current, next);
    if (!retained) return storeView(next);
    reportView(next);
    storeView(retained.view, retained.ended_ids);
  }
  const [error, setError] = useState<DisplayText | null>(null);
  const [refresh_attempt, setRefreshAttempt] = useState(0);
  const notifications = useNotificationEnvironment()?.store;
  const [busy, setBusy] = useState(false);
  const [arranging, setArranging] = useState<{ view: SessionView; id?: string; configure_bounds?: boolean } | null>(null);
  const busy_ref = useRef(false);
  const resize_worker = useRef<{
    generation: number;
    pending: { terminal_id: string; direction: ResizeDirection; amount: number }[];
  } | null>(null);
  const pane_detachers = useRef(new Map<string, () => Promise<void>>());
  const session_ref = useRef(session);
  session_ref.current = session;
  const open_keys = useRef(open_session_keys);
  open_keys.current = open_session_keys;
  const notifyActionFailure = useCallback((detail: DisplayText, id = "pane.operation_failed") => {
    notifications?.notify(`pane_action:${key}:${id}`, { severity: "error", title: message(id), source: session?.name ?? message("session.terminal"), message: detail });
  }, [notifications, key, session?.name]);
  const generation = useRef(0);
  const sequence = useRef(0);
  const select_ref = useRef(on_select_terminal);
  select_ref.current = on_select_terminal;

  useEffect(() => {
    setArranging(null);
    setViewObservation((previous) => previous?.session_key === key ? previous : null);
    setError(null);
    busy_ref.current = false;
    setBusy(false);
  }, [key]);

  useEffect(() => subscribeSessionViews((event) => {
    const next = event.view;
    if (!next || event.session.session_id !== next.session_id) return;
    const owner_key = sessionKey(event.session);
    if (session_ref.current && owner_key === sessionKey(session_ref.current)) {
      ++sequence.current;
      observeView(next);
    } else updateBackground(owner_key, next);
  }), [updateBackground]);

  useEffect(() => {
    if (!resize_worker.current) return;
    resize_worker.current = null;
    busy_ref.current = false;
    setBusy(false);
  }, [key, connected, surface.phase, surface.ended_message, ended_ids]);

  useEffect(() => {
    const current = ++generation.current;
    if (!key || !connected) return;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      const root = session_ref.current;
      if (!root) return;
      if (busy_ref.current || primary_ended.current || ended_ref.current.size > 0) { timer = setTimeout(() => void refresh(), 2000); return; }
      const request_sequence = ++sequence.current;
      try {
        const next = await sessionView(root.target, { kind: "get", session_id: root.session_id });
        if (generation.current !== current || request_sequence !== sequence.current) return;
        observeView(next);
        setError(null);

      } catch (failure) {
        if (generation.current === current && request_sequence === sequence.current) {
          if (errorCode(failure) === "session_not_found") {
            markEnded(view_ref.current?.terminals.map((terminal) => terminal.terminal_id) ?? [root.terminal_id ?? root.session_id]);
          } else setError(localizedErrorText(failure));
        }
      } finally {
        if (generation.current === current) timer = setTimeout(() => void refresh(), 2000);
      }
    }
    void refresh();
    return () => { generation.current++; clearTimeout(timer); };
  }, [key, connected, refresh_attempt]);

  const primary_size = `${session?.terminal_size.columns}:${session?.terminal_size.rows}`;
  const previous_size = useRef(primary_size);
  useEffect(() => {
    const changed = previous_size.current !== primary_size;
    previous_size.current = primary_size;
    if (!changed || !connected || busy_ref.current || primary_ended.current || ended_ref.current.size || !session) return;
    const current = generation.current;
    const request = ++sequence.current;
    void sessionView(session.target, { kind: "get", session_id: session.session_id }).then((next) => {
      if (generation.current === current && sequence.current === request) observeView(next);
    }).catch(() => { /* The periodic refresh reports connectivity errors. */ });
  }, [primary_size, connected, key]);

  // A tab can stay mounted after selection changes. Its pending Close must
  // never transfer focus or dismiss the newly selected session.
  const dismissal = useRef<PaneDismissal | null>(null);
  const [closing, setClosing] = useState<PaneDismissal | null>(null);
  const remote_id = session?.target.kind === "ssh" ? session.target.remote_info?.remote_id : undefined;
  useLayoutEffect(() => {
    setClosing(null);
    return () => { dismissal.current = null; };
  }, [key, selected_key, session?.view_id, session?.terminal_id, remote_id, pane_visible, surface.phase]);

  async function dismissPane(id: string | undefined) {
    if (!session || !pane_visible || key !== selected_key || dismissal.current) return;
    const source = document.activeElement;
    function keepOtherExits(next: SessionView | null) {
      const retained = id && retainedPanes(view_ref.current, next, id);
      if (!retained) return false;
      reportView(next);
      storeView(retained.view, retained.ended_ids);
      schedulePaneFocus(retained.view.panes[0]?.terminal_id, source);
      return true;
    }
    const display = view_ref.current;
    if ((!display && surface.phase !== "ended") || display?.terminals.every(({ terminal_id }) =>
      ended_ref.current.has(terminal_id) || (terminal_id === session.terminal_id && primary_ended.current))) {
      if (!keepOtherExits(null)) surface.on_dismiss?.();
      return;
    }
    const request = { terminal_id: id };
    dismissal.current = request;
    setClosing(request);
    try {
      const next = await sessionView(session.target, { kind: "get", session_id: session.session_id });
      if (dismissal.current !== request || (next && !acceptsView(next))) return;
      if (keepOtherExits(next)) return;
      if (!next?.terminals.length) {
        surface.on_dismiss?.();
        return;
      }
      if (!storeView(next)) return;
      if (id === session.terminal_id || !next.terminals.some((terminal) => terminal.terminal_id === session.terminal_id)) {
        const first = next.terminals[0];
        await pane_detachers.current.get(paneKey(key, first.terminal_id))?.();
        if (dismissal.current !== request || view_ref.current?.view_id !== next.view_id ||
            !view_ref.current.terminals.some((terminal) => terminal.terminal_id === first.terminal_id)) return;
        await select_ref.current({ ...session, ...first, name: session.name, view_id: next.view_id });
      } else if (focused === id && !next.panes.some((pane) => pane.terminal_id === id)) {
        schedulePaneFocus(next.zoomed_terminal_id ?? next.panes[0]?.terminal_id, source);
      }
    } catch (failure) {
      if (dismissal.current !== request) return;
      if (errorCode(failure) === "session_not_found") {
        if (!keepOtherExits(null)) surface.on_dismiss?.();
      } else notifyActionFailure(localizedErrorText(failure), "pane.close_failed");
    } finally {
      if (dismissal.current === request) {
        dismissal.current = null;
        setClosing(null);
      }
    }
  }

  async function finishMove(owner: SessionSummary, moved: SessionView, source: Element | null) {
    const terminal = moved.terminals[0];
    try {
      await on_promoted({ ...owner, ...terminal, name: moved.session_name, session_id: moved.session_id, view_id: moved.view_id });
    } catch (failure) {
      // The move already happened. The original tab still needs its survivor.
      notifyActionFailure(localizedErrorText(failure), "pane.promote_save_failed");
    }
    const still_open = () => canvas_element.current && (!open_keys.current || open_keys.current.has(key));
    if (!still_open()) return;
    const remaining = await sessionView(owner.target, { kind: "get", session_id: owner.session_id });
    if (!still_open() || !remaining || remaining.session_id !== owner.session_id || remaining.view_id !== current_view?.view_id ||
        !remaining.terminals.length || remaining.terminals.some((item) => item.terminal_id === terminal.terminal_id)) return;

    // A view event can put the moved terminal in its new session before
    // the command returns. Keep this operation bound to the original tab.
    const first = remaining.terminals[0];
    const replacement = owner.terminal_id === terminal.terminal_id
      ? { ...owner, ...first, name: remaining.session_name, view_id: remaining.view_id } : undefined;
    const same_owner = session_ref.current && sessionKey(session_ref.current) === key;
    if (same_owner) {
      if (!storeView(remaining)) return;
    } else updateBackground(key, remaining, { primary: replacement });

    if (replacement) {
      await pane_detachers.current.get(paneKey(key, first.terminal_id))?.();
      await on_select_terminal(replacement, !focusMovedFrom(source));
    } else if (same_owner) {
      schedulePaneFocus(remaining.zoomed_terminal_id ?? remaining.panes[0]?.terminal_id, source);
    }
  }

  async function refreshPlacement(owner: SessionSummary, source: SessionView, id: string, removed: boolean, external = false) {
    const owner_key = sessionKey(owner);
    const remaining = await sessionView(owner.target, { kind: "get", session_id: owner.session_id })
      .catch((failure) => {
        if (errorCode(failure) === "session_not_found" && removed) return null;
        throw failure;
      });
    if (open_keys.current && !open_keys.current.has(owner_key)) return;
    const selected = session_ref.current && sessionKey(session_ref.current) === owner_key;
    if (!remaining) {
      if (removed) await pane_management?.on_empty(owner);
      return;
    }
    if (remaining.view_id !== source.view_id || BigInt(remaining.revision) < BigInt(source.revision)) return;
    if (external && remaining.terminals.some((terminal) => terminal.terminal_id === id)) return;
    const first = remaining.terminals[0];
    const replacement = !remaining.terminals.some((terminal) => terminal.terminal_id === owner.terminal_id)
      ? { ...owner, ...first, name: remaining.session_name, view_id: remaining.view_id } : undefined;
    if (selected) {
      ++sequence.current;
      // An ordinary exit concurrent with the move still has a final screen.
      const retained = removed && retainedPanes(view_ref.current, remaining, id);
      if (retained) {
        reportView(remaining);
        storeView(retained.view, retained.ended_ids);
        return;
      }
      if (!storeView(remaining)) return;
    } else updateBackground(owner_key, remaining, { primary: replacement });
    if (replacement) {
      await pane_detachers.current.get(paneKey(owner_key, first.terminal_id))?.();
      await select_ref.current(replacement, Boolean(selected));
    } else if (selected && !external) {
      const target = remaining.panes.find((pane) => pane.terminal_id === id) ?? remaining.panes[0];
      if (target) schedulePaneFocus(target.terminal_id);
    }
  }

  const onDeparture = useEffectEvent((previous: SessionSummary) => {
    if (!pane_management || !previous.terminal_id) return;
    const owner_key = sessionKey(previous);
    const entry = rendered_views.get(owner_key);
    if (!entry || (owner_key === key && busy_ref.current)) return;
    if (previous.view_id && previous.view_id !== entry.view.view_id) return;
    if (!entry.view.terminals.some((item) => item.terminal_id === previous.terminal_id)) return;
    void refreshPlacement(entry.session, entry.view, previous.terminal_id, true, true)
      .catch((failure) => notifyActionFailure(localizedErrorText(failure)));
  });
  useEffect(() => subscribePaneDepartures(onDeparture), []);

  async function applyPlacement(id: string, action: PaneAction, source: SessionView, destination?: SessionView) {
    if (!session || !pane_management || busy_ref.current || key !== selected_key) return;
    setArranging(null);
    const owner = session;
    busy_ref.current = true;
    setBusy(true);
    ++sequence.current;
    try {
      const receipt = await editPane(owner.target, id, action, source, destination);
      if (receipt.undo) pane_management.on_close(owner, receipt);
      const moved = receipt.session_id !== owner.session_id;
      if (moved) {
        const target = await sessionView(owner.target, { kind: "get", session_id: receipt.session_id });
        if (target) {
          const dest = { ...owner, ...target.terminals[0], session_id: target.session_id, name: target.session_name, view_id: target.view_id };
          updateBackground(sessionKey(dest), target);
          on_view_ref.current?.(dest, target);
        }
      }
      await refreshPlacement(owner, source, id, moved || !!receipt.undo);
    } catch (failure) {
      notifyActionFailure(localizedErrorText(failure));
      setRefreshAttempt((previous) => previous + 1);
    } finally {
      if (session_ref.current && sessionKey(session_ref.current) === key) {
        busy_ref.current = false;
        setBusy(false);
      }
    }
  }

  async function mutate(action: ViewAction) {
    if (!session || busy_ref.current) return;
    const source = document.activeElement;
    busy_ref.current = true;
    const current = generation.current;
    ++sequence.current;
    setBusy(true);
    try {
      const next = await sessionView(session.target, action);
      // The exit event retains the final pane until the user dismisses it.
      if (action.kind === "kill_terminal") return;
      if (action.kind === "promote" && next) {
        try {
          await finishMove(session, next, source);
        } catch (failure) {
          notifyActionFailure(localizedErrorText(failure), "pane.refresh_failed");
        }
        return;
      }
      if (current === generation.current) {
        ++sequence.current;
        if (next?.session_id === session.session_id) {
          storeView(next);
          return next;
        }
        const refreshed = await sessionView(session.target, { kind: "get", session_id: session.session_id });
        if (current === generation.current) storeView(refreshed);
      }
    } catch (failure) {
      if (action.kind === "promote" && current === generation.current) schedulePaneFocus(action.terminal_id, source);
      notifyActionFailure(localizedErrorText(failure), action.kind === "kill_terminal" ? "pane.terminate_failed" : action.kind === "promote" ? "pane.promote_failed" : action.kind === "split" ? "pane.split_failed" : "pane.layout_failed");
    } finally {
      if (current === generation.current) {
        busy_ref.current = false;
        setBusy(false);
      }
    }
  }

  const primary_id = session?.terminal_id;
  const panes = useMemo(() => current_view?.panes.map(paneRect) ?? [], [current_view?.panes]);
  const primary_rect = panes.find((pane) => pane.terminal_id === primary_id);
  // The primary can be dismissed before its siblings. Keep those secondary
  // renderers mounted until the final exit is dismissed and takeover is safe.
  const primary_hidden = !!current_view && !!primary_id && !primary_rect;
  const layers = current_view?.layout.kind === "layers" ? current_view.layout : null;
  const takeover_id = primary_hidden && !layers?.detached.includes(primary_id) && !ended_ids.size
    ? current_view.terminals[0]?.terminal_id
    : null;
  const active_zoom = panes.some((pane) => pane.terminal_id === current_view?.zoomed_terminal_id) ? current_view!.zoomed_terminal_id : null;
  const focused = active_zoom ?? focused_id ?? panes[0]?.terminal_id ?? (primary_hidden ? undefined : primary_id);
  function paneRenderer(id: string | null | undefined) {
    return id === primary_id ? renderer : id ? pane_renderers.get(paneKey(key, id)) : undefined;
  }
  const active_renderer = paneRenderer(focused);
  const active_renderer_ref = useRef(active_renderer);
  active_renderer_ref.current = active_renderer;
  const visible_renderer = pane_visible && session && selected_key === key ? active_renderer ?? undefined : undefined;
  const can_find = !!visible_renderer;
  const latest_output = useSyncExternalStore(
    active_renderer?.subscribeLatestOutput ?? noLatestOutputSubscription,
    active_renderer?.getLatestOutputStatus ?? atLatestOutput,
  );
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const pane = focused ? pane_elements.current.get(focused) : primary_element.current;
    setClipped(false);
    if (!can_find || !viewport || !pane) return;
    return observePaneClipping(viewport, pane, setClipped);
  }, [can_find, viewport, focused, key]);
  const can_jump = can_find && (latest_output.above_latest || clipped);
  const show_latest = can_find && latest_output.above_latest && input_enabled;
  const find = useSessionFind({
    session_key: key, session_view_id: session?.view_id, terminal_id: focused, open_session_keys, views: rendered_views,
  });
  const active_find = can_find && !!find.draft;
  useLayoutEffect(() => {
    if (!can_find || !active_renderer || !viewport || active_find || latest_output.above_latest) return;
    const pane = focused ? pane_elements.current.get(focused) : primary_element.current;
    if (pane) return observePaneResize(viewport, pane, () => active_renderer.liveCursorRect());
  }, [can_find, active_renderer, viewport, focused, key, active_find, latest_output.above_latest]);
  const open_find = useRef<() => void>(() => {});
  open_find.current = () => {
    if (!can_find) return;
    if (active_find) {
      requestAnimationFrame(() => {
        const pane = focused ? pane_elements.current.get(focused) : primary_element.current;
        pane?.querySelector<HTMLInputElement>(".terminal-find-bar input")?.focus({ preventScroll: true });
      });
    } else {
      find.open();
    }
  };
  const jump_latest = useRef<() => void>(() => {});
  jump_latest.current = () => {
    if (!can_jump || !active_renderer) return;
    const pane = focused ? pane_elements.current.get(focused) : primary_element.current;
    find.close();
    active_renderer.clearFind();
    const cursor = latest_output.above_latest ? active_renderer.jumpToLatestOutput() : active_renderer.liveCursorRect();
    if (viewport && pane) revealPaneOutput(viewport, pane, cursor);
    requestAnimationFrame(() => {
      if (active_renderer_ref.current === active_renderer && pane?.isConnected &&
          !pane.closest("[hidden], [inert]") && pane.style.visibility !== "hidden") active_renderer.focus();
    });
  };
  const pane_overlays = (active_find || show_latest) && <PaneOverlays viewport={viewport} finding={active_find}>
    {active_find && active_renderer && find.draft &&
      <TerminalFind key={find.pane_key} renderer={active_renderer} draft={find.draft} on_dismiss={find.close} />}
    {show_latest && active_renderer && <LatestOutputButton renderer={active_renderer}
      new_output={latest_output.new_output} on_return={() => jump_latest.current()} />}
  </PaneOverlays>;
  const previous_zoom = useRef<{ key: string; view_id?: string; terminal_id: string } | null>(null);
  useEffect(() => {
    const previous = previous_zoom.current;
    previous_zoom.current = active_zoom ? { key, view_id: current_view?.view_id, terminal_id: active_zoom } : null;
    const restoring = previous?.key === key && previous.view_id === current_view?.view_id;
    const terminal_id = active_zoom ?? (restoring ? previous.terminal_id : null);
    if (!terminal_id) return;
    if (active_zoom) setFocusedId(active_zoom);
    const frame = requestAnimationFrame(() => {
      // A restored or shared zoom can arrive while browsing tabs or pane actions.
      const active = document.activeElement;
      const canvas = canvas_element.current;
      if (active !== document.body && active !== canvas && (!canvas?.contains(active) || !active?.closest(".view-pane"))) return;
      const pane = pane_elements.current.get(terminal_id);
      if (!pane || pane.dataset.active !== "true") return;
      if (active_zoom) focusPaneInput(pane);
      // Zoom moves the split to the canvas origin. Restore moves it back.
      // Only follow a live terminal, without leaving scrollback or Find.
      if (!pane.querySelector(".terminal-container:focus-within") || pane.querySelector(".terminal-find-bar")) return;
      const viewport = pane.closest<HTMLElement>(".view-viewport");
      const cursor = active_renderer_ref.current?.liveCursorRect();
      if (viewport && cursor) revealPaneOutput(viewport, pane, cursor);
    });
    return () => cancelAnimationFrame(frame);
  }, [active_zoom, key, current_view?.view_id]);

  // A layout refresh can reschedule the frame. Keep the focus origin from the
  // original request so a newer tab or sidebar selection still takes priority.
  useLayoutEffect(() => {
    pending_focus.current = focus_request ? { request: focus_request, source: document.activeElement } : null;
  }, [focus_request]);

  useEffect(() => {
    const pending = pending_focus.current;
    if (!focus_request || pending?.request !== focus_request || focus_request.session_key !== selected_key || focus_request.session_key !== key || !input_enabled) return;
    const resume = "active_pane" in focus_request;
    const terminal_id = resume ? focused : focus_request.terminal_id ?? active_zoom ?? primary_id;
    const view_known = observed_view !== null || (!connected && current_view !== null);
    const target_missing = view_known && !current_view?.panes.some((pane) => pane.terminal_id === terminal_id);
    // Wait for both the visible pane refs and notification-center focus restoration.
    const frame = requestAnimationFrame(() => {
      if (pending_focus.current !== pending) return;
      const canvas = canvas_element.current;
      if (!canvas || canvas.closest("[hidden], [inert]")) return;
      const pane = terminal_id ? pane_elements.current.get(terminal_id) : primary_element.current;
      // A background view refresh may supply a pane that hasn't mounted yet.
      if (!pane && terminal_id !== primary_id && terminal_id !== takeover_id && !target_missing) return;
      pending_focus.current = null;
      if (resume && focusMovedFrom(pending.source)) return;
      if (!pane || pane.hidden || pane.style.visibility === "hidden") {
        canvas.focus({ preventScroll: true });
        return;
      }
      setFocusedId(terminal_id ?? null);
      // scrollIntoView would undo a manual pan if the focused pane is only
      // partly visible. A deliberate pane or cursor selection still wins.
      const reveal = resume ? focus_request.reveal ?? (restored_pan.current ? "none" : "pane")
        : terminal_id === focused ? "pane" : "cursor";
      restored_pan.current = false;
      focusPaneInput(pane, {
        resume, reveal: reveal !== "none",
        renderer: reveal === "cursor" ? paneRenderer(terminal_id) : undefined,
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [active_zoom, connected, current_view, focus_request, focused, input_enabled, key, observed_view, primary_id, selected_key, takeover_id]);

  async function changeZoom(terminal_id: string | null): Promise<SessionView | null> {
    const baseline = view_ref.current;
    if (!session || !baseline || busy_ref.current) return null;
    const current = generation.current;
    busy_ref.current = true;
    ++sequence.current;
    setBusy(true);
    try {
      const next = await setSessionViewZoom(session, terminal_id, baseline);
      if (current !== generation.current) return null;
      ++sequence.current;
      storeView(next);
      // Another view update can overtake the owner's acknowledgement.
      // Focus/layout actions must use the latest confirmed revision as well.
      const confirmed = view_ref.current;
      return confirmed?.zoomed_terminal_id === terminal_id ? confirmed : null;
    } catch (failure) {
      notifyActionFailure(localizedErrorText(failure), "pane.zoom_failed");
      return null;
    } finally {
      if (current === generation.current) {
        busy_ref.current = false;
        setBusy(false);
      }
    }
  }
  const retained_ids = primary_ended.current && primary_id ? new Set(ended_ids).add(primary_id) : ended_ids;
  const focused_ended = focused ? retained_ids.has(focused) : primary_ended.current;
  const layout_live = connected && !primary_ended.current && !ended_ids.size;
  // A cached split can still be painted while the selected tab reconnects.
  // Wait for its own layout before using a pane's shell state.
  const layout_ready = view
    ? (!session?.view_id || session.view_id === view.view_id) && view.panes.some((pane) => pane.terminal_id === focused)
    : !current_view && !session?.view_id && !primary_id;
  const focused_pane = useRef<FocusedPane | null>(null);
  const reportFocusedPane = useCallback<PaneReporter>((pane) => {
    focused_pane.current = pane;
    on_focused_pane?.(pane);
  }, [on_focused_pane]);
  const report_pane = pane_visible && key === selected_key && connected && layout_ready && !takeover_id
    ? reportFocusedPane : undefined;
  useFocusedPane(focused === primary_id ? report_pane : undefined, session, shell_state, focused_ended ? "ended" : surface.phase);
  const split_visible = pane_visible && key === selected_key && !active_zoom && !takeover_id && panes.length > 1;
  useLayoutEffect(() => {
    if (!split_visible || !viewport || !input_enabled) return;
    return observePaneClicks(viewport, () => !!active_renderer_ref.current?.canRevealOnClick());
  }, [viewport, split_visible, input_enabled, key, current_view?.view_id, current_view?.revision]);
  // Keep numbers stable across resizes. A changed pane order invalidates the
  // choice, even when the server keeps the same view identifier.
  const can_navigate = split_visible && !!focused;
  const neighbors = useMemo(() => focus_directions.map(({ id, direction }) => ({
    id, direction, target: focused && panes.length > 1 ? adjacentPane(panes, focused, direction) : undefined,
  })), [panes, focused]);
  const can_select = !!pane_picker && can_navigate;
  const can_previous = can_navigate && !!previous_id;
  const can_edit = layout_live && Boolean(current_view && focused) && !busy;
  const can_split = can_edit && !layers?.floating.some((pane) => pane.terminal_id === focused);
  const resize_control = useResizeControl(session, null);
  const owns_layout = resize_control === "owned";
  const zoom_available = can_edit && pane_visible && layout_ready && key === selected_key &&
    !takeover_id && !input_blocked && (panes.length > 1 || !!active_zoom);
  const can_zoom = zoom_available && owns_layout;
  const can_switch_zoom = !!pane_picker && !!active_zoom && can_zoom && panes.length > 1;
  const pending = pane_termination?.pending;
  const ordered = useMemo(() => [...panes].sort((a, b) => a.top - b.top || a.left - b.left), [panes]);
  // A shared zoom choice belongs to this exact view. A local focus picker
  // can stay open while the same numbered panes are being resized.
  const picker_origin = can_select || can_switch_zoom ? JSON.stringify([key, current_view?.view_id,
    active_zoom && [active_zoom, current_view?.revision],
    ordered.map(({ terminal_id }) => [terminal_id, retained_ids.has(terminal_id)])]) : null;
  const open_picker = useRef<() => void>(() => {});
  open_picker.current = () => {
    if (can_select && picker_origin && !pane_picker?.origin) pane_picker?.show(picker_origin);
  };
  useLayoutEffect(() => {
    if (pane_picker?.origin && pane_picker.origin !== picker_origin) pane_picker.dismiss();
  }, [pane_picker, picker_origin]);
  const picker_open = !!picker_origin && pane_picker?.origin === picker_origin;
  // Subscribe to other panes only while picking. Background output should
  // never cause the workspace to render just to keep these labels current.
  const [secondary_shells, setSecondaryShells] = useState(new Map<string, ShellStateSummary>());
  const registerPickerShell = useCallback<RegisterPickerShell>((id, shell) => {
    setSecondaryShells((previous) => new Map(previous).set(id, shell));
    return () => setSecondaryShells((previous) => {
      if (previous.get(id) !== shell) return previous;
      const next = new Map(previous);
      next.delete(id);
      return next;
    });
  }, []);
  const picker_shells = picker_open && layout_ready ? new Map(secondary_shells) : undefined;
  if (primary_id && shell_state && surface.phase === "attached" && !retained_ids.has(primary_id)) {
    picker_shells?.set(primary_id, shell_state);
  }
  const picker = pane_picker && picker_open && current_view && focused &&
    <PanePicker panes={ordered} focused={focused} viewport={viewport} cell={cell} exited={retained_ids}
      zoom_size={can_switch_zoom ? current_view.canvas_size : undefined}
      shells={picker_shells}
      names={new Map(current_view.terminals.map((terminal) => [terminal.terminal_id, terminal.name]))}
      on_cancel={() => pane_picker.dismiss({ session_key: key, active_pane: true, reveal: "none" })}
      on_select={(terminal_id) => {
        if (view_ref.current !== current_view) { pane_picker.dismiss(); return; }
        if (can_switch_zoom) {
          // Keep input on the visible pane until the owner confirms the new zoom.
          pane_picker.dismiss({ session_key: key, active_pane: true, reveal: "none" });
          if (terminal_id !== active_zoom) void changeZoom(terminal_id);
          return;
        }
        pane_picker.dismiss(terminal_id === focused
          ? { session_key: key, active_pane: true, reveal: "cursor" }
          : { session_key: key, terminal_id });
      }} />;
  function moveToNewSession() {
    if (can_edit && focused && panes.length > 1) void mutate({ kind: "promote", terminal_id: focused, name: null });
  }
  // A cached view can still be visible during a tab change or reconnection.
  // The daemon accepts a terminal ID alone, so never retarget an open prompt.
  const can_terminate = can_split && !input_blocked && pane_visible && layout_ready && key === selected_key &&
    !takeover_id && view?.terminals.some((terminal) => terminal.terminal_id === focused);
  const requestTermination = pane_termination && !pending && can_terminate && view && input_enabled
    ? () => {
      // The primary shell may be in a different folder from the selected split.
      const pane = focused_pane.current;
      if (!pane || pane.session_key !== key || !focused || pane.terminal_id !== focused ||
          view_ref.current !== view || busy_ref.current) return;
      pane_termination.show({
        session_key: key, view_id: view.view_id, revision: view.revision, terminal_id: focused,
        label: terminalPaneTitle(pane.shell_state, locale),
      });
    } : undefined;
  const valid_target = can_terminate && pending && pending.session_key === key &&
    pending.view_id === view?.view_id && pending.revision === view.revision && pending.terminal_id === focused;
  useLayoutEffect(() => {
    if (pending && !valid_target) pane_termination?.dismiss();
  }, [pending, valid_target, pane_termination]);
  const control_hint = owns_layout ? undefined : t(resizeControlHint(resize_control) ?? "pane.attach_to_take_resize");
  const can_take_resize = zoom_available && resize_control === "available" && input_enabled && !!on_command;
  const zoom_hint = active_zoom && can_take_resize ? t("pane.restore_control_hint")
    : zoom_available ? control_hint : undefined;
  const zoom_title = active_zoom ? "pane.restore" : "pane.zoom";
  const focus_frame = useRef<number | null>(null);
  useEffect(() => () => {
    if (focus_frame.current !== null) cancelAnimationFrame(focus_frame.current);
    focus_frame.current = null;
  }, [key]);
  function schedulePaneFocus(terminal_id = focused, source = document.activeElement) {
    if (!terminal_id) return;
    const pane = pane_elements.current.get(terminal_id);
    if (focus_frame.current !== null) cancelAnimationFrame(focus_frame.current);
    // Return when the menu closes, independently of server latency. Respect
    // anyone who has already moved to a different control.
    focus_frame.current = requestAnimationFrame(() => {
      focus_frame.current = null;
      if (focusMovedFrom(source)) return;
      if (view_ref.current?.view_id !== current_view?.view_id || pane !== pane_elements.current.get(terminal_id)) return;
      focusPaneInput(pane, { reveal: terminal_id !== focused, renderer: paneRenderer(terminal_id) });
    });
  }
  const focus_previous = useRef<() => void>(() => {});
  focus_previous.current = () => {
    if (can_previous && !pane_picker?.origin) schedulePaneFocus(previous_id);
  };
  const focus_neighbor = useRef<(direction: ResizeDirection) => void>(() => {});
  focus_neighbor.current = (direction) => {
    if (!can_navigate || pane_picker?.origin) return;
    const target = neighbors.find((item) => item.direction === direction)?.target;
    if (target) schedulePaneFocus(target);
  };
  const toggle_zoom = useRef<() => Promise<void>>(async () => {});
  toggle_zoom.current = async () => {
    if (!zoom_available || !focused) return;
    schedulePaneFocus();
    await changeZoom(active_zoom ? null : focused);
  };
  const grid_panes = useMemo(() => current_view && layers?.floating.length ? tiledPanes(current_view) : panes, [current_view, layers, panes]);
  const can_resize = layout_live && grid_panes.length > 1 && grid_panes.some((pane) => pane.terminal_id === focused) &&
    (!busy || resize_worker.current !== null);
  const resize_focused = useRef<(direction: ResizeDirection, amount: number) => void>(() => {});
  resize_focused.current = (direction, amount) => {
    if (!can_resize || !focused || !session || busy_ref.current && !resize_worker.current) return;
    const running = resize_worker.current;
    const worker = running ?? { generation: generation.current, pending: [] };
    const last = worker.pending[worker.pending.length - 1];
    if (last?.terminal_id === focused && last.direction === direction) last.amount = Math.min(65535, last.amount + amount);
    else if (worker.pending.length < 128) worker.pending.push({ terminal_id: focused, direction, amount });
    if (running) return;
    resize_worker.current = worker;
    busy_ref.current = true;
    ++sequence.current;
    setBusy(true);
    void (async () => {
      const is_current = () => resize_worker.current === worker && worker.generation === generation.current;
      try {
        while (is_current() && worker.pending.length) {
          const action = worker.pending.shift()!;
          const next = await resizeSessionPane(session, action.terminal_id, action.direction, action.amount);
          if (!is_current()) return;
          ++sequence.current;
          storeView(next);
        }
      } catch (failure) {
        if (is_current()) {
          worker.pending = [];
        }
        notifyActionFailure(localizedErrorText(failure), "pane.resize_failed");
      } finally {
        if (resize_worker.current === worker) {
          resize_worker.current = null;
          busy_ref.current = false;
          setBusy(false);
        }
      }
    })();
  };
  const split_focus = useSplitFocus(key, view, focused,
    pane_visible && key === selected_key && input_enabled && layout_live && !takeover_id,
    focus_request);
  const split_focused = useRef<(axis: "horizontal" | "vertical") => Promise<void>>(async () => {});
  split_focused.current = async (axis) => {
    if (!can_split || !focused || !session || !current_view || busy_ref.current) return;
    const source = pane_elements.current.get(focused);
    if (!source?.contains(document.activeElement)) schedulePaneFocus();
    const resolve = split_focus.begin(current_view, focused, axis, source);
    const reply = await mutate({ kind: "split", terminal_id: focused, axis, terminal_size: session.terminal_size, working_directory: null });
    resolve(reply);
  };
  // Opening the palette suspends typing. A daemon restart also blocks the
  // command itself. Neither input ownership nor focus requires a live sibling.
  const primary_focused = focused === primary_id;
  const input_ready = layout_ready || (!current_view && !!primary_id && primary_focused);
  const lease = primary_focused
    ? surface.phase === "attached" ? { owned: input_owned, request: input_request, toggle: on_toggle_input } : null
    : secondary_input?.key === paneKey(key, focused) ? secondary_input : null;
  const input_title = lease ? inputActionTitle(lease.owned, lease.request) : "pane.toggle_input";
  const input_target = pane_visible && key === selected_key && input_ready && !takeover_id && !input_blocked &&
    !focused_ended && lease?.request?.status !== "pending" ? lease?.toggle : undefined;
  const toggle_focused = useRef<(target?: PaneInput["toggle"]) => void>(() => {});
  toggle_focused.current = (target) => {
    if (!target || target !== input_target) return;
    schedulePaneFocus();
    target();
  };
  const toggle_input = input_enabled && input_target ? () => toggle_focused.current(input_target) : undefined;
  useEffect(() => {
    if (!on_pane_commands) return;
    const category = message("pane.category");
    on_pane_commands([
      localizeCommand(locale, {
        id: COMMAND_IDS.findTerminal, category, title: message("terminal.find_label"),
        keywords: ["search", "scrollback", "output"], enabled: can_find,
        focusTerminalAfterRun: false, run: () => open_find.current(),
      }),
      localizeCommand(locale, {
        id: COMMAND_IDS.latestOutput, category, title: message("terminal.return_to_latest_output"),
        keywords: ["live", "scrollback", "bottom", "cursor", "prompt"], enabled: can_jump, focusTerminalAfterRun: false,
        run: () => jump_latest.current(),
      }),
      localizeCommand(locale, {
        id: COMMAND_IDS.toggleInput, category, title: message(input_title),
        keywords: [t("pane.toggle_input"), "lease", "ownership"], enabled: !!input_target,
        focusTerminalAfterRun: false, run: () => toggle_focused.current(input_target),
      }),
      localizeCommand(locale, {
        id: "pane.select", category, title: message("pane.select"),
        keywords: ["switch", "focus", "number", "split"], enabled: can_select,
        focusTerminalAfterRun: false, run: () => open_picker.current(),
      }),
      localizeCommand(locale, {
        id: "pane.previous", category, title: message("pane.previous"),
        keywords: ["last", "switch", "focus", "split", "back"], enabled: can_previous,
        focusTerminalAfterRun: false, run: () => focus_previous.current(),
      }),
      ...neighbors.map(({ id, direction, target }) => localizeCommand(locale, {
        id, category, title: message(`pane.focus_${direction}`),
        keywords: ["switch", "focus", "split", direction], enabled: can_navigate && !!target,
        settingsOnly: !can_navigate, visibleInPalette: can_navigate && !!target, repeatable: true,
        focusTerminalAfterRun: false, run: () => focus_neighbor.current(direction),
      })),
      localizeCommand(locale, {
        id: "pane.zoom", category, title: message(zoom_title),
        keywords: ["zoom", "maximize", "restore"], enabled: can_zoom, disabledReason: zoom_hint,
        focusTerminalAfterRun: false, run: () => toggle_zoom.current(),
      }),
      ...(["left", "right", "up", "down"] as const).map((direction) => localizeCommand(locale, {
        id: `pane.resize_${direction}`, category, title: message(`pane.resize_${direction}`),
        keywords: ["resize", "divider"], enabled: can_resize && owns_layout,
        disabledReason: can_resize ? control_hint : undefined, focusTerminalAfterRun: false,
        run: () => resize_focused.current(direction, 1),
      })),
      localizeCommand(locale, { id: "pane.split_right", category, title: message("pane.split_right"), keywords: ["split right", "horizontal"], enabled: can_split, focusTerminalAfterRun: false, run: () => split_focused.current("horizontal") }),
      localizeCommand(locale, { id: "pane.split_below", category, title: message("pane.split_below"), keywords: ["split below", "vertical"], enabled: can_split, focusTerminalAfterRun: false, run: () => split_focused.current("vertical") }),
    ]);
  }, [on_pane_commands, input_target, input_title, can_find, can_jump, can_split, can_select, can_previous, can_navigate, neighbors, can_resize, owns_layout, control_hint, can_zoom, zoom_hint, zoom_title, locale]);
  useEffect(() => () => on_pane_commands?.([]), [on_pane_commands]);
  const prefix_map = resolvePrefix(prefix_settings?.document ?? { schema_version: 1, overrides: [], prefix: { key: null, bindings: [] } }, prefix_settings?.bindings ?? new Map(), prefix_settings?.platform ?? "other");
  // Only local actions can target a retained grid. Filter before dispatch so
  // the key guide and move mode use the same bindings as the interpreter.
  if (!layout_live) {
    for (const id of prefix_map.bindings.keys()) {
      if (!id.startsWith("pane.")) continue;
      if (id === "pane.select" && can_select || id === "pane.previous" && can_previous ||
          id.startsWith("pane.focus_") && can_navigate) continue;
      prefix_map.bindings.delete(id);
    }
  }
  // An exited shell can still have a folder even without a layout. The same
  // command as the pane menu checks ownership and opens a review dialog.
  const review_tab = usePaneNewTab(focused_ended && report_pane && !input_blocked &&
    prefix_map.stroke && prefix_map.bindings.has(COMMAND_IDS.newTab)
    ? { session_key: key, view_id: current_view?.view_id, terminal_id: focused, ended: true }
    : undefined);
  if (focused_ended && !review_tab) prefix_map.bindings.delete(COMMAND_IDS.newTab);
  if (review_tab && !current_view) {
    for (const id of prefix_map.bindings.keys()) {
      if (id !== COMMAND_IDS.newTab) prefix_map.bindings.delete(id);
    }
  }
  if (!requestTermination) prefix_map.bindings.delete("pane.terminate");
  const prefix = useTerminalPrefix({
    enabled: input_enabled && shortcuts_enabled && (!!review_tab || !!current_view && (!focused_ended || can_navigate)),
    context: JSON.stringify([focused, focused_ended]),
    repeat_context: JSON.stringify([key, current_view?.view_id]),
    keymap: prefix_map,
    on_input: (data) => {
      if (focused_ended) return;
      if (focused === primary_id) handlePrimaryInput(data);
      else if (focused) pane_inputs.current.get(paneKey(key, focused))?.(data);
    },
    on_action: (action, event) => {
      if (action === COMMAND_IDS.newTab) {
        suppressKeyRepeats(event);
        if (focused_ended) return review_tab?.run();
      }
      if (!focused || !current_view) return;
      if (action === "pane.select") return open_picker.current();
      if (action === "pane.previous") return focus_previous.current();
      if (action.startsWith("pane.focus_") && !active_zoom) {
        return focus_neighbor.current(action.slice("pane.focus_".length) as ResizeDirection);
      }
      if (!layout_live && action.startsWith("pane.")) return;
      if (action.startsWith("pane.resize_")) {
        const direction = action.slice("pane.resize_".length).replace(/_large$/, "") as ResizeDirection;
        resize_focused.current(direction, action.endsWith("_large") ? 5 : 1);
      } else if (action.startsWith("pane.focus_") || action.startsWith("pane.move_")) {
        const direction = action.slice(action.lastIndexOf("_") + 1);
        const moving = action.startsWith("pane.move_");
        const neighbor = adjacentPane(moving ? grid_panes : panes, focused, direction);
        if (!neighbor) return;
        const source = document.activeElement;
        void (async () => {
          const next = active_zoom ? await changeZoom(null) : current_view;
          if (!next || next.view_id !== current_view.view_id) return;
          // A shared split can overtake the restore. Never jump past it or
          // swap a different pair using the newer revision.
          if (active_zoom && adjacentPane(moving ? tiledPanes(next) : next.panes.map(paneRect), focused, direction) !== neighbor) return;
          if (moving) {
            await mutate({ kind: "update", session_id: session!.session_id, expected_revision: next.revision, layout: swapPanes(next.layout, focused, neighbor) });
          } else {
            schedulePaneFocus(neighbor, source);
          }
        })();
      } else if (action === "pane.zoom") void toggle_zoom.current();
      else if (action === "pane.split_right" || action === "pane.split_below") {
        void split_focused.current(action === "pane.split_right" ? "horizontal" : "vertical");
      } else if (action === "pane.promote") moveToNewSession();
      else if (action === "pane.terminate") requestTermination?.();
      else on_command?.(action);
    },
  });
  const paneRef = (id: string | undefined) => (element: HTMLDivElement | null) => {
    if (!id) return;
    if (element) pane_elements.current.set(id, element);
    else pane_elements.current.delete(id);
  };
  primary_input.current.enabled = input_enabled && !primary_hidden && !arranging && !takeover_id && (!active_zoom || active_zoom === primary_id);
  const grid = current_view?.canvas_size ?? session?.terminal_size;
  const canvas_size = grid ? {
    width: Math.round(grid.columns * cell.width),
    height: Math.round(grid.rows * cell.height),
  } : { width: "100%", height: "100%" };
  const stackIndex = (id?: string) => layers?.floating.findIndex((pane) => pane.terminal_id === id) ?? -1;
  const paneStyle = (rect: typeof primary_rect) => rect ? {
    zIndex: !active_zoom && stackIndex(rect.terminal_id) >= 0 ? 10 + stackIndex(rect.terminal_id) : undefined,
    ...(rect.terminal_id === active_zoom ? { left: 0, top: 0, ...canvas_size } : panePixelRect(rect, cell)),
    visibility: rect.visible && (!active_zoom || rect.terminal_id === active_zoom) ? "visible" as const : "hidden" as const,
  } : { inset: 0 };

  function floatHandles(rect: typeof primary_rect) {
    if (!rect || !pane_management || !view || !layers || active_zoom || !layout_ready || !can_edit ||
        !pane_visible || !input_enabled || input_blocked || arranging || key !== selected_key ||
        resize_control === "held_elsewhere") return null;
    const id = rect.terminal_id;
    const placement = layers.floating.find((pane) => pane.terminal_id === id);
    if (!placement) return null;
    // A concurrent view revision cancels the local pointer capture and preview.
    return <FloatingPaneHandles key={JSON.stringify([view.view_id, view.revision, id])}
      bounds={placement.bounds} at_top={rect.top * cell.height < 18}
      at_right={rect.left + rect.width >= view.canvas_size.columns}
      at_bottom={rect.top + rect.height >= view.canvas_size.rows}
      on_change={(bounds) => void applyPlacement(id, { kind: "float", bounds }, view)}
      on_configure={() => setArranging({ view, id, configure_bounds: true })} />;
  }

  const edit_keys = paneEditShortcuts(prefix_settings);
  function paneShortcut(action: string) {
    const direct = prefix_settings?.bindings.get(action);
    if (prefix_settings && direct) return keybindingText(direct, prefix_settings.platform);
    const shortcut = prefix_map.stroke && prefix_map.bindings.get(action);
    return shortcut ? `${prefix_map.label} ${shortcut}` : undefined;
  }
  const output = input_enabled ? visible_renderer : undefined;
  function selectAllOutput() {
    if (!output) return;
    if (active_find) {
      find.close();
      output.clearFind();
    }
    output.selectAllOutput();
    schedulePaneFocus();
  }
  const splitPane = (axis: "horizontal" | "vertical") => void split_focused.current(axis);
  const showLatest = can_jump ? () => jump_latest.current() : undefined;
  const context_menu = useTerminalContextMenu({
    session_key: key, view_id: current_view?.view_id, terminal_id: focused, ended: focused_ended,
    enabled: !!key && selected_key === key && pane_visible && input_enabled && !input_blocked && !takeover_id,
    renderer: output, resolve: paneRenderer,
    writable: input_ready && !focused_ended && !!lease?.owned && lease.request?.status !== "pending",
    shortcut: paneShortcut, edit_keys, on_select_all: selectAllOutput, on_latest: showLatest,
    on_split: can_split && layout_ready ? splitPane : undefined,
    on_paste_error: () => notifyActionFailure(message("terminal.paste_hint"), "terminal.paste_failed"),
  });
  function controls(terminal_id: string, state?: ShellStateSummary | null, input_control?: ReactNode) {
    const index = ordered.findIndex((pane) => pane.terminal_id === terminal_id);
    return <PaneActions key={terminal_id}
      position={view && layout_ready && ordered.length > 1 && index >= 0
        ? { layout: view.layout, terminal_id, index: index + 1, count: ordered.length } : undefined}
      on_select={can_select ? () => open_picker.current() : undefined}
      on_switch_zoom={can_switch_zoom && picker_origin && input_enabled ? () => pane_picker.show(picker_origin) : undefined}
      shortcut={paneShortcut} edit_keys={edit_keys}
      on_previous={can_previous ? () => focus_previous.current() : undefined}
      shell_state={state} input_control={input_control}
      multiple={panes.length > 1} zoomed={!!active_zoom} zoom_hint={zoom_hint}
      can_zoom={can_zoom} can_find={can_find} can_change={can_split}
      on_find={() => open_find.current()}
      copy_source={output}
      on_select_all={output ? selectAllOutput : undefined}
      on_latest={showLatest}
      on_resume={() => schedulePaneFocus()}
      on_take_resize={can_take_resize && key ? () => {
        schedulePaneFocus(terminal_id);
        on_command(COMMAND_IDS.toggleResizeControl, { session_key: key, acquire_resize_control: true });
      } : undefined}
      on_zoom={() => void toggle_zoom.current()}
      on_split={splitPane}
      on_arrange={pane_management && view && can_edit && layout_ready && !input_blocked
        ? () => setArranging({ view, id: terminal_id }) : undefined}
      on_promote={moveToNewSession}
      on_terminate={requestTermination}
    />;
  }

  const primary_exit = surface.ended_message ?? (surface.phase === "ended" ? t("pane.exited")
    : surface.phase !== "attached" && ended_ids.has(primary_id ?? "") ? t("pane.missing") : null);
  const dismiss_primary = () => void dismissPane(primary_id);
  const primary_control = primary_exit
    ? <PaneExit reason={primary_exit} pending={closing} terminal_id={primary_id} on_dismiss={dismiss_primary} />
    : <InputLeaseButton live={surface.phase === "attached"} owned={input_owned} request={input_request} feedback={input_feedback} on_toggle={toggle_input} />;
  const pane_controls = (
    <div className="view-controls" ref={setControlsHost}>
      {primary_id && focused === primary_id && controls(primary_id, shell_state, primary_control)}
      {!primary_id && primary_exit && primary_control}
    </div>
  );

  return <div className="session-view" ref={canvas_element} tabIndex={-1} role="group" aria-label={t("session.terminal")} onKeyDownCapture={(event) => {
    if (!(event.target instanceof Element) || event.target.closest(".terminal-find-bar")) return;
    const pane = event.target.closest<HTMLElement>(".view-pane");
    if (pane && !pane.hidden && pane.style.visibility !== "hidden") prefix.onKeyDown(event);
  }} onBlurCapture={(event) => {
    if (!(event.relatedTarget instanceof Element) || !event.currentTarget.contains(event.relatedTarget) || !event.relatedTarget.closest(".terminal-container")) prefix.cancel();
  }}>
    {picker}
    {pane_management && session && arranging && arranging.view.session_id === session.session_id && pane_visible && key === selected_key &&
      <PaneArrangement session={session} view={arranging.view} id={arranging.id} management={pane_management}
        configure_bounds={arranging.configure_bounds}
        on_cancel={() => { setArranging(null); schedulePaneFocus(); }}
        on_apply={(id, action, destination) => void applyPlacement(id, action, arranging.view, destination)} />}
    {context_menu.menu}
    {pane_termination && pending && valid_target && session && view && <PaneTerminationDialog
      target={pending} session={session} view={view}
      pane_number={ordered.findIndex((pane) => pane.terminal_id === pending.terminal_id) + 1}
      on_cancel={() => { pane_termination.dismiss(); schedulePaneFocus(); }}
      on_confirm={() => {
        pane_termination.dismiss();
        if (view_ref.current !== view || primary_ended.current || ended_ref.current.size) return;
        schedulePaneFocus();
        void mutate({ kind: "kill_terminal", terminal_id: pending.terminal_id });
      }}
    />}
    {prefix.mode && <TerminalPrefixHints mode={prefix.mode} keymap={prefix_map} multiple={panes.length > 1}
      navigation_only={!layout_live} exited={focused_ended} />}
    {error && connected ? <SessionBanner severity="error" title={t("pane.refresh_failed")} message={formatText(error)} action={{ label: t("pane.retry_layout"), disabled: busy, on_click: () => setRefreshAttempt((attempt) => attempt + 1) }} /> : null}
    {controls_container ? createPortal(pane_controls, controls_container) : controls_container === undefined ? pane_controls : null}
    <div className="view-viewport" data-centered={center_canvas || undefined} ref={setViewport}>
    <div className="view-panes" data-split={split_visible || undefined} data-dim-inactive={dim_inactive && split_visible}
      data-local-shortcuts={prefix.mode ? "" : undefined} style={canvas_size}>
      {pane_management && view && layers?.detached.length && !panes.length ? <div className="view-no-panes">
        <p>{t("pane.empty")}</p>
        <button type="button" disabled={!layout_live || busy || input_blocked}
          onClick={() => setArranging({ view })}>{t("pane.show_detached")}</button>
      </div> : null}
      <ViewDividers session={session} view={current_view} cell={cell}
        on_resume={() => schedulePaneFocus()}
        enabled={layout_live && !active_zoom && input_enabled}
        current_view={() => view_ref.current}
        can_begin={() => !busy_ref.current}
        on_busy={(next) => { busy_ref.current = next; setBusy(next); if (next) { ++sequence.current; prefix.cancel(); } }}
        on_error={(message) => { if (message) notifyActionFailure(message, "pane.resize_failed"); }} on_confirm={(next) => { ++sequence.current; storeView(next); }} />
      <div className="view-pane" {...context_menu.handlers(primary_id)} hidden={primary_hidden} data-floating={!active_zoom && stackIndex(primary_id) >= 0 || undefined} data-active={focused === primary_id} tabIndex={-1} ref={(element) => {
        primary_element.current = element;
        paneRef(primary_id)(element);
      }} onFocusCapture={() => setFocusedId(primary_id ?? null)} style={paneStyle(primary_rect)}>
        <TerminalSurface {...surface} file_context={session ? { target: session.target, cwd: shell_state?.cwd ?? null } : undefined}
          interaction_enabled={primary_input.current.enabled} input_owned={input_owned} onInput={handlePrimaryInput}
          ended_message={primary_exit} on_dismiss={dismiss_primary} />
        {floatHandles(primary_rect)}
        {focused === primary_id && pane_overlays}
      </div>
      {[...rendered_views].flatMap(([owner_key, cached]) => {
        const visible = owner_key === key;
        const owner_primary = cached.session.terminal_id;
        return cached.view.panes.filter((pane) => pane.terminal_id !== owner_primary && (!visible || pane.terminal_id !== takeover_id)).map((pane) => {
          const terminal = cached.view.terminals.find((candidate) => candidate.terminal_id === pane.terminal_id)!;
          const rect = paneRect(pane);
          return <div className="view-pane" {...(visible && context_menu.handlers(pane.terminal_id))} hidden={!visible} data-floating={visible && !active_zoom && stackIndex(pane.terminal_id) >= 0 || undefined} data-active={visible && focused === pane.terminal_id} key={paneKey(owner_key, pane.terminal_id)} tabIndex={-1} ref={visible ? paneRef(pane.terminal_id) : undefined} onFocusCapture={() => setFocusedId(pane.terminal_id)} style={paneStyle(rect)}>
            <AdditionalTerminal
              visible={visible}
              fitted_size={visible ? surface.fitted_size : undefined}
              on_split_ready={visible && split_focus.target === pane.terminal_id ? (attached) => {
                split_focus.clear();
                // Replace any pending return from the menu. Let the attached
                // renderer finish installing its input before moving focus.
                if (attached && view_ref.current === current_view) schedulePaneFocus(pane.terminal_id);
              } : undefined}
              input_enabled={input_enabled && !arranging && (!active_zoom || active_zoom === pane.terminal_id)}
              on_ended={() => { if (visible) markEnded([pane.terminal_id]); }}
              on_dismiss={() => void dismissPane(pane.terminal_id)}
              closing={closing}
              confirmed_missing={visible && ended_ids.has(pane.terminal_id)}
              session={{ ...cached.session, ...terminal, view_id: cached.view.view_id }}
              on_live_output={on_live_output && ((update) => on_live_output(owner_key, update))}
              register_picker_shell={visible && picker_shells ? registerPickerShell : undefined}
              on_focused_pane={visible && focused === pane.terminal_id ? report_pane : undefined}
              detach_registry={pane_detachers}
              input_registry={pane_inputs}
              report_input={visible && focused === pane.terminal_id ? setSecondaryInput : undefined}
              on_toggle_input={toggle_input}
              register_renderer={registerPaneRenderer}
              render_controls={(state, input_control) => visible && focused === pane.terminal_id && controls_host
                ? createPortal(controls(pane.terminal_id, state, input_control), controls_host) : null}
            />
            {visible && floatHandles(rect)}
            {visible && focused === pane.terminal_id && pane_overlays}
          </div>;
        });
      })}
    </div>
    </div>
  </div>;
}

function PaneExit({ reason, terminal_id, pending, on_dismiss }: {
  reason: DisplayText;
  terminal_id?: string;
  pending: PaneDismissal | null;
  on_dismiss(): void;
}) {
  const { t, formatText } = useLocale();
  const detail = formatText(reason);
  const code = typeof reason === "object" && reason.id === "attachment.exit_code" ? reason.values?.code : null;
  const closing = pending !== null && pending.terminal_id === terminal_id;
  const hint = closing ? t("pane.closing") : t("session.close_ended");
  return <>
    <span className="pane-exit-reason" role="status" title={detail} data-success={code === 0 || undefined}>
      {typeof code === "number" ? t("pane.exit_code", { code }) : detail}
    </span>
    <button type="button" className="pane-exit-close" title={hint} aria-keyshortcuts="Enter" onClick={on_dismiss}
      disabled={pending !== null} aria-busy={closing}
      onKeyDown={guardButtonPress}>
      {closing ? hint : <>{t("session.close")}<span aria-hidden="true">↵</span></>}
    </button>
  </>;
}

function inputActionTitle(owned: boolean | undefined, request: PaneInput["request"]) {
  if (request?.status === "pending") return request.acquire ? "pane.input_request" : "pane.release_request";
  if (request?.status === "denied") return "pane.input_in_use_request";
  return owned ? "pane.release_input" : "pane.take_input";
}

function InputLeaseButton({ live, owned = false, request, feedback, on_toggle }: {
  live: boolean;
  owned?: boolean;
  request?: AttachmentViewState["input_lease_request"];
  feedback?: DisplayText | null;
  on_toggle?(): void;
}) {
  const { t, formatText } = useLocale();
  const pending = live && request?.status === "pending";
  const denied = live && request?.status === "denied";
  const label = t(inputActionTitle(owned, live ? request : undefined));
  return <><button className="pane-input" data-read-only={(live && !owned) || undefined}
    disabled={!live || pending || !on_toggle} aria-busy={pending} onClick={on_toggle} onKeyDown={guardButtonPress}
    aria-label={label}
    title={pending ? label : denied ? t("pane.input_occupied_hint") : owned ? t("pane.input_enabled_hint") : t("pane.read_only_hint")}>
    <Icon name="keyboard" />{pending ? label : denied ? t("pane.input_in_use") : !owned && t("pane.read_only")}
  </button>{live && feedback ? <InlineFeedback severity="warning">{formatText(feedback)}</InlineFeedback> : null}</>;
}

function AdditionalTerminal({
  visible, fitted_size, input_enabled, on_ended, on_dismiss, closing, confirmed_missing, session, on_live_output, on_focused_pane, on_split_ready,
  detach_registry, input_registry, report_input, on_toggle_input, register_renderer, register_picker_shell, render_controls,
}: {
  session: SessionSummary;
  on_live_output?(update: PaneUpdate): void;
  on_focused_pane?: PaneReporter;
  on_split_ready?(attached: boolean): void;
  visible: boolean;
  fitted_size?: number;
  input_enabled: boolean;
  on_ended(): void;
  on_dismiss(): void;
  closing: PaneDismissal | null;
  confirmed_missing: boolean;
  report_input?(input: PaneInput | null): void;
  on_toggle_input?(): void;
  register_renderer(pane_key: string, renderer: XtermRenderer): () => void;
  register_picker_shell?: RegisterPickerShell;
  render_controls(state: ShellStateSummary | null, input_control: ReactNode): ReactNode;
  detach_registry: { current: Map<string, () => Promise<void>> };
  input_registry: { current: Map<string, (data: Uint8Array) => void> };
}) {
  const { t } = useLocale();
  const [renderer, setRenderer] = useState<XtermRenderer | null>(null);
  const attachment = useAttachment(renderer, false, on_live_output, undefined, visible ? "stream" : "state");
  useAttachmentNotifications(attachment);
  const on_ended_ref = useRef(on_ended);
  on_ended_ref.current = on_ended;
  const ended_message = attachment.state.phase === "ended" ? attachment.state.message ?? t("pane.exited")
    : (confirmed_missing && attachment.state.phase !== "attached") || attachment.state.error_code === "session_not_found" ? t("pane.missing") : null;
  const owner = attachment.state.session;
  const matches = owner &&
    owner.session_id === session.session_id && owner.terminal_id === session.terminal_id &&
    owner.view_id === session.view_id && sameShellHost(owner.target, session.target);
  const phase = confirmed_missing || ended_message ? "ended" : matches ? attachment.state.phase : "connecting";
  const picker_shell = phase === "attached" ? attachment.state.shell_state : null;
  useLayoutEffect(() => {
    if (register_picker_shell && picker_shell && session.terminal_id) {
      return register_picker_shell(session.terminal_id, picker_shell);
    }
  }, [register_picker_shell, session.terminal_id, picker_shell]);
  useEffect(() => {
    if (!on_split_ready || !renderer) return;
    if (phase === "connecting" && ["idle", "connecting"].includes(attachment.state.phase)) return;
    on_split_ready(phase === "attached");
  }, [on_split_ready, phase, renderer, attachment.state.phase]);
  useFocusedPane(on_focused_pane, session, matches ? attachment.state.shell_state : null, {
    phase,
    missing: phase === "ended" ? attachment.state.phase !== "ended" : undefined,
    size: matches && owner.terminal_size_known !== false ? owner.terminal_size : null,
    input_lease: attachment.state.input_lease,
    history_gap: !!matches && attachment.state.history_gap,
    history_limited: !!matches && attachment.state.history_limited,
    history_loading: !!matches && attachment.state.history_loading,
  });
  useEffect(() => { if (ended_message && visible) on_ended_ref.current(); }, [ended_message, visible]);
  const actions = useRef(attachment);
  actions.current = attachment;
  const input_allowed = useRef(false);
  input_allowed.current = input_enabled && visible;
  const handleInput = useCallback((data: Uint8Array) => {
    if (input_allowed.current) actions.current.handleInput(data);
  }, []);
  const session_ref = useRef(session);
  session_ref.current = session;
  const key = paneKey(sessionKey(session), session.terminal_id!);
  const owned = attachment.state.input_lease.owned_by_client;
  const request = attachment.state.input_lease_request;
  const toggle = attachment.toggleInputLease;
  useLayoutEffect(() => {
    if (!report_input || phase !== "attached") return;
    report_input({ key, owned, request, toggle });
    return () => report_input(null);
  }, [report_input, phase, key, owned, request, toggle]);
  useEffect(() => {
    if (renderer) return register_renderer(key, renderer);
  }, [key, register_renderer, renderer]);
  useEffect(() => {
    if (!renderer) return;
    const terminal_id = session_ref.current.terminal_id!;
    const detach = () => actions.current.detach();
    detach_registry.current.set(key, detach);
    input_registry.current.set(key, handleInput);
    // Background and shared splits mount here too. Only a confirmed local
    // split should move focus when its connection finishes.
    void actions.current.connect(session_ref.current, { resize_with_window: false, terminal_id, focus_on_connect: false });
    return () => {
      if (detach_registry.current.get(key) === detach) detach_registry.current.delete(key);
      input_registry.current.delete(key);
      void detach();
    };
  }, [renderer, key, detach_registry, input_registry, handleInput]);
  return <>
    {render_controls(attachment.state.shell_state, ended_message
      ? <PaneExit reason={ended_message} pending={closing} terminal_id={session.terminal_id} on_dismiss={on_dismiss} />
      : <InputLeaseButton live={phase === "attached"} owned={owned} request={request}
        feedback={attachment.state.message_kind === "input" ? attachment.state.message : null}
        on_toggle={on_toggle_input} />)}
    <TerminalSurface ended_message={ended_message} on_dismiss={on_dismiss} phase={attachment.state.phase} hasSession={true}
      fitted_size={fitted_size}
      file_context={{ target: session.target, cwd: attachment.state.shell_state?.cwd ?? null }}
      has_cached_content={attachment.has_cached_content} interaction_enabled={input_enabled && visible}
      input_owned={!!matches && attachment.state.input_lease.owned_by_client}
      on_reconnect={attachment.reconnect} on_reconnect_interaction={attachment.reconnectOnInteraction}
      reconnect_available={attachment.state.error_code !== "protocol_version_mismatch"}
      connection_state={attachment.state}
      reconnect_error={attachment.state.message} retry_paused={attachment.state.error_code === "automatic_reconnect_timeout"}
      onInput={handleInput} onReady={setRenderer} />
  </>;
}
