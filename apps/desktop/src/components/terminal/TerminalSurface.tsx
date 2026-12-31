import { useLocale } from "../../features/i18n/LocaleContext";
import { detectShortcutPlatform, matchesKeybinding, terminalEditBinding } from "../../features/commands/keybindings";
import { useTerminalTextSize } from "../../features/terminal/TerminalAppearanceContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { AttachmentViewState, ConnectionPhase, ConnectionTarget, TerminalSize } from "../../lib/types";
import { localizedErrorText } from "../../lib/errors";
import { openExternalUrl } from "../../lib/tauri";
import { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { useNotificationEnvironment } from "../../features/notifications/NotificationContext";
import { useFilePreview } from "../../features/files/FilePreview";
import { Icon } from "../ui/Icon";
import "./TerminalSurface.css";
import { SessionConnectionBanner } from "./SessionBanner";
import { suppressKeyRepeats } from "../ui/keyRelease";

const INITIAL_SIZE: TerminalSize = {
  columns: 80,
  rows: 24,
  pixel_width: null,
  pixel_height: null,
};

function inactivePane(target: EventTarget) {
  return target instanceof Element && target.closest('[hidden], [inert], .view-pane[data-active="false"]');
}

interface TerminalSurfaceProps {
  phase: ConnectionPhase;
  fitted_size?: number;
  ended_message?: DisplayText | null;
  on_dismiss?(): void;
  on_reconnect?(): Promise<void> | void;
  on_reconnect_interaction?(): Promise<void> | void;
  reconnect_available?: boolean;
  reconnect_error?: DisplayText | null;
  connection_state?: Pick<AttachmentViewState, "session" | "error_code">;
  retry_paused?: boolean;
  interaction_enabled?: boolean;
  input_owned?: boolean;
  hasSession: boolean;
  has_cached_content: boolean;
  onInput(data: Uint8Array, terminal_reply?: boolean): void;
  onReady(renderer: XtermRenderer | null): void;
  file_context?: { target: ConnectionTarget; cwd: string | null };
}

export function TerminalSurface({
  phase,
  fitted_size,
  ended_message,
  on_dismiss,
  on_reconnect,
  on_reconnect_interaction,
  reconnect_available = true,
  reconnect_error,
  connection_state,
  retry_paused = false,
  interaction_enabled = true,
  input_owned = false,
  hasSession,
  has_cached_content,
  onInput,
  onReady,
  file_context,
}: TerminalSurfaceProps) {
  const { t, locale } = useLocale();
  const { size: text_size } = useTerminalTextSize();
  const locale_ref = useRef(locale);
  locale_ref.current = locale;
  const renderer_ref = useRef<XtermRenderer | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef(onInput);
  const readyRef = useRef(onReady);
  const surface_id = useId();
  const link_notification_key = `terminal-link:${surface_id}`;
  const copy_notification_key = `terminal-copy:${surface_id}`;
  const notifications = useNotificationEnvironment()?.store;
  const notificationsRef = useRef(notifications);
  const previews = useFilePreview();
  const file_preview_ref = useRef({ previews, file_context });
  file_preview_ref.current = { previews, file_context };
  inputRef.current = ended_message || phase !== "attached" ? () => {} : onInput;
  readyRef.current = onReady;
  notificationsRef.current = notifications;
  const disconnected = hasSession && !ended_message && (["disconnected", "error", "retry_wait", "reconnecting"].includes(phase) || phase === "connecting" && has_cached_content);
  const can_reconnect = reconnect_available && interaction_enabled && ["disconnected", "error", "retry_wait"].includes(phase);
  const live = hasSession && interaction_enabled && phase === "attached" && !ended_message;
  const [blocked, setBlocked] = useState<{ host: Element } | null>(null);
  const notice_ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const notice = notice_ref.current;
    if (!notice || !blocked) return;
    // The button follows the visible part of the split, which can end
    // anywhere above the footer. Keep the button in place under the pointer.
    notice.style.bottom = "";
    const button = blocked.host.querySelector(".terminal-latest-output")?.getBoundingClientRect();
    if (!button) return;
    const box = notice.getBoundingClientRect();
    const gap = 8;
    if (box.left < button.right + gap && box.right > button.left - gap &&
        box.top < button.bottom + gap && box.bottom > button.top - gap) {
      notice.style.bottom = `${blocked.host.getBoundingClientRect().bottom - button.top + gap}px`;
    }
  }, [blocked]);
  useEffect(() => {
    if (!blocked) return;
    if (!live || input_owned) {
      setBlocked(null);
      return;
    }
    const timer = window.setTimeout(() => setBlocked(null), 3000);
    return () => window.clearTimeout(timer);
  }, [blocked, live, input_owned]);
  const requestReconnect = (callback?: () => Promise<void> | void) => {
    if (!callback) return;
    // Attachment state and notifications own reconnect failures.
    try { void Promise.resolve(callback()).catch(() => {}); } catch { /* Reported by the attachment owner. */ }
  };

  useEffect(() => {
    const container = containerRef.current;
    if (!container) {
      return;
    }
    let disposed = false;
    let open_generation = 0;
    let copy_generation = 0;
    const copyText = async (text: string) => {
      if (disposed || !text) return;
      const generation = ++copy_generation;
      const store = notificationsRef.current;
      store?.report(copy_notification_key, null);
      if (!navigator.clipboard?.writeText) {
        store?.report(copy_notification_key, {
          severity: "error", title: message("session.copy_failed"),
          message: message("session.clipboard_unavailable"), source: message("session.terminal"),
        });
        return;
      }
      try {
        await navigator.clipboard.writeText(text);
        if (!disposed && generation === copy_generation) store?.resolve(copy_notification_key);
      } catch (failure) {
        if (!disposed && generation === copy_generation) store?.report(copy_notification_key, {
          severity: "error",
          title: message("session.copy_failed"),
          message: localizedErrorText(failure),
          source: message("session.terminal"),
        });
      }
    };
    const trackLink = async (opening: Promise<void>) => {
      const generation = ++open_generation;
      const store = notificationsRef.current;
      store?.report(link_notification_key, null);
      try {
        await opening;
        if (!disposed && generation === open_generation) store?.resolve(link_notification_key);
      } catch (failure) {
        if (!disposed && generation === open_generation) store?.report(link_notification_key, {
          severity: "error",
          title: message("session.open_link_failed"),
          message: localizedErrorText(failure),
          source: message("session.terminal"),
        });
      }
    };
    const renderer = new XtermRenderer(
      container,
      (...args) => inputRef.current(...args),
      INITIAL_SIZE,
      (url) => { if (!disposed) void trackLink(openExternalUrl(url)); },
      (text) => { void copyText(text); },
      (file) => {
        const { previews, file_context } = file_preview_ref.current;
        if (!disposed && previews && file_context) void trackLink(previews.open({ ...file, ...file_context }));
      },
      locale_ref.current,
    );
    renderer_ref.current = renderer;
    readyRef.current(renderer);
    return () => {
      disposed = true;
      renderer_ref.current = null;
      readyRef.current(null);
      renderer.dispose();
    };
  }, [link_notification_key, copy_notification_key]);

  useEffect(() => { renderer_ref.current?.setLocale(locale); }, [locale]);
  useEffect(() => { renderer_ref.current?.setFontSize(text_size, fitted_size); }, [text_size, fitted_size]);

  return (
    <div className={`terminal-shell${disconnected ? " terminal-disconnected" : ""}`} onKeyDownCapture={(event) => {
      if (event.defaultPrevented || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
      if (event.code === "KeyC" || event.code === "KeyA") {
        const platform = detectShortcutPlatform();
        if (matchesKeybinding(event, terminalEditBinding(event.code, platform), platform)) {
          // Native Copy needs the retained screen to stay open until the copy event.
          if (event.code === "KeyC" && platform === "macos") return;
          if (!(event.target instanceof Node) || !containerRef.current?.contains(event.target)) return;
          event.preventDefault();
          event.stopPropagation();
          if (event.repeat || !interaction_enabled || inactivePane(event.target)) return;
          if (event.code === "KeyA") renderer_ref.current?.selectAllOutput();
          else renderer_ref.current?.copySelection();
          return;
        }
      }
      if (ended_message) {
        // xterm clears selection and scrolls to the prompt on input, even if
        // the process has exited. Keep native editing and Tab traversal.
        event.stopPropagation();
        if (event.ctrlKey || event.altKey || event.metaKey || event.key === "Tab") return;
        event.preventDefault();
        if (!interaction_enabled || inactivePane(event.target)) return;
        if (event.key === "Enter" && !event.repeat && !event.shiftKey && on_dismiss) {
          suppressKeyRepeats(event);
          on_dismiss();
        } else if (!event.shiftKey || event.key === "PageUp" || event.key === "PageDown") {
          renderer_ref.current?.scrollOutput(event.key);
        }
        return;
      }
      const read_only = hasSession && phase === "attached" && !input_owned;
      if ((!read_only && !disconnected) || event.metaKey || event.ctrlKey || event.altKey ||
        !(event.target instanceof Node) || !containerRef.current?.contains(event.target)) return;
      const scroll = !event.shiftKey && ["ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(event.key);
      if (read_only) {
        if (!scroll) return;
        // xterm would clear the selection and jump to the prompt before the
        // attachment drops the keystroke for lack of an input lease.
        event.preventDefault();
        event.stopPropagation();
        if (interaction_enabled && !inactivePane(event.target)) renderer_ref.current?.scrollOutput(event.key);
        return;
      }
      if (!interaction_enabled) return;
      const typing = event.key.length === 1;
      const navigation = scroll || (!event.shiftKey && ["Enter", "Backspace", "Delete", "Tab", "Escape", "ArrowLeft", "ArrowRight"].includes(event.key));
      if (!typing && !navigation) return;
      event.preventDefault();
      event.stopPropagation();
      if (can_reconnect && !event.repeat) requestReconnect(on_reconnect_interaction);
    }}>
      <div className="terminal-scroll-region">
        <div ref={containerRef} className="terminal-container" data-read-only={!live || !input_owned || undefined}
          onBlurCapture={() => { if (blocked) setBlocked(null); }}
          onPasteCapture={(event) => {
            // xterm clears selection and scrolls before it calls onInput.
            // Leave writable paste (including bracketed paste) entirely to xterm.
            const inactive = inactivePane(event.target);
            if (live && input_owned && !inactive) return;
            event.preventDefault();
            event.stopPropagation();
            if (live && !input_owned && !inactive) {
              setBlocked({ host: event.currentTarget.closest(".session-view") ?? event.currentTarget });
            }
          }}
        />
      </div>
      {blocked && live && !input_owned && createPortal(
        <div ref={notice_ref} role="status" className="terminal-paste-notice">
          <Icon name="keyboard" size={16} />
          {t("pane.paste_blocked")}
        </div>, blocked.host,
      )}
      {disconnected && <SessionConnectionBanner
        state={{ session: connection_state?.session ?? null, error_code: connection_state?.error_code ?? null, phase, message: reconnect_error ?? null }}
        on_reconnect={on_reconnect ? () => requestReconnect(on_reconnect) : undefined}
        reconnect_available={reconnect_available} interaction_enabled={interaction_enabled} retry_paused={retry_paused} />}
      {!has_cached_content && phase === "connecting" ? (
        <div className="terminal-overlay">
          <span className="spinner" aria-hidden="true" />
          {t("session.attaching")}
        </div>
      ) : null}
    </div>
  );
}
