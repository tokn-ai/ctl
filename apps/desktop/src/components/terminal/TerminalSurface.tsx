import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { Icon } from "../ui/Icon";
import { useEffect, useId, useRef } from "react";
import type { AttachmentViewState, ConnectionPhase, ConnectionTarget, TerminalSize } from "../../lib/types";
import { localizedErrorText } from "../../lib/errors";
import { openExternalUrl } from "../../lib/tauri";
import { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { useNotificationEnvironment } from "../../features/notifications/NotificationContext";
import { useFilePreview } from "../../features/files/FilePreview";
import "./TerminalSurface.css";
import { SessionConnectionBanner } from "./SessionBanner";

const INITIAL_SIZE: TerminalSize = {
  columns: 80,
  rows: 24,
  pixel_width: null,
  pixel_height: null,
};

interface TerminalSurfaceProps {
  phase: ConnectionPhase;
  ended_message?: DisplayText | null;
  on_dismiss?(): void;
  on_reconnect?(): Promise<void> | void;
  on_reconnect_interaction?(): Promise<void> | void;
  reconnect_available?: boolean;
  reconnect_error?: DisplayText | null;
  connection_state?: Pick<AttachmentViewState, "session" | "error_code">;
  retry_paused?: boolean;
  interaction_enabled?: boolean;
  hasSession: boolean;
  show_welcome?: boolean;
  has_cached_content: boolean;
  onInput(data: Uint8Array): void;
  onReady(renderer: XtermRenderer | null): void;
  file_context?: { target: ConnectionTarget; cwd: string | null };
}

export function TerminalSurface({
  phase,
  ended_message,
  on_dismiss,
  on_reconnect,
  on_reconnect_interaction,
  reconnect_available = true,
  reconnect_error,
  connection_state,
  retry_paused = false,
  interaction_enabled = true,
  hasSession,
  show_welcome = true,
  has_cached_content,
  onInput,
  onReady,
  file_context,
}: TerminalSurfaceProps) {
  const { t, locale } = useLocale();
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
    const renderer = new XtermRenderer(
      container,
      (data) => inputRef.current(data),
      INITIAL_SIZE,
      (url) => {
        if (disposed) return;
        const generation = ++open_generation;
        const store = notificationsRef.current;
        store?.report(link_notification_key, null);
        void openExternalUrl(url).then(() => {
          if (!disposed && generation === open_generation) store?.resolve(link_notification_key);
        }, (failure) => {
          if (!disposed && generation === open_generation) store?.report(link_notification_key, {
            severity: "error",
            title: message("session.open_link_failed"),
            message: localizedErrorText(failure),
            source: message("session.terminal"),
          });
        });
      },
      (text) => { void copyText(text); },
      (file) => {
        const { previews, file_context } = file_preview_ref.current;
        if (!disposed && previews && file_context) previews.open({ ...file, ...file_context });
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

  return (
    <div className={`terminal-shell${disconnected ? " terminal-disconnected" : ""}`} onKeyDownCapture={(event) => {
      if (ended_message) {
        if (!on_dismiss || ["Shift", "Control", "Alt", "Meta"].includes(event.key)) return;
        event.preventDefault();
        event.stopPropagation();
        on_dismiss();
        return;
      }
      if (!disconnected || !interaction_enabled || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey ||
        event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || !(event.target instanceof Node) ||
        !containerRef.current?.contains(event.target)) return;
      const typing = event.key.length === 1;
      const navigation = !event.shiftKey && ["Enter", "Backspace", "Delete", "Tab", "Escape", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown"].includes(event.key);
      if (!typing && !navigation) return;
      event.preventDefault();
      event.stopPropagation();
      if (can_reconnect && !event.repeat) requestReconnect(on_reconnect_interaction);
    }}>
      {ended_message && <div className="pane-message" role="status">
        {t("session.close_ended", { reason: ended_message })}
        <button type="button" onClick={on_dismiss}>{t("session.close")}</button>
      </div>}
      <div className="terminal-scroll-region">
        <div ref={containerRef} className="terminal-container" />
      </div>
      {disconnected && <SessionConnectionBanner
        state={{ session: connection_state?.session ?? null, error_code: connection_state?.error_code ?? null, phase, message: reconnect_error ?? null }}
        on_reconnect={on_reconnect ? () => requestReconnect(on_reconnect) : undefined}
        reconnect_available={reconnect_available} interaction_enabled={interaction_enabled} retry_paused={retry_paused} />}
      {show_welcome && !hasSession && phase === "idle" ? (
        <div className="terminal-placeholder">
          <span className="terminal-mark"><Icon name="terminal" size={64} /></span>
          <h2>{t("session.welcome")}</h2>
          <p>{t("session.welcome_hint")}</p>
        </div>
      ) : null}
      {!has_cached_content && phase === "connecting" ? (
        <div className="terminal-overlay">
          <span className="spinner" aria-hidden="true" />
          {t("session.attaching")}
        </div>
      ) : null}
    </div>
  );
}
