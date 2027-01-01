import { HistoryWindow, MAX_HISTORY_ROWS, type FindLease, type ReadHistoryFind, type RequestHistory } from "./HistoryWindow";
import { HistoryFind } from "./historyFind";
import { ActivityReader } from "./activityReader";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type IBufferRange, type IDisposable } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { decodeBase64, encodeTerminalBinary, encodeTerminalText } from "../../lib/bytes";
import type { CachedSessionPresentation, FileLink, AdvanceEvent, SessionSummary, TerminalSize } from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { captureHistoryRow } from "./historyStyle";
import { anchorHistory, setHistoryCapacity } from "./historyBuffer";
import { captureHistorySelection, restoreHistoryReview } from "./historyReview";
import { terminalHistoryBytes } from "./historyBytes";
import { translate, type Locale } from "../i18n/messages";
import { installTerminalLinks } from "./terminalLinks";
import { AT_LATEST_OUTPUT, LatestOutput, type LatestOutputStatus } from "./latestOutput";
import { TerminalFind, type TerminalFindQuery } from "./terminalFind";
import { DEFAULT_TEXT_SIZE, validTextSize } from "./terminalTextSize";
import { gridTextFit, type GridTextFit } from "./gridTextFit";
import {
  TerminalPresenter,
  type ProposedDimensions,
  type TerminalAdapter,
  type TerminalAdapterOptions,
  type HistoryReady,
  type HistoryCoverage,
} from "./TerminalPresenter";

export type { TerminalFindStatus } from "./terminalFind";
export type { LatestOutputStatus } from "./latestOutput";

const MAX_TERMINAL_DIMENSION = 65_535;

// xterm 6 rounds the entire canvas to CSS pixels. Its CSS cell width is
// then derived from that rounded canvas, so it depends on the old grid.
// As in addon-fit, isolate the private renderer lookup here. Keep using
// measured bounds if the renderer changes or a DPI update is in flight.
function measureCell(terminal: Terminal | undefined, cell: { width: number; height: number }) {
  type RendererMetrics = {
    _core?: { _renderService?: { dimensions?: { device?: { cell?: { width: number; height: number } } } } };
  };
  const device = (terminal as RendererMetrics | undefined)?._core?._renderService?.dimensions?.device?.cell;
  const ratio = window.devicePixelRatio;
  function axis(measured: number, pixels?: number, count?: number) {
    if (!pixels || !count || !ratio || Math.round(pixels * count / ratio) !== Math.round(measured * count)) {
      return { measured };
    }
    return { measured, pixels, ratio };
  }
  return {
    width: axis(cell.width, device?.width, terminal?.cols),
    height: axis(cell.height, device?.height, terminal?.rows),
  };
}

type CellMetrics = ReturnType<typeof measureCell>;

// A split's CSS width has already been rounded for that pane. Use unrounded
// cells to lay out and fit the entire canvas, including the other panes.
function gridCell(cell: CellMetrics) {
  function axis({ measured, pixels, ratio }: CellMetrics["width"]) {
    return pixels && ratio ? pixels / ratio : measured;
  }
  return { width: axis(cell.width), height: axis(cell.height) };
}

function fitViewport(viewport: HTMLElement, cell: CellMetrics) {
  function fit(available: number, { measured, pixels, ratio }: CellMetrics["width"]) {
    if (!pixels || !ratio) return Math.floor(available / measured);
    const whole = Math.floor(available * ratio / pixels);
    // A fractional last cell fits if its painted edge rounds inside the viewport.
    return Math.round(pixels * (whole + 1) / ratio) <= available ? whole + 1 : whole;
  }
  return {
    columns: fit(viewport.clientWidth, cell.width),
    rows: fit(viewport.clientHeight, cell.height),
  };
}

type ReadCache = () => Promise<CachedSessionPresentation | null>;

interface CachedTerminal {
  identity: symbol;
  container: HTMLElement;
  presenter: TerminalPresenter;
  latest_output: LatestOutput;
  historyWindow: HistoryWindow;
  resume_from: string | null;
  presentation_version: number;
  is_local: boolean;
  terminal_id?: string;
  preview_terminal_id?: string;
  disk?: { read: ReadCache; preview: boolean; loading?: boolean };
}

function resumableCursor(terminal: CachedTerminal | null | undefined): string | null {
  return terminal && !terminal.historyWindow.expanding ? terminal.resume_from : null;
}

function visibleInPane(element: HTMLElement): boolean {
  return element.isConnected && !element.closest("[hidden], [inert]") &&
    element.closest<HTMLElement>(".view-pane")?.style.visibility !== "hidden";
}

function mountForMeasurement(element: HTMLElement): void {
  element.setAttribute("aria-hidden", "true");
  Object.assign(element.style, {
    position: "fixed", left: "-100000px", top: "0", width: "1px", height: "1px",
    visibility: "hidden", pointerEvents: "none", overflow: "hidden",
  });
  document.body.append(element);
}

function validDimensions(
  dimensions: ProposedDimensions | null,
): dimensions is ProposedDimensions {
  return (
    dimensions !== null &&
    Number.isInteger(dimensions.columns) &&
    Number.isInteger(dimensions.rows) &&
    dimensions.columns >= 2 &&
    dimensions.rows >= 1 &&
    dimensions.columns <= MAX_TERMINAL_DIMENSION &&
    dimensions.rows <= MAX_TERMINAL_DIMENSION
  );
}

export class XtermRenderer {
  private static readonly renderers = new Set<XtermRenderer>();

  static forgetRestartedSessions(session_keys: ReadonlySet<string>): void {
    for (const renderer of XtermRenderer.renderers) {
      renderer.retainSessions(new Set([...renderer.sessions.keys()].filter((key) => !session_keys.has(key))));
    }
  }

  async archivePanes(session: SessionSummary, reason: string) {
    const panes = new Map<string, { terminal_id: string; reason: string; lines: string[] }>();
    for (const renderer of XtermRenderer.renderers) {
      const terminal = renderer.sessions.get(sessionKey(session));
      if (!terminal) continue;
      const terminal_id = terminal.terminal_id ?? session.session_id;
      panes.set(terminal_id, { terminal_id, reason, lines: await terminal.presenter.copyLines() });
    }
    return [...panes.values()];
  }

  private cellObserver: ResizeObserver | null = null;
  private cellFrame: number | null = null;
  private readonly cellListeners = new Set<(cell: { width: number; height: number }) => void>();
  private readonly stopDimensionObservers = new Set<() => void>();
  private readonly terminalFind = new TerminalFind();
  private readonly activity_readers = new WeakMap<HTMLElement, ActivityReader>();
  private readonly adapters = new WeakMap<HTMLElement, Terminal>();
  private readonly selection_listeners = new Set<() => void>();
  private selection_available = false;
  private selection_terminal?: Terminal;
  private selection_change?: IDisposable;
  private latest_output_status = AT_LATEST_OUTPUT;
  private readonly latest_output_listeners = new Set<() => void>();
  private review_distance = 0;
  private reveal_oldest = false;
  private readonly review_distance_listeners = new Set<() => void>();
  private disposed = false;

  observeCellDimensions(listener: (cell: { width: number; height: number }) => void): () => void {
    if (this.disposed) return () => undefined;
    this.cellListeners.add(listener);
    if (!this.cellObserver) {
      this.cellObserver = new ResizeObserver(() => this.scheduleCellMeasurement());
      this.container.querySelectorAll(".xterm-screen").forEach((screen) => this.cellObserver!.observe(screen));
    }
    this.scheduleCellMeasurement();
    return () => {
      this.cellListeners.delete(listener);
      if (!this.cellListeners.size) {
        this.cellObserver?.disconnect();
        this.cellObserver = null;
        if (this.cellFrame !== null) cancelAnimationFrame(this.cellFrame);
        this.cellFrame = null;
      }
    };
  }

  private scheduleCellMeasurement(): void {
    if (this.disposed || this.cellFrame !== null) return;
    this.cellFrame = requestAnimationFrame(() => {
      this.cellFrame = null;
      const metrics = this.measuredCell();
      if (!metrics) return;
      const cell = gridCell(metrics);
      this.cellListeners.forEach((listener) => listener(cell));
    });
  }
  private viewport: HTMLElement | null = null;
  setViewport(viewport: HTMLElement | null): void { if (!this.disposed) this.viewport = viewport; }
  activitySource() { return this.active ? this.activity_readers.get(this.active.container) : undefined; }
  cellDimensions() { return this.active?.presenter.cellDimensions() ?? null; }
  historyBytes(): number | null { return this.active?.presenter.historyBytes() ?? null; }
  hasContent(): boolean { return this.active?.presenter.hasContent() ?? false; }
  isFocused(): boolean { return this.active?.container.contains(document.activeElement) ?? false; }
  scrollOutput(key: string): boolean {
    const page = this.terminalFind.saved?.visible;
    const terminal = page ?? (this.active && this.adapters.get(this.active.container));
    if (!terminal) return false;
    if (this.terminalFind.saved && key === "End") {
      this.jumpToLatestOutput();
      return true;
    }
    const before = terminal.buffer.active.viewportY;
    switch (key) {
      case "ArrowUp": terminal.scrollLines(-1); break;
      case "ArrowDown": terminal.scrollLines(1); break;
      case "PageUp": terminal.scrollPages(-1); break;
      case "PageDown": terminal.scrollPages(1); break;
      case "Home": terminal.scrollToTop(); break;
      case "End": terminal.scrollToBottom(); break;
      default: return false;
    }
    // End can request live output even if a loading preview has no rows to scroll.
    if (key === "End" || before !== terminal.buffer.active.viewportY) this.active?.presenter.discardPreviewPosition();
    if (page) {
      const { viewportY, baseY } = page.buffer.normal;
      if (key === "Home" || viewportY === 0 || viewportY === baseY) this.expandFindPage(key === "Home");
    } else if (key === "Home" || key === "PageUp" || key === "ArrowUp") this.readHistory(terminal);
    return true;
  }
  selectAllOutput(): void {
    const terminal = this.active && this.adapters.get(this.active.container);
    if (!terminal || !this.active) return;
    this.endHistoryFind();
    terminal.selectAll();
    this.terminalFind.keepPosition();
    this.active.historyWindow.selectAll = this.readHistory(terminal, true);
  }

  private readHistory(terminal: Terminal, full = false, find = false): boolean {
    const cached = this.active;
    const buffer = terminal.buffer.active;
    if (!cached || this.adapters.get(cached.container) !== terminal || buffer.type !== "normal") return false;
    const disk = cached.disk;
    if (!cached.historyWindow.online && disk && (full || buffer.viewportY <= terminal.rows) &&
      (disk.preview || cached.historyWindow.hasOlder(buffer.baseY))) {
      if (!disk.loading) void this.expandCache(cached, disk);
      return true;
    }
    return cached.historyWindow.read(buffer.baseY, buffer.viewportY, terminal.rows, full, find);
  }

  bindHistoryCache(read: ReadCache, preview = false): void {
    this.bindCache(this.active, read, preview);
  }

  private bindCache(cached: CachedTerminal | null, read: ReadCache, preview = false): void {
    // An open response can arrive before its first live checkpoint. Keep
    // the preview accessible if that transport closes in between.
    if (cached) cached.disk = { read, preview: preview || !!cached.disk?.preview };
  }

  private async expandCache(cached: CachedTerminal, disk: NonNullable<CachedTerminal["disk"]>): Promise<void> {
    disk.loading = true;
    const version = cached.presentation_version;
    const current = () => !this.disposed && cached.disk === disk && !cached.historyWindow.online &&
      cached.presentation_version === version;
    try {
      const saved = await disk.read();
      const terminal = this.adapters.get(cached.container);
      if (!saved || !terminal || !current() || saved.terminal_id !== (cached.terminal_id ?? cached.preview_terminal_id)) return;
      // A live buffer may only expand from a synchronized physical projection.
      // Old, line-only caches remain readable as disk previews.
      if (!disk.preview && (!saved.rows || saved.history_gap || saved.rows.length <= terminal.buffer.normal.baseY)) return;
      const { checkpoint } = saved;
      const restored = await cached.presenter.expandCache({
        terminal_size: checkpoint.terminal_size, sequence: checkpoint.sequence,
        payload: decodeBase64(checkpoint.payload_base64), input_prefix: decodeBase64(checkpoint.input_prefix_base64),
        rows: saved.rows ?? saved.history.map((text) => ({ text, wrapped: false })),
      }, saved.history_generation, current);
      const expanded = this.adapters.get(cached.container);
      if (!restored || !expanded || !current()) return;
      cached.historyWindow.reviewedCache(expanded.buffer.normal.baseY);
      if (cached.historyWindow.selectAll && cached === this.active && expanded.buffer.active.type === "normal") expanded.selectAll();
      cached.historyWindow.selectAll = false;
      cached.disk = undefined;
    } catch {
      // A missing or corrupt optional cache must leave the live screen usable.
    } finally {
      disk.loading = false;
      if (current()) cached.historyWindow.selectAll = false;
    }
  }

  bindHistoryRequest(request: RequestHistory, windows?: boolean, find?: ReadHistoryFind) {
    return this.bindHistory(this.active, request, windows, find);
  }

  private bindHistory(cached: CachedTerminal | null, request: RequestHistory, windows?: boolean, find?: ReadHistoryFind) {
    if (!cached) return;
    if (cached === this.active) this.terminalFind.setHistory();
    const unbind = cached.historyWindow.bind(request, windows, find);
    const terminal = this.adapters.get(cached.container);
    // A cursor-only reconnect will not send a replacement on its own.
    if (cached === this.active && terminal && this.terminalFind.searching(terminal)) {
      this.readHistory(terminal, true, true);
    }
    return () => {
      unbind();
      if (cached === this.active && !cached.historyWindow.online) this.terminalFind.setHistory();
    };
  }
  historyDepth() { return this.active?.historyWindow.depth; }

  private activeInput() {
    if (this.disposed || !this.active) return;
    const terminal = this.adapters.get(this.active.container);
    const input = terminal?.textarea;
    if (!terminal || !input || !this.active.container.contains(input) || !visibleInPane(input)) return;
    return { terminal, input };
  }

  contextMenuTarget(): { input: HTMLTextAreaElement; mouse_tracking: boolean } | undefined {
    const target = this.activeInput();
    if (!target) return;
    return { input: target.input, mouse_tracking: target.terminal.modes.mouseTrackingMode !== "none" };
  }

  pasteText(text: string, input: HTMLTextAreaElement): boolean {
    // Reading the clipboard can outlive focus, a session switch or a history replay.
    const target = this.activeInput();
    if (!text || !target || target.input !== input || input.ownerDocument.activeElement !== input ||
      target.terminal.options.disableStdin) return false;
    target.terminal.paste(text);
    return true;
  }

  canCopySelection = (): boolean => this.selection_terminal?.hasSelection() ?? false;
  subscribeSelection = (listener: () => void): (() => void) => {
    if (this.disposed || !this.on_copy_text) return () => undefined;
    this.selection_listeners.add(listener);
    return () => this.selection_listeners.delete(listener);
  };
  private selectionChanged = () => {
    if (this.active) this.active.historyWindow.selectAll = false;
    this.publishSelection();
  };
  private publishSelection = () => {
    const available = this.canCopySelection();
    if (available === this.selection_available) return;
    this.selection_available = available;
    this.selection_listeners.forEach((listener) => listener());
  };
  private bindActiveAdapter(): void {
    const terminal = this.active ? this.adapters.get(this.active.container) : undefined;
    this.terminalFind.setTerminal(terminal ?? null);
    this.watchSelection(terminal);
  }
  private watchSelection(terminal?: Terminal): void {
    if (!this.on_copy_text || this.selection_terminal === terminal) return;
    this.selection_change?.dispose();
    this.selection_terminal?.element?.removeEventListener("mouseup", this.selectionChanged);
    this.selection_terminal = terminal;
    this.selection_change = terminal?.onSelectionChange(this.selectionChanged);
    // xterm can omit the change event when a click clears Select All.
    terminal?.element?.addEventListener("mouseup", this.selectionChanged);
    this.publishSelection();
  }
  copySelection(): boolean {
    if (!this.active || !this.on_copy_text) return false;
    const text = this.selection_terminal?.getSelection();
    if (!text) return false;
    this.on_copy_text(text);
    return true;
  }
  getFindStatus = this.terminalFind.getStatus;
  subscribeFind = this.terminalFind.subscribe;
  getFindSelection(): string {
    const terminal = this.terminalFind.saved?.visible ?? (this.active && this.adapters.get(this.active.container));
    const range = terminal?.getSelectionPosition();
    if (!terminal || !range) return "";
    // Reject hard breaks before xterm copies a potentially large scrollback.
    for (let row = range.start.y + 1; row <= range.end.y; row++) {
      if (!terminal.buffer.active.getLine(row)?.isWrapped) return "";
    }
    const text = terminal.getSelection();
    // Rectangular selections can include line breaks even across soft wraps.
    return /[\r\n]/.test(text) ? "" : text;
  }
  getFindRange(): IBufferRange | undefined { return this.terminalFind.selectedRange(); }
  find(query: TerminalFindQuery, resume_range?: IBufferRange): void {
    if (this.disposed) return;
    const terminal = this.active && this.adapters.get(this.active.container);
    this.terminalFind.setTerminal(terminal ?? null);
    if (query.term && terminal) {
      if (!this.terminalFind.searching(terminal)) this.terminalFind.setHistory();
      this.readHistory(terminal, true, true);
    }
    this.terminalFind.find(query, resume_range, this.active?.historyWindow.finding);
    if (!query.term) {
      this.active?.historyWindow.releaseFind();
      if (!this.terminalFind.saved?.visible) this.terminalFind.setHistory();
    }
  }
  navigateFind(direction: 1 | -1): void { this.terminalFind.navigate(direction); }
  jumpToFindMatch(position: number): void { this.terminalFind.jumpToMatch(position); }
  seekFind(position: number): void { this.terminalFind.seek(position); }
  clearFind(): void { this.find({ term: "" }); }
  getLatestOutputStatus = (): LatestOutputStatus => this.latest_output_status;
  subscribeLatestOutput = (listener: () => void): (() => void) => {
    if (this.disposed) return () => undefined;
    this.latest_output_listeners.add(listener);
    return () => this.latest_output_listeners.delete(listener);
  };
  getReviewDistance = (): number => this.review_distance;
  subscribeReviewDistance = (listener: () => void): (() => void) => {
    if (this.disposed) return () => undefined;
    this.review_distance_listeners.add(listener);
    return () => this.review_distance_listeners.delete(listener);
  };
  jumpToLatestOutput(): DOMRect | undefined {
    if (!this.active) return;
    this.active.presenter.discardPreviewPosition();
    if (this.terminalFind.saved) {
      this.terminalFind.keepPosition();
      this.terminalFind.leavePage();
      this.adapters.get(this.active.container)?.scrollToBottom();
      return this.liveCursorRect();
    }
    if (!this.latest_output_status.above_latest) return;
    this.active.latest_output.jump();
    return this.liveCursorRect();
  }

  /** Leave history, selection and application-owned mouse gestures alone. */
  canRevealOnClick(): boolean {
    if (this.terminalFind.saved?.visible) return false;
    const terminal = this.active && this.adapters.get(this.active.container);
    if (!terminal || terminal.hasSelection() || terminal.modes.mouseTrackingMode !== "none") return false;
    const buffer = terminal.buffer.active;
    return buffer.type === "normal" && buffer.viewportY === buffer.baseY;
  }

  /** Locate the live cell for local panning without moving xterm's scrollback. */
  liveCursorRect(): DOMRect | undefined {
    if (this.terminalFind.saved?.visible) return;
    const terminal = this.active && this.adapters.get(this.active.container);
    if (!terminal) return;
    const buffer = terminal.buffer.active;
    // Blank scrollback can be above the live screen without a latest-output badge.
    if (buffer.viewportY !== buffer.baseY) return;
    const screen = terminal.element?.querySelector(".xterm-screen")?.getBoundingClientRect();
    if (!screen?.width || !screen.height) return;
    const width = screen.width / terminal.cols;
    const height = screen.height / terminal.rows;
    const { cursorX, cursorY } = buffer;
    return new DOMRect(
      screen.left + Math.min(cursorX, terminal.cols - 1) * width,
      screen.top + cursorY * height,
      width, height,
    );
  }

  private publishLatestOutput(): void {
    const output = this.active?.latest_output;
    const status = output?.getStatus() ?? AT_LATEST_OUTPUT;
    const distance = output?.getReviewDistance() ?? 0;
    const status_changed = status !== this.latest_output_status;
    const distance_changed = distance !== this.review_distance;
    // Both snapshots must agree before either subscriber reads them.
    this.latest_output_status = status;
    this.review_distance = distance;
    if (status_changed) this.latest_output_listeners.forEach((listener) => listener());
    if (distance_changed) this.review_distance_listeners.forEach((listener) => listener());
  }

  private readonly sessions = new Map<string, CachedTerminal>();
  private active: CachedTerminal | null;
  private selected_key: string | null = null;
  private locale: Locale;
  private font_size = DEFAULT_TEXT_SIZE;
  // A temporary local font must never change the geometry proposed to the daemon.
  private preferred_cell: CellMetrics | null | undefined;

  constructor(
    private readonly container: HTMLElement,
    private readonly onInput: (data: Uint8Array, terminal_reply?: boolean) => void,
    initialSize: TerminalSize,
    private readonly on_open_link: (url: string) => void = () => {},
    private readonly on_copy_text?: (text: string) => void,
    private readonly on_open_file?: (file: FileLink) => void,
    locale: Locale = "en",
  ) {
    this.locale = locale;
    this.active = this.createTerminal(initialSize);
    this.bindActiveAdapter();
    XtermRenderer.renderers.add(this);
  }

  private measuredCell() {
    const cell = this.cellDimensions();
    const terminal = this.active ? this.adapters.get(this.active.container) : undefined;
    return cell && measureCell(terminal, cell);
  }

  setFontSize(preferred: number, fitted_size?: number): void {
    if (this.disposed || !validTextSize(preferred)) return;
    const size = fitted_size !== undefined && validTextSize(fitted_size) ? fitted_size : preferred;
    if (size === preferred) this.preferred_cell = undefined;
    else if (this.preferred_cell === undefined) {
      this.preferred_cell = this.font_size === preferred ? this.measuredCell() : null;
    }
    if (size === this.font_size) return;
    this.font_size = size;
    const page = this.terminalFind.saved?.visible;
    if (page) page.options.fontSize = size;
    // Cached tabs refresh after becoming visible in showTerminal.
    this.active?.presenter.refresh();
    this.scheduleCellMeasurement();
  }

  setLocale(locale: Locale): void {
    if (locale === this.locale) return;
    this.locale = locale;
    const terminals = new Set([this.active, ...this.sessions.values()]);
    for (const terminal of terminals) {
      terminal?.container.querySelector(".xterm-helper-textarea")?.setAttribute("aria-label", translate(locale, "session.terminal_input"));
      terminal?.container.querySelector(".xterm")?.removeAttribute("title");
    }
    Terminal.strings.tooMuchOutput = translate(locale, "session.output_announcement_limit");
  }

  /** A stream writes only to its own terminal, independently of the visible tab. */
  sessionRenderer(session: SessionSummary): AttachmentRenderer {
    // A pane can move to another server session while this opened tab still
    // owns its stream. Keep its cache in the tab's slot until the tab closes.
    const cache_key = sessionKey(session);
    let selected = session;
    let bound_identity: symbol | undefined;
    const current = () => {
      const cached = this.sessions.get(cache_key);
      if (!cached || cached.terminal_id !== selected.terminal_id) return null;
      if (bound_identity !== undefined && cached.identity !== bound_identity) return null;
      return cached;
    };
    const terminal = () => {
      if (bound_identity === undefined) {
        // First presentation may populate a background cache. Once the
        // cache is pruned, only explicit activation may recreate it.
        const cached = this.ensureSession(selected, { cache_key });
        bound_identity = cached?.identity;
        return cached;
      }
      return current();
    };
    const activate = (next: SessionSummary, resolve_root = false) => {
      selected = next;
      const cached = this.ensureSession(next, { cache_key, resolve_root });
      bound_identity = cached?.identity;
      if (cached && this.selected_key === cache_key) this.showTerminal(cache_key, cached);
    };
    return {
      activateSession: (next) => activate(next),
      adoptSession: (next) => activate(next, true),
      resumeSequence: () => resumableCursor(current()),
      activitySource: () => {
        const cached = current();
        return cached ? this.activity_readers.get(cached.container) : undefined;
      },
      hasContent: () => current()?.presenter.hasContent() ?? false,
      isFocused: () => current()?.container.contains(document.activeElement) ?? false,
      invalidateResumeSequence: () => {
        const cached = current();
        if (cached) this.invalidateTerminal(cached);
      },
      write: (data, sequence, sequence_start, kind) => this.applyToTerminal(terminal(), sequence, (presenter) => presenter.write(data, sequence, sequence_start, kind)),
      restoreCheckpoint: (...args) => this.restoreTerminal(terminal(), ...args),
      syncHistory: (snapshot) => this.installHistory(current(), snapshot),
      bindHistoryRequest: (request, windows, find) => this.bindHistory(current(), request, windows, find),
      bindHistoryCache: (read, preview) => this.bindCache(current(), read, preview),
      historyDepth: () => current()?.historyWindow.depth,
      pendingHistory: () => current()?.presenter.pendingHistory() ?? null,
      historyBytes: () => current()?.presenter.historyBytes() ?? null,
      cancelHistory: () => current()?.presenter.cancelLiveHistory(),
      recreate: (size) => this.applyToTerminal(terminal(), null, (presenter) => presenter.recreate(size)),
      resize: (size) => {
        const cached = terminal();
        return this.applyToTerminal(cached, cached?.resume_from ?? null, (presenter) => presenter.resize(size));
      },
      proposeDimensions: () => current() === this.active ? this.proposeDimensions() : null,
      observeDimensions: (listener) => this.observeDimensions((dimensions) => {
        if (current() === this.active) listener(dimensions);
      }),
      focus: () => { if (current() === this.active) this.focus(); },
    };
  }

  private ensureSession(session: SessionSummary, options: { cache_key?: string; resolve_root?: boolean } = {}): CachedTerminal | null {
    if (this.disposed) return null;
    const key = options.cache_key ?? sessionKey(session);
    let terminal = this.sessions.get(key);
    // Keep a resolved screen readable during a new root lookup, but never
    // offer its cursor for an as-yet unknown pane.
    if (!options.resolve_root && session.terminal_id === undefined && terminal?.terminal_id !== undefined) {
      this.invalidateTerminal(terminal);
      terminal.preview_terminal_id = terminal.terminal_id;
      terminal.terminal_id = undefined;
    }
    if (options.resolve_root && terminal && terminal.terminal_id === undefined &&
      (terminal.preview_terminal_id === undefined || terminal.preview_terminal_id === session.terminal_id)) {
      terminal.terminal_id = session.terminal_id;
      terminal.preview_terminal_id = undefined;
    }
    if (terminal && terminal.terminal_id !== session.terminal_id) {
      this.sessions.delete(key);
      if (terminal !== this.active) this.disposeTerminal(terminal);
      terminal = undefined;
    }
    if (!terminal) {
      terminal = this.createTerminal(session.terminal_size);
      terminal.is_local = session.target.kind === "local";
      terminal.terminal_id = session.terminal_id;
      terminal.container.hidden = true;
      this.sessions.set(key, terminal);
    }
    return terminal;
  }

  /** Display an opened session without replacing its selected terminal or cache. */
  selectSession(session: SessionSummary): void {
    const key = sessionKey(session);
    const terminal = this.sessions.get(key) ?? this.ensureSession(session, { cache_key: key });
    if (terminal) this.showTerminal(key, terminal);
  }

  activateSession(session: SessionSummary): void {
    const key = sessionKey(session);
    const terminal = this.ensureSession(session, { cache_key: key });
    if (terminal) this.showTerminal(key, terminal);
  }

  /** Adopt an open response while preserving an unresolved root's preview. */
  adoptSession(session: SessionSummary): void {
    const key = sessionKey(session);
    const terminal = this.ensureSession(session, { cache_key: key, resolve_root: true });
    if (terminal) this.showTerminal(key, terminal);
  }

  private showTerminal(key: string, terminal: CachedTerminal): void {
    this.selected_key = key;
    if (terminal === this.active) return;
    this.clearFind();
    if (this.active) {
      this.active.container.hidden = true;
      if (![...this.sessions.values()].includes(this.active)) this.disposeTerminal(this.active);
    }
    this.active = terminal;
    this.bindActiveAdapter();
    terminal.container.hidden = false;
    this.publishLatestOutput();
    // Apply any font change and repaint rows xterm skipped while hidden.
    terminal.presenter.refresh();
    this.scheduleCellMeasurement();
  }

  resumeSequence(): string | null {
    return resumableCursor(this.active);
  }

  invalidateResumeSequence(): void {
    if (this.active) this.invalidateTerminal(this.active);
  }

  private invalidateTerminal(terminal: CachedTerminal): void {
    terminal.presenter.invalidateLiveHistory();
    terminal.resume_from = null;
    terminal.presentation_version += 1;
  }

  retainSessions(session_keys: ReadonlySet<string>): void {
    for (const [key, terminal] of this.sessions) {
      if (!session_keys.has(key)) {
        this.sessions.delete(key);
        if (terminal === this.active) {
          this.active = null;
          this.clearFind();
          this.bindActiveAdapter();
          this.publishLatestOutput();
        }
        this.disposeTerminal(terminal);
      }
    }
  }

  remapSessions(key_changes: ReadonlyMap<string, string>): void {
    for (const [old_key, new_key] of key_changes) {
      if (old_key === new_key) continue;
      const terminal = this.sessions.get(old_key);
      if (!terminal) continue;
      this.sessions.delete(old_key);
      const replacement = this.sessions.get(new_key);
      if (!replacement) {
        if (this.selected_key === old_key) this.selected_key = new_key;
        this.sessions.set(new_key, terminal);
      } else if (terminal === this.active) {
        this.showTerminal(new_key, replacement);
      } else {
        this.disposeTerminal(terminal);
      }
    }
  }

  forgetLocalSessions(): void {
    this.retainSessions(
      new Set(
        [...this.sessions]
          .filter(([, terminal]) => !terminal.is_local)
          .map(([key]) => key),
      ),
    );
  }

  write(data: Uint8Array, sequence_end: string, sequence_start?: string, kind?: AdvanceEvent["kind"]): Promise<void> {
    return this.applyPresentation(sequence_end, (presenter) =>
      presenter.write(data, sequence_end, sequence_start, kind),
    );
  }

  restoreCheckpoint(...args: Parameters<TerminalPresenter["restoreCheckpoint"]>): Promise<void> {
    return this.restoreTerminal(this.active, ...args);
  }

  private restoreTerminal(
    terminal: CachedTerminal | null,
    terminalSize: TerminalSize,
    historyLines: string[],
    payload: Uint8Array,
    inputPrefix: Uint8Array,
    sequence = "0",
    snapshot_id: string | null = null,
    coverage?: HistoryCoverage,
    review_distance?: number,
  ): Promise<void> {
    // A preview has a sequence for comparison, but cannot resume a stream.
    const preview = coverage && "preview_terminal_id" in coverage;
    return this.applyToTerminal(terminal, preview ? null : sequence, (presenter, cached) => {
      let distance = review_distance;
      const saved = this.terminalFind.saved;
      if (cached === this.active && saved) {
        if (saved.visible && saved.valid) {
          distance = this.reveal_oldest ? MAX_HISTORY_ROWS : saved.live.buffer.normal.baseY - saved.top;
          this.terminalFind.keepPosition();
        }
        this.reveal_oldest = false;
        this.terminalFind.setHistory();
      }
      if (preview) cached.preview_terminal_id = coverage.preview_terminal_id;
      else {
        if (cached.disk) cached.disk.preview = false;
        cached.historyWindow.replace(snapshot_id, snapshot_id !== null ? coverage : undefined);
      }
      return cached.latest_output.restore(() =>
        presenter.restoreCheckpoint(terminalSize, historyLines, payload, inputPrefix, sequence, snapshot_id, coverage, distance));
    });
  }

  syncHistory(snapshot: HistoryReady): Promise<boolean> {
    return this.installHistory(this.active, snapshot);
  }

  private async installHistory(cached: CachedTerminal | null, snapshot: HistoryReady): Promise<boolean> {
    let verified = false;
    if (!cached || !await cached.presenter.syncHistory(snapshot, () => { verified = true; })) return false;
    const terminal = this.adapters.get(cached.container);
    const history = cached.historyWindow;
    const { snapshot_id, find_prefix } = snapshot;
    if (!terminal || !history.installed(snapshot_id, terminal.buffer.normal.baseY, find_prefix)) return false;
    if (find_prefix) {
      const lease = history.findFor(snapshot_id);
      const loaded = terminal.buffer.normal.baseY;
      const capacity = history.capacity(terminal.rows, true, false);
      if (verified && lease && cached === this.active && !history.selectAll && this.terminalFind.searching(terminal) &&
          terminal.buffer.active.type === "normal" && loaded >= snapshot.rows.length && loaded <= (capacity ?? 0)) {
        this.installHistoryFind(cached, terminal, lease, snapshot_id, find_prefix.rows, snapshot.rows.length);
      } else if (lease) {
        history.releaseFind();
      }
    }
    this.applyHistoryCapacity(terminal, history, false);
    history.observe(terminal.buffer.normal.baseY, terminal.options.scrollback);
    // A search may have started on the disk preview before this attachment
    // knew that the live daemon had additional rows.
    if (!history.expanding && !history.finding && history.online) {
      if (history.selectAll && find_prefix) this.readHistory(terminal, true);
      else if (this.terminalFind.searching(terminal)) this.readHistory(terminal, true, !find_prefix);
    }
    if (history.selectAll && cached === this.active && terminal.buffer.active.type === "normal") {
      terminal.selectAll();
      this.terminalFind.keepPosition();
      // An intermediate window may have completed before the queued full request.
      history.selectAll = history.expanding;
    } else {
      history.selectAll = false;
    }
    return true;
  }

  private endHistoryFind(): void {
    this.active?.historyWindow.releaseFind();
    this.terminalFind.setHistory();
    this.reveal_oldest = false;
  }

  // Continue past a result page using ordinary scrollback. Keep the page
  // visible until the next checkpoint can take over its review distance.
  private expandFindPage(oldest = false): void {
    const saved = this.terminalFind.saved;
    if (!saved?.visible || this.active?.historyWindow.expanding) return;
    this.reveal_oldest = oldest;
    this.readHistory(saved.live, true);
  }

  private installHistoryFind(
    cached: CachedTerminal, live: Terminal, lease: FindLease, snapshot: string, prefix: number, tail: number,
  ): void {
    const prepare = (page: Terminal) => {
      page.textarea?.setAttribute("aria-label", translate(this.locale, "session.terminal_input"));
      // Only the live parser should receive keystrokes or paste after a click.
      if (page.textarea) page.textarea.tabIndex = -1;
      page.textarea?.addEventListener("focus", () => live.focus());
      const links = installTerminalLinks(page, this.on_open_link, this.on_copy_text, this.on_open_file, () => this.locale);
      const scroll = page.onScroll(() => {
        if (this.terminalFind.saved?.visible !== page) return;
        if (reader.top < -reader.available) return this.terminalFind.leavePage();
        this.terminalFind.pageScrolled();
        cached.latest_output.reviewPage(reader.top);
      });
      page.element?.addEventListener("wheel", event => {
        if (event.ctrlKey) return;
        const { viewportY, baseY } = page.buffer.normal;
        if ((event.deltaY < 0 && viewportY === 0) || (event.deltaY > 0 && viewportY === baseY)) this.expandFindPage();
      }, { passive: true });
      return { dispose() { scroll.dispose(); links.dispose(); } };
    };
    const changed = () => {
      if (this.disposed) return;
      cached.latest_output.reviewPage(reader.visible ? reader.top : undefined);
      if (this.active === cached) this.watchSelection(reader.visible ?? live);
    };
    const fallback = () => {
      if (this.terminalFind.saved !== reader) return;
      this.endHistoryFind();
      if (this.terminalFind.searching(live)) this.readHistory(live, true);
    };
    const reader = new HistoryFind(cached.container, live, lease, snapshot, prefix, tail,
      cached.historyWindow.limit, prepare, changed, fallback);
    this.terminalFind.setHistory(reader);
  }

  private applyHistoryCapacity(terminal: Terminal, history: HistoryWindow, live: boolean): void {
    const buffer = terminal.buffer.normal;
    const reviewing = buffer.viewportY < buffer.baseY || !!terminal.getSelectionPosition() || this.terminalFind.searching(terminal)
      || this.terminalFind.saved?.live === terminal;
    const capacity = history.capacity(terminal.rows, reviewing, live);
    if (capacity !== undefined) setHistoryCapacity(terminal, capacity);
  }

  pendingHistory(): Promise<boolean> | null { return this.active?.presenter.pendingHistory() ?? null; }

  cancelHistory(): void { this.active?.presenter.cancelLiveHistory(); }

  recreate(terminalSize: TerminalSize): Promise<void> {
    return this.applyPresentation(null, (presenter) =>
      presenter.recreate(terminalSize),
    );
  }

  resize(terminalSize: TerminalSize): Promise<void> {
    return this.applyPresentation(this.active?.resume_from ?? null, (presenter) =>
      presenter.resize(terminalSize),
    );
  }

  proposeDimensions(): ProposedDimensions | null {
    if (this.viewport) {
      const cell = this.preferred_cell === undefined ? this.measuredCell() : this.preferred_cell;
      if (!cell) return null;
      const dimensions = fitViewport(this.viewport, cell);
      return validDimensions(dimensions) ? dimensions : null;
    }
    if (this.preferred_cell !== undefined) return null;
    const dimensions = this.active?.presenter.proposeDimensions() ?? null;
    return validDimensions(dimensions) ? dimensions : null;
  }

  observeDimensions(
    onDimensions: (dimensions: ProposedDimensions) => void,
  ): () => void {
    return this.observeViewport(() => {
      const dimensions = this.proposeDimensions();
      if (dimensions) onDimensions(dimensions);
    });
  }

  observeGridFit(grid: ProposedDimensions, preferred: number, change: (fit: GridTextFit) => void) {
    const measured = new Map<number, { width: number; height: number }>();
    return this.observeViewport(() => {
      const viewport = this.viewport;
      const cell = this.measuredCell();
      if (!viewport?.clientWidth || !viewport.clientHeight || !cell) return;
      measured.set(this.font_size, gridCell(cell));
      const natural = this.preferred_cell;
      if (natural) measured.set(preferred, gridCell(natural));
      const fit = gridTextFit(grid, viewport.clientWidth, viewport.clientHeight, preferred, measured);
      if (fit) change(fit);
    });
  }

  private observeViewport(change: () => void): () => void {
    if (this.disposed) return () => undefined;
    let animationFrame: number | null = null;
    const publish = () => {
      animationFrame = null;
      change();
    };
    const schedule = () => {
      if (animationFrame !== null) {
        cancelAnimationFrame(animationFrame);
      }
      animationFrame = requestAnimationFrame(publish);
    };
    const observer = new ResizeObserver(schedule);
    observer.observe(this.viewport ?? this.container);
    const stopCellObservation = this.observeCellDimensions(schedule);
    schedule();

    const stop = () => {
      if (!this.stopDimensionObservers.delete(stop)) return;
      observer.disconnect();
      stopCellObservation();
      if (animationFrame !== null) {
        cancelAnimationFrame(animationFrame);
      }
    };
    this.stopDimensionObservers.add(stop);
    return stop;
  }

  focus(): void {
    this.active?.presenter.focus();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.watchSelection(undefined);
    this.selection_listeners.clear();
    this.terminalFind.dispose();
    this.latest_output_listeners.clear();
    this.latest_output_status = AT_LATEST_OUTPUT;
    this.review_distance_listeners.clear();
    this.review_distance = 0;
    XtermRenderer.renderers.delete(this);
    for (const stop of this.stopDimensionObservers) stop();
    this.viewport = null;
    this.cellObserver?.disconnect();
    this.cellObserver = null;
    this.cellListeners.clear();
    if (this.cellFrame !== null) cancelAnimationFrame(this.cellFrame);
    this.cellFrame = null;
    for (const terminal of new Set([...this.sessions.values(), this.active])) {
      if (terminal) this.disposeTerminal(terminal);
    }
    this.active = null;
    this.selected_key = null;
    this.sessions.clear();
  }

  private createTerminal(terminalSize: TerminalSize): CachedTerminal {
    const container = document.createElement("div");
    container.className = "terminal-session";
    this.container.append(container);
    const latest_output = new LatestOutput(() => {
      if (this.active?.container === container) this.publishLatestOutput();
    });
    const historyWindow = new HistoryWindow();
    return {
      identity: Symbol(),
      container,
      latest_output,
      historyWindow,
      presenter: new TerminalPresenter(
        (size, options) => this.createAdapter(container, latest_output, historyWindow, size, options),
        terminalSize,
      ),
      resume_from: null,
      presentation_version: 0,
      is_local: false,
    };
  }

  private disposeTerminal(terminal: CachedTerminal): void {
    terminal.historyWindow.releaseFind();
    terminal.container.querySelectorAll(".xterm-screen").forEach((screen) => this.cellObserver?.unobserve(screen));
    terminal.presenter.dispose();
    terminal.container.remove();
  }

  private async applyPresentation(
    sequence: string | null,
    operation: (presenter: TerminalPresenter, cached: CachedTerminal) => Promise<void>,
  ): Promise<void> {
    // Capture the view before awaiting: activation may change while xterm is
    // parsing bytes. Only a fully applied presentation is safe to resume.
    return this.applyToTerminal(this.active, sequence, operation);
  }

  private async applyToTerminal(
    terminal: CachedTerminal | null,
    sequence: string | null,
    operation: (presenter: TerminalPresenter, cached: CachedTerminal) => Promise<void>,
  ): Promise<void> {
    if (!terminal) return;
    const version = ++terminal.presentation_version;
    terminal.resume_from = null;
    await operation(terminal.presenter, terminal);
    if (terminal.presentation_version === version) terminal.resume_from = sequence;
  }

  private createAdapter(
    container: HTMLElement,
    latest_output: LatestOutput,
    history: HistoryWindow,
    terminalSize: TerminalSize,
    options: TerminalAdapterOptions = {},
  ): TerminalAdapter {
    let projecting = false;
    let history_dirty = true;
    let history_bytes = 0;
    const mount = document.createElement("div");
    mount.style.width = "100%";
    mount.style.height = "100%";
    // Keep the whole terminal measurable during open and staged history replay.
    const measurement_host = document.createElement("div");
    measurement_host.className = "terminal-measurement";
    measurement_host.append(mount);
    mountForMeasurement(measurement_host);
    const applyFontSize = () => {
      if (terminal.options.fontSize === this.font_size) return;
      // A split can still be hidden by its parent even when this adapter
      // is active. xterm measures glyphs synchronously on a font change.
      const hidden = mount.closest("[hidden]");
      if (hidden) {
        document.body.append(measurement_host);
        measurement_host.append(mount);
      }
      try {
        terminal.options.fontSize = this.font_size;
      } finally {
        if (hidden) {
          container.append(mount);
          measurement_host.remove();
        }
      }
    };
    const activate = (scrollback_offset = 0, aligned = false) => {
      prepareDisplay();
      // The user may have changed size while this history was replaying.
      applyFontSize();
      const previous = this.adapters.get(container);
      if (previous && previous !== terminal) {
        scrollback_offset = restoreHistoryReview(previous, terminal, scrollback_offset, aligned);
      }
      const restore_focus = container.contains(document.activeElement);
      if (mount.parentElement !== container) {
        container.querySelectorAll(".xterm-screen").forEach((screen) => this.cellObserver?.unobserve(screen));
        mount.querySelector(".xterm-helper-textarea")?.setAttribute("aria-label", translate(this.locale, "session.terminal_input"));
        container.replaceChildren(mount);
        measurement_host.remove();
        const screen = mount.querySelector(".xterm-screen");
        if (screen) this.cellObserver?.observe(screen);
      }
      this.adapters.set(container, terminal);
      this.activity_readers.set(container, activity);
      if (this.active?.container === container) this.bindActiveAdapter();
      if (scrollback_offset > 0) {
        projecting = true;
        terminal.scrollToLine(Math.max(0, terminal.buffer.active.baseY - scrollback_offset));
        last_top = terminal.buffer.active.viewportY;
        projecting = false;
      }
      latest_output.attach(terminal);
      this.scheduleCellMeasurement();
      if (restore_focus) terminal.focus();
    };
    const terminal = new Terminal({
      cols: terminalSize.columns,
      rows: terminalSize.rows,
      allowTransparency: false,
      convertEol: false,
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily: '"Berkeley Mono", "SFMono-Regular", Consolas, monospace',
      fontSize: this.font_size,
      lineHeight: 1.18,
      scrollback: options.scrollback_limit ?? MAX_HISTORY_ROWS,
      theme: {
        background: "#17191b",
        foreground: "#dedfe2",
        cursor: "#aeafad",
        cursorAccent: "#17191b",
        selectionBackground: "#264f78",
        selectionForeground: "#ffffff",
        black: "#20242b",
        red: "#ff6b6b",
        green: "#8ee39d",
        yellow: "#f3c969",
        blue: "#7aa2f7",
        magenta: "#c099ff",
        cyan: "#72d6d0",
        white: "#e4e7ec",
        brightBlack: "#6c7380",
        brightRed: "#ff8787",
        brightGreen: "#a5efb2",
        brightYellow: "#ffe08a",
        brightBlue: "#9ab7ff",
        brightMagenta: "#d1b2ff",
        brightCyan: "#92e8e3",
        brightWhite: "#ffffff",
      },
    });
    const fitAddon = new FitAddon();
    terminal.loadAddon(fitAddon);
    let links: ReturnType<typeof installTerminalLinks> | undefined;
    const prepareDisplay = () => {
      if (links) return;
      Terminal.strings.promptLabel = translate(this.locale, "session.terminal_input");
      Terminal.strings.tooMuchOutput = translate(this.locale, "session.output_announcement_limit");
      terminal.open(mount);
      // xterm 6 measures new glyphs even when a hidden tab replays a checkpoint.
      // A zero width adds a full cell of spacing until the next visible refresh.
      // Only the measuring element needs layout. xterm removes it on disposal.
      const width_cache = mount.querySelector<HTMLElement>(".xterm-width-cache-measure-container");
      if (width_cache) mountForMeasurement(width_cache);
      links = installTerminalLinks(terminal, this.on_open_link, this.on_copy_text, this.on_open_file, () => this.locale);
    };
    const activity = new ActivityReader(terminal);
    let last_top = terminal.buffer.active.viewportY;
    // Output, checkpoint hydration and adapter activation also move the
    // viewport. Only user navigation toward older primary rows is demand.
    const scroll = terminal.onScroll((top) => {
      if (!projecting && top < last_top && !history.finding && terminal.modes.mouseTrackingMode === "none") this.readHistory(terminal);
      last_top = top;
    });
    mount.addEventListener("wheel", (event) => {
      if (event.deltaY < 0 && !event.ctrlKey && terminal.modes.mouseTrackingMode === "none") this.readHistory(terminal);
    }, { passive: true });
    if (!options.background) activate();
    // xterm 6 fires onUserInput immediately before onData for keystrokes,
    // pastes and mouse input. The public onData also carries automatic
    // replies. Fall back to treating everything as user input if the
    // internal signal is unavailable, so an active writer keeps control.
    type InputOrigin = { _core?: { coreService?: { onUserInput?(handler: () => void): unknown } } };
    const service = (terminal as InputOrigin)._core?.coreService;
    let user_input = false;
    service?.onUserInput?.(() => { user_input = true; });
    terminal.onData((data) => {
      const reply = !!service?.onUserInput && !user_input;
      user_input = false;
      if (this.active?.container !== container || mount.parentElement !== container) return;
      if (!reply) this.terminalFind.leavePage();
      const bytes = encodeTerminalText(data);
      if (reply) this.onInput(bytes, true);
      else this.onInput(bytes);
    });
    terminal.onBinary((data) => {
      if (this.active?.container === container && mount.parentElement === container) this.onInput(encodeTerminalBinary(data));
    });
    const primaryRows = (start: number, count: number) => {
      const buffer = terminal.buffer.normal;
      return Array.from({ length: count }, (_, index) => {
        const row = start + index;
        return captureHistoryRow(buffer.getLine(row), buffer.getLine(row + 1)?.isWrapped ?? false);
      });
    };
    const visible = () => this.active?.container === container && mount.parentElement === container && visibleInPane(mount);

    return {
      prepareDisplay,
      activate,
      refresh: () => {
        applyFontSize();
        terminal.refresh(0, terminal.rows - 1);
      },
      viewportOffset: () => terminal.buffer.active.baseY - terminal.buffer.active.viewportY,
      scrollbackDepth: () => terminal.buffer.active.type === "normal" ? terminal.buffer.active.baseY : null,
      copyPrimaryRows: () => primaryRows(terminal.buffer.normal.baseY, terminal.rows),
      anchorHistory: (suffix, available) => anchorHistory(terminal, suffix, available),
      copyLines: () => {
        const buffer = terminal.buffer.active;
        return Array.from({ length: buffer.length }, (_, index) => buffer.getLine(index)?.translateToString(true) ?? "");
      },
      historyBytes: () => {
        if (history_dirty) {
          history_bytes = terminalHistoryBytes(terminal.buffer.normal);
          history_dirty = false;
        }
        return history_bytes;
      },
      write: (data, callback, live_output) => {
        projecting = true;
        const before = terminal.buffer.active.type;
        if (live_output) this.applyHistoryCapacity(terminal, history, true);
        const snapshot = live_output ? latest_output.beforeLiveWrite(terminal, visible) : undefined;
        activity.recording = !!live_output;
        terminal.write(data, () => {
          if (live_output) history.observe(terminal.buffer.normal.baseY, terminal.options.scrollback);
          last_top = terminal.buffer.active.viewportY;
          projecting = false;
          activity.recording = false;
          history_dirty = true;
          latest_output.afterWrite(terminal, snapshot, snapshot !== undefined && visible());
          // Trimming selected scrollback can clear it without a change event.
          if (this.selection_available && this.selection_terminal === terminal) this.publishSelection();
          const saved = this.terminalFind.saved;
          if (saved?.live === terminal && !saved.valid) {
            saved.fallback();
          } else if (saved?.live === terminal && saved.visible && saved.top < -saved.available) {
            this.terminalFind.leavePage();
          } else if (before === "alternate" && terminal.buffer.active.type === "normal" && this.terminalFind.searching(terminal)) {
            this.readHistory(terminal, true, true);
          }
          this.terminalFind.changed(terminal);
          callback();
        });
      },
      resize: (columns, rows) => {
        const resized = terminal.cols !== columns || terminal.rows !== rows;
        // xterm clears even off-screen selections when the row count changes.
        const restore = terminal.rows !== rows ? captureHistorySelection(terminal) : undefined;
        projecting = true;
        terminal.resize(columns, rows);
        last_top = terminal.buffer.active.viewportY;
        projecting = false;
        restore?.(terminal);
        history_dirty = true;
        if (resized) {
          if (this.terminalFind.saved?.live === terminal) {
            this.endHistoryFind();
            if (this.terminalFind.searching(terminal)) this.readHistory(terminal, true, true);
          }
          history.observe(terminal.buffer.normal.baseY, terminal.options.scrollback);
          latest_output.afterWrite(terminal, undefined, false);
          this.terminalFind.changed(terminal, true);
        }
      },
      dispose: () => {
        scroll.dispose();
        latest_output.detach(terminal);
        if (this.adapters.get(container) === terminal) {
          this.adapters.delete(container);
          this.activity_readers.delete(container);
          if (this.active?.container === container) this.bindActiveAdapter();
        }
        mount.querySelectorAll(".xterm-screen").forEach((screen) => this.cellObserver?.unobserve(screen));
        links?.dispose();
        // xterm removes document-level PTY mouse listeners when its protocol
        // resets; dispose alone leaves listeners from a lost release behind.
        if (terminal.element) terminal.reset();
        terminal.dispose();
        mount.remove();
        measurement_host.remove();
      },
      focus: () => terminal.focus(),
      cellDimensions: () => {
        const screen = mount.querySelector(".xterm-screen")?.getBoundingClientRect();
        return screen && screen.width > 0 && screen.height > 0 ? { width: screen.width / terminal.cols, height: screen.height / terminal.rows } : null;
      },
      proposeDimensions: () => {
        const proposed = fitAddon.proposeDimensions();
        if (!proposed) {
          return null;
        }
        return {
          columns: proposed.cols,
          rows: proposed.rows,
        };
      },
    };
  }
}

export type AttachmentRenderer = Pick<XtermRenderer,
  "activateSession" | "adoptSession" | "resumeSequence" | "invalidateResumeSequence" |
  "write" | "restoreCheckpoint" | "recreate" | "resize" |
  "proposeDimensions" | "observeDimensions" | "focus"
> & { historyBytes?(): number | null; hasContent?(): boolean; isFocused?(): boolean } & Partial<Pick<XtermRenderer,
  "activitySource" | "bindHistoryRequest" | "bindHistoryCache" | "historyDepth" | "syncHistory" | "pendingHistory" | "cancelHistory"
>>;
