import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { Icon } from "../../components/ui/Icon";
import { localizedErrorText } from "../../lib/errors";
import { useLocale } from "../i18n/LocaleContext";
import { message, type DisplayText } from "../i18n/messages";
import { validWebUrl } from "../../lib/links";
import { closePreviewWindow, downloadFile, loadPreviewWindow, openExternalUrl, openLocalHtml, openPreviewWindow, openSshHtml } from "../../lib/tauri";
import type { DownloadDestination, DownloadProgress, FilePreviewRequest, PreviewSnapshot } from "../../lib/types";
import { targetLabel } from "../targets/targets";
import { useWindowTitle } from "../window/useWindowTitle";
import { DownloadButton, DownloadStatus } from "./DownloadControls";
import { decodeMarkdownAnchor, isHtmlFile, isHtmlPage, parseFileLink } from "./fileLinks";
import { MarkdownPreview } from "./MarkdownPreview";
import { PreviewImage } from "./PreviewImage";
import { SourcePreview } from "./PreviewCode";
import { previewLanguage } from "./previewLanguage";
import { loadFilePreview } from "./previewModel";
import "./filePreview.css";

interface PreviewState {
  id: number;
  request: FilePreviewRequest;
  snapshot: PreviewSnapshot | null;
  error: DisplayText | null;
  truncated: boolean;
}

interface PreviewActions {
  open(request: FilePreviewRequest): Promise<void>;
  focused: boolean;
}

const PreviewContext = createContext<PreviewActions | null>(null);
export function useFilePreview() { return useContext(PreviewContext); }

export function FilePreviewProvider({ children }: { children: ReactNode }) {
  const { t } = useLocale();
  const [state, setState] = useState<PreviewState | null>(null);
  const [focused, setFocused] = useState(false);
  const pending = useRef<AbortController | null>(null);
  const generation = useRef(0);
  const previous_focus = useRef<HTMLElement | null>(null);
  const open = useCallback(async (request: FilePreviewRequest) => {
    // Hand the path to the browser before reading content or changing a preview.
    if (request.target.kind === "local" && isHtmlPage(request)) return openLocalHtml(request);
    pending.current?.abort();
    if (document.activeElement instanceof HTMLElement && !document.activeElement.closest(".file-preview")) previous_focus.current = document.activeElement;
    const controller = new AbortController();
    pending.current = controller;
    const id = ++generation.current;
    setState({ id, request, snapshot: null, error: null, truncated: false });
    try {
      const loaded = await loadFilePreview(request, controller.signal);
      if (!controller.signal.aborted) setState((current) => current?.id === id ? { ...current, ...loaded } : current);
    } catch (failure) {
      if (!controller.signal.aborted) setState((current) => current?.id === id ? { ...current, error: localizedErrorText(failure) } : current);
    }
  }, []);
  const close = useCallback(() => {
    pending.current?.abort();
    pending.current = null;
    generation.current += 1;
    setState(null);
    setFocused(false);
    if (previous_focus.current?.isConnected) previous_focus.current.focus();
  }, []);
  useEffect(() => () => pending.current?.abort(), []);
  return <PreviewContext.Provider value={{ open, focused }}>{children}{state && <PreviewPanel key={state.id}
    snapshot={state.snapshot} request={state.request} error={state.error} truncated={state.truncated}
    on_close={close} on_retry={() => open(state.request)} on_open_file={open}
    on_focus={setFocused}
    on_promote={async (snapshot) => {
      await openPreviewWindow(snapshot, t("files.native_title", { filename: snapshot.title }));
      if (generation.current === state.id) {
        pending.current?.abort();
        pending.current = null;
        setState(null);
        setFocused(false);
        if (previous_focus.current?.isConnected) previous_focus.current.focus();
      }
    }} />}</PreviewContext.Provider>;
}

export function PreviewWindowPage() {
  const { t } = useLocale();
  const [snapshot, setSnapshot] = useState<PreviewSnapshot | null>(null);
  const [error, setError] = useState<DisplayText | null>(null);
  const [attempt, setAttempt] = useState(0);
  useWindowTitle(snapshot ? t("files.host_title", { filename: snapshot.title, host: snapshot.target.kind === "local" ? t("files.local_host") : targetLabel(snapshot.target) }) : t("files.preview_title"));
  useEffect(() => {
    let disposed = false;
    setError(null);
    void loadPreviewWindow().then((value) => { if (!disposed) setSnapshot(value); },
      (failure) => { if (!disposed) setError(localizedErrorText(failure)); });
    return () => { disposed = true; };
  }, [attempt]);
  return <FilePreviewProvider><PreviewPanel dedicated snapshot={snapshot} error={error}
    on_retry={() => setAttempt((value) => value + 1)} /></FilePreviewProvider>;
}

interface PanelProps {
  snapshot: PreviewSnapshot | null;
  request?: FilePreviewRequest;
  error: DisplayText | null;
  truncated?: boolean;
  dedicated?: boolean;
  on_close?(): void;
  on_retry(): void;
  on_promote?(snapshot: PreviewSnapshot): Promise<void>;
  on_open_file?(request: FilePreviewRequest): Promise<void>;
  on_focus?(focused: boolean): void;
}

export function PreviewPanel({ snapshot, request, error, truncated, dedicated = false, on_close, on_retry, on_promote, on_open_file, on_focus }: PanelProps) {
  const { t, formatText } = useLocale();
  const previews = useFilePreview();
  const panel = useRef<HTMLElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const restored_image = useRef<PreviewSnapshot | null>(null);
  const [mode, setMode] = useState<"text" | "markdown" | null>(null);
  const [jump, setJump] = useState<{ anchor: string } | null>(null);
  const [heading_line, setHeadingLine] = useState<number | null>(null);
  const [promoting, setPromoting] = useState(false);
  const [active_action, setActiveAction] = useState<"browser" | DownloadDestination | null>(null);
  const [download_progress, setDownloadProgress] = useState<DownloadProgress | null>(null);
  const action_request = useRef<AbortController | null>(null);
  const [saved_path, setSavedPath] = useState<string | null>(null);
  const browser_notice_id = useId();
  const [action_error, setActionError] = useState<DisplayText | null>(null);
  const link_generation = useRef(0);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const drag = useRef<{ x: number; y: number; left: number; top: number } | null>(null);
  const target = snapshot?.target ?? request?.target;
  const path = snapshot?.path ?? request?.path ?? "";
  const title = snapshot?.title ?? (path.split(/[/\\]/).pop() || t("files.preview_title"));
  const language = previewLanguage(title);
  const busy = promoting || active_action !== null;
  const downloading = active_action === "downloads" || active_action === "choose_folder";
  const window_label = promoting ? t("files.opening") : t("files.open_window");
  const non_file = error && typeof error === "object" && ["files.directory", "files.missing", "files.not_regular"].includes(error.id);
  const download_source = snapshot ? { target: snapshot.target, path: snapshot.path, cwd: null, filename: snapshot.title }
    : request && error && !non_file ? { target: request.target, path: request.path, cwd: request.cwd, filename: null } : null;
  const ssh_html_target = !error && snapshot?.kind === "text" && snapshot.target.kind === "ssh"
    && isHtmlFile(snapshot.title) && isHtmlFile(snapshot.path) ? snapshot.target : null;
  const markdown = snapshot?.kind === "markdown" || snapshot?.kind === "text" && language === "markdown";
  const rendered = (mode ?? snapshot?.kind) === "markdown";
  const anchor = jump?.anchor ?? request?.anchor;
  const line = anchor ? heading_line : snapshot?.line;
  const location = anchor ? `#${anchor}` : snapshot?.line ? `:${snapshot.line}${snapshot.column ? `:${snapshot.column}` : ""}` : "";
  useEffect(() => {
    if (!dedicated) return;
    const closeShortcut = (event: KeyboardEvent) => {
      const primary = /Mac|iPhone|iPad|iPod/.test(navigator.platform) ? event.metaKey : event.ctrlKey;
      if (!primary || event.shiftKey || event.altKey || event.code !== "KeyW" && event.key.toLowerCase() !== "w") return;
      event.preventDefault();
      event.stopPropagation();
      action_request.current?.abort();
      void closePreviewWindow().catch((failure) => setActionError(localizedErrorText(failure)));
    };
    window.addEventListener("keydown", closeShortcut, true);
    return () => window.removeEventListener("keydown", closeShortcut, true);
  }, [dedicated]);
  useLayoutEffect(() => {
    const content = scroll.current;
    if (dedicated || !content) return;
    const source = document.activeElement;
    content.focus({ preventScroll: true });
    let interacted = false;
    const interrupt = () => { interacted = true; };
    document.addEventListener("pointerdown", interrupt, true);
    document.addEventListener("keydown", interrupt, true);
    // File links open during mouseup. Finish the focus handoff after the
    // originating native gesture, which can otherwise refocus xterm after the
    // preview mounts. A later intentional interaction keeps its own focus.
    const frame = requestAnimationFrame(() => {
      document.removeEventListener("pointerdown", interrupt, true);
      document.removeEventListener("keydown", interrupt, true);
      if (!interacted && (document.activeElement === source || document.activeElement === document.body)) {
        content.focus({ preventScroll: true });
      }
    });
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("pointerdown", interrupt, true);
      document.removeEventListener("keydown", interrupt, true);
    };
  }, [dedicated]);
  useLayoutEffect(() => {
    link_generation.current++;
    setMode(null);
    setJump(null);
    setActiveAction(null);
    setDownloadProgress(null);
    setSavedPath(null);
    setActionError(null);
    return () => {
      action_request.current?.abort();
      action_request.current = null;
    };
  }, [snapshot]);
  useLayoutEffect(() => {
    const container = scroll.current;
    if (!container || !snapshot) return;
    if (dedicated && !mode && !jump) {
      container.scrollTop = snapshot.scroll_top;
      return;
    }
    const selected = container.querySelector<HTMLElement>(".file-preview-target");
    if (rendered && anchor) {
      // Carry the resolved line through Source and window promotion. The
      // native snapshot need not know about Markdown fragment syntax.
      setHeadingLine(Number(selected?.dataset.sourceLine) || null);
      if (!selected) setActionError(message("files.heading_missing", { anchor }));
    }
    if (selected) {
      const top = selected.getBoundingClientRect().top - container.getBoundingClientRect().top;
      container.scrollTop = Math.max(0, container.scrollTop + top - 48);
    }
  }, [snapshot, dedicated, mode, jump, anchor, rendered]);
  const openFile = on_open_file ?? previews?.open;
  const openLink = useCallback(async (href: string) => {
    const generation = ++link_generation.current;
    setActionError(null);
    if (href.startsWith("#")) {
      // GFM footnote IDs are already URL-encoded, just like their links.
      const fragment = href.slice(1);
      const footnote = Array.from(scroll.current?.querySelectorAll("[id]") ?? []).find((node) => node.id === fragment);
      if (footnote) {
        footnote.scrollIntoView();
        return;
      }
      const anchor = decodeMarkdownAnchor(fragment);
      if (anchor) setJump({ anchor });
      return;
    }
    try {
      if (validWebUrl(href)) {
        await openExternalUrl(href);
        return;
      }
      const file = parseFileLink(href, "markdown");
      if (!file || !snapshot) return;
      const separator = snapshot.path.includes("\\") ? "\\" : "/";
      const parent = snapshot.path.slice(0, snapshot.path.lastIndexOf(separator));
      const cwd = parent.endsWith(":") ? parent + separator : parent || separator;
      await openFile?.({ ...file, cwd, target: snapshot.target });
    } catch (failure) {
      if (generation === link_generation.current) setActionError(localizedErrorText(failure));
    }
  }, [openFile, snapshot]);
  const runAction = async (action: "browser" | DownloadDestination) => {
    if (action_request.current || promoting) return;
    const controller = new AbortController();
    action_request.current = controller;
    const abort = () => controller.abort();
    window.addEventListener("pagehide", abort, { signal: controller.signal });
    setActiveAction(action);
    setDownloadProgress(null);
    setSavedPath(null);
    setActionError(null);
    try {
      if (action !== "browser" && download_source) {
        // A preview can be truncated, rendered, or entirely unavailable.
        // Always read the original file on its host.
        const saved = await downloadFile(download_source, controller.signal, {
          destination: action,
          on_progress: (progress) => {
            if (action_request.current === controller && !controller.signal.aborted) setDownloadProgress(progress);
          },
        });
        if (!controller.signal.aborted) setSavedPath(saved);
      } else if (action === "browser" && ssh_html_target && snapshot) {
        await openSshHtml(ssh_html_target, snapshot, controller.signal);
      }
    } catch (failure) {
      if (!controller.signal.aborted) setActionError(localizedErrorText(failure));
    } finally {
      window.removeEventListener("pagehide", abort);
      if (action_request.current === controller) {
        action_request.current = null;
        setActiveAction(null);
      }
    }
  };
  const promote = async () => {
    if (!snapshot || !on_promote || busy) return;
    setPromoting(true);
    setActionError(null);
    try {
      await on_promote({ ...snapshot, line: line ?? null, column: anchor ? null : snapshot.column,
        kind: mode ?? snapshot.kind, scroll_top: scroll.current?.scrollTop ?? 0 });
    } catch (failure) { setActionError(localizedErrorText(failure)); }
    finally { setPromoting(false); }
  };
  return <section ref={panel} role={dedicated ? "region" : "dialog"} aria-modal={dedicated ? undefined : false} data-local-shortcuts
    aria-label={t("files.preview_title")} className={`file-preview ${dedicated ? "file-preview-dedicated" : "file-preview-floating"}`}
    style={position && !dedicated ? { left: position.left, top: position.top, right: "auto" } : undefined}
    onFocusCapture={() => on_focus?.(true)} onBlurCapture={(event) => {
      if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) on_focus?.(false);
    }}
    onKeyDown={(event) => { event.stopPropagation(); if (event.key === "Escape" && on_close && !promoting) { event.preventDefault(); on_close(); } }}>
    <header className="file-preview-header" onPointerDown={(event) => {
      if (dedicated || event.button !== 0 || (event.target as Element).closest("button")) return;
      const rect = panel.current!.getBoundingClientRect();
      drag.current = { x: event.clientX, y: event.clientY, left: rect.left, top: rect.top };
      event.currentTarget.setPointerCapture(event.pointerId);
    }} onPointerMove={(event) => {
      if (!drag.current) return;
      const rect = panel.current!.getBoundingClientRect();
      setPosition({ left: Math.max(0, Math.min(window.innerWidth - Math.min(rect.width, 160), drag.current.left + event.clientX - drag.current.x)),
        top: Math.max(0, Math.min(window.innerHeight - 48, drag.current.top + event.clientY - drag.current.y)) });
    }} onPointerUp={() => { drag.current = null; }} onLostPointerCapture={() => { drag.current = null; }}>
      <div className="file-preview-heading"><strong>{title}{location}</strong><span title={path}>{target && (target.kind === "local" ? t("files.local_host") : targetLabel(target))}{path && ` · ${path}`}</span></div>
      {markdown && <button type="button" aria-pressed={!rendered} onClick={() => setMode(rendered ? "text" : "markdown")}>{rendered ? t("files.source") : t("files.rendered")}</button>}
      {download_source && <DownloadButton disabled={busy} downloading={downloading} on_download={runAction} />}
      {on_promote && <button type="button" disabled={!snapshot || busy} onClick={() => void promote()} title={t("files.open_window_tooltip")} aria-label={window_label}>
        <Icon name="monitor" /><span className="file-preview-action-label">{window_label}</span>
      </button>}
      {on_close && <button type="button" disabled={promoting} onClick={on_close} aria-label={t("files.close")}><Icon name="close" /></button>}
    </header>
    {ssh_html_target && <div className="file-preview-actions file-preview-browser">
      <span id={browser_notice_id}>{t("files.ssh_html_notice")}{snapshot?.truncated && <> {t("files.ssh_html_full_file")}</>}</span>
      <button type="button" aria-describedby={browser_notice_id} disabled={busy} onClick={() => void runAction("browser")}>
        {active_action === "browser" ? t("files.opening") : t("files.open_in_browser")}
      </button>
    </div>}
    {downloading && <DownloadStatus progress={download_progress} on_cancel={() => action_request.current?.abort()} />}
    {saved_path && <div className="file-preview-notice file-preview-saved" role="status">{t("files.saved", { path: saved_path })}</div>}
    {(action_error || truncated || snapshot?.truncated) && <div className="file-preview-notice" role={action_error ? "alert" : "status"}>{action_error ? formatText(action_error) : t("files.truncated")}</div>}
    <div className="file-preview-content" ref={scroll} tabIndex={0}>
      {error ? <div className="file-preview-message" role="alert"><strong>{t("files.failed")}</strong><p>{formatText(error)}</p><button type="button" disabled={busy} onClick={on_retry}>{t("files.retry")}</button></div>
        : !snapshot ? <div className="file-preview-message" role="status"><span className="spinner" />{t("files.loading")}</div>
        : snapshot.kind === "image" ? <PreviewImage snapshot={snapshot} disabled={busy} on_download={runAction}
          on_copy_error={() => setActionError(message("files.copy_image_failed"))} on_load={() => {
          // Image dimensions become scrollable only after decoding. Restore
          // once, so later load events cannot undo the reader's own scrolling.
          if (dedicated && restored_image.current !== snapshot) {
            restored_image.current = snapshot;
            if (scroll.current) scroll.current.scrollTop = snapshot.scroll_top;
          }
        }} />
        : rendered ? <MarkdownPreview text={snapshot.content} line={snapshot.line} anchor={anchor} on_link={openLink} />
        : <SourcePreview text={snapshot.content} language={language} line={line} />}
      {snapshot && snapshot.kind !== "image" && !snapshot.content && <p className="file-preview-empty">{t("files.empty")}</p>}
    </div>
  </section>;
}
